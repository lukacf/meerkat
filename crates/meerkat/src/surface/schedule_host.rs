use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Duration as ChronoDuration;
use meerkat_core::lifecycle::InputId;
use meerkat_core::{ContentInput, Session, SessionId, skills::SkillRef, types::RenderMetadata};
use meerkat_runtime::{
    CompletionHandle, MeerkatMachine, RuntimeDriverError, SessionServiceRuntimeExt,
    completion::{CompletionOutcome, CompletionWaitError},
    meerkat_machine::dsl::RuntimeCompletionObservedOutcome,
};
use meerkat_schedule::{
    DeliveryCompletion, DeliveryCompletionFailureReason, DeliveryDispatch, DeliveryFailureReason,
    DeliveryReceipt, DeliveryReceiptStage, DeliveryTerminal, ExistingDelivery,
    ExistingDeliveryAnswer, HostRunnableInvocation, HostRunnableParams, HostRunnableTargetBinding,
    IdentityTargetBinding, MobTargetBinding, Occurrence, OccurrencePhase, RunnableProbe,
    ScheduleDeliveryIdentity, ScheduleDomainError, ScheduleDriver, ScheduleDriverConfig,
    ScheduleFilter, ScheduleRunnableHost, ScheduleService, ScheduleStoreKind,
    ScheduleStoreWakeMode, ScheduleTargetDelivery, ScheduleTargetProbe, ScheduledSessionAction,
    SessionMaterializationSpec, SessionTargetBinding, TargetBinding, TargetProbeOutcome,
    UpdateScheduleRequest,
};
use serde::{Deserialize, Serialize};

#[cfg(target_arch = "wasm32")]
use crate::tokio as schedule_host_tokio;
#[cfg(not(target_arch = "wasm32"))]
use tokio as schedule_host_tokio;
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::{oneshot, watch};
#[cfg(not(target_arch = "wasm32"))]
use tokio::task::JoinHandle;
#[cfg(target_arch = "wasm32")]
use tokio_with_wasm::alias::sync::{oneshot, watch};
#[cfg(target_arch = "wasm32")]
use tokio_with_wasm::alias::task::JoinHandle;

#[cfg(not(target_arch = "wasm32"))]
#[path = "wait_host.rs"]
mod wait_host;
#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "wait_host_tests.rs"]
mod wait_host_tests;
#[cfg(not(target_arch = "wasm32"))]
pub use wait_host::{WORKGRAPH_WAIT_CARRIER_RUNNABLE, WORKGRAPH_WAIT_RUNNABLE, WorkGraphWaitClock};

pub struct ScheduleHostHandle {
    shutdown_tx: Option<oneshot::Sender<()>>,
    worker_shutdown: ScheduleHostWorkerShutdown,
    join: Option<JoinHandle<()>>,
    /// The wait host this schedule host serves WorkGraph waits with, if its
    /// adapter composed one.
    #[cfg(not(target_arch = "wasm32"))]
    workgraph_waits: Option<wait_host::RunningWorkGraphWaits>,
}

impl ScheduleHostHandle {
    fn request_shutdown(&mut self) {
        // A host that stops fires no deadline: its timer leaves the store
        // first, so no wait is opened that nothing would fire.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(waits) = &self.workgraph_waits {
            waits.take_timer_back();
        }
        if let Some(shutdown_tx) = self.shutdown_tx.take() {
            let _ = shutdown_tx.send(());
        }
        self.worker_shutdown.signal();
    }

    /// Whether the host supervisor task is still alive.
    ///
    /// Worker failures do not flip this while the supervisor is applying its
    /// bounded restart policy. A finished supervisor is observable by surface
    /// owners, which can replace the stale handle.
    pub fn is_running(&self) -> bool {
        self.join.as_ref().is_some_and(|join| !join.is_finished())
    }
    pub async fn shutdown(mut self) {
        self.request_shutdown();
        // Await through the handle still owned by `self`. If this future is
        // cancelled, Drop can still stop the worker while the detached
        // supervisor completes executor-lease cleanup.
        if let Some(join) = self.join.as_mut()
            && let Err(error) = join.await
        {
            tracing::error!(%error, "schedule host supervisor task terminated");
        }
        drop(self.join.take());
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(waits) = self.workgraph_waits.as_mut() {
            waits.ended().await;
        }
    }
}

impl Drop for ScheduleHostHandle {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}

#[derive(Debug, Clone)]
struct ResolvedScheduledSession {
    session_id: SessionId,
    materialized_session_id: Option<SessionId>,
}

enum SessionResolution {
    Resolved(ResolvedScheduledSession),
    Dispatched(DeliveryDispatch),
}

/// A failed target or admission read leaves the dispatch reclaimable under
/// its original key. Only a successful negative answer can prove absence.
fn delivery_lookup_unavailable(error: impl std::fmt::Display) -> ScheduleDomainError {
    ScheduleDomainError::DeliveryRepairDeferred {
        detail: format!("scheduled delivery lookup unavailable: {error}"),
    }
}

/// Classify only a session observation made before a scheduled admission.
/// A failed read leaves any earlier admission unknown. A typed refusal of
/// the session (including its stored settings) is still a refusal.
pub fn schedule_session_read_error(
    error: meerkat_core::service::SessionError,
) -> ScheduleDomainError {
    use meerkat_core::{AgentError, SessionStoreError, service::SessionError};
    match error.primary_error() {
        SessionError::NotFound { .. } => ScheduleDomainError::InvalidSchedule(error.to_string()),
        SessionError::Store(source)
            if matches!(
                source.downcast_ref::<SessionStoreError>(),
                Some(SessionStoreError::Corrupted(_) | SessionStoreError::Serialization(_))
            ) || matches!(
                source.downcast_ref::<meerkat_runtime::RuntimeStoreError>(),
                Some(meerkat_runtime::RuntimeStoreError::Corrupt(_))
            ) =>
        {
            ScheduleDomainError::Internal(error.to_string())
        }
        SessionError::Store(_)
        | SessionError::Agent(AgentError::InternalError(_))
        | SessionError::RuntimeUnavailable { .. }
        | SessionError::HostingUnavailable { .. }
        | SessionError::Busy { .. } => delivery_lookup_unavailable(error),
        _ if error.is_runtime_teardown_in_progress() => delivery_lookup_unavailable(error),
        _ => ScheduleDomainError::Internal(error.to_string()),
    }
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
enum AcceptedScheduledInputCompletion {
    /// The admitted input's live completion. `outcome_read` reads the
    /// input's own terminal when the wait fails with a rolled-back boundary
    /// or an unknown durable outcome
    /// ([`completion_after_wait_failure`]); a handle built without its input
    /// has none.
    Handle {
        wait: AdmittedCompletionWait,
        outcome_read: Option<AdmittedInputOutcomeRead>,
    },
    Terminal(CompletionOutcome),
    AuthorityUnavailable {
        detail: String,
    },
    /// The input was admitted and its terminal outcome cannot be read yet.
    /// The completion re-reads it under the host's bounds while the driver
    /// keeps renewing the claim's lease ([`reread_admitted_input_outcome`]).
    #[cfg(not(target_arch = "wasm32"))]
    Reread(AdmittedOutcomeReread),
}

/// Exact target-side admission result for one stable schedule delivery
/// identity. Keeping this narrower than `RuntimeDeliveryOutcome` prevents
/// completion/failure outcomes from being stamped into a DispatchAccepted
/// receipt by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleAdmissionOutcome {
    Accepted,
    Deduplicated,
}

impl ScheduleAdmissionOutcome {
    fn runtime_outcome(self) -> meerkat_schedule::RuntimeDeliveryOutcome {
        match self {
            Self::Accepted => meerkat_schedule::RuntimeDeliveryOutcome::AdmissionAccepted,
            Self::Deduplicated => meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated,
        }
    }
}

pub struct AcceptedScheduledInput {
    correlation_id: Option<String>,
    admission_outcome: ScheduleAdmissionOutcome,
    completion: AcceptedScheduledInputCompletion,
}

impl AcceptedScheduledInput {
    /// An admission whose completion is `handle`. The handle alone names no
    /// input to read, so a wait that fails ends the delivery with that
    /// failure, a rolled-back boundary or an unknown durable outcome
    /// included. The runtime-backed hosts admit through
    /// [`runtime_delivery_dispatch_from_admission`], which reads the input's
    /// own terminal on those two failures instead.
    pub fn with_runtime_handle(correlation_id: Option<String>, handle: CompletionHandle) -> Self {
        Self {
            correlation_id,
            admission_outcome: ScheduleAdmissionOutcome::Accepted,
            completion: AcceptedScheduledInputCompletion::Handle {
                wait: Box::pin(handle.try_wait()),
                outcome_read: None,
            },
        }
    }

    pub fn with_authority_unavailable(
        correlation_id: Option<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            correlation_id,
            admission_outcome: ScheduleAdmissionOutcome::Accepted,
            completion: AcceptedScheduledInputCompletion::AuthorityUnavailable {
                detail: detail.into(),
            },
        }
    }

    /// Production reaches a terminal at admission through the bounded read
    /// in [`runtime_delivery_dispatch_from_admission`]; tests build one here.
    #[cfg(test)]
    pub(crate) fn with_runtime_terminal(
        correlation_id: Option<String>,
        terminal: CompletionOutcome,
    ) -> Self {
        Self {
            correlation_id,
            admission_outcome: ScheduleAdmissionOutcome::Accepted,
            completion: AcceptedScheduledInputCompletion::Terminal(terminal),
        }
    }

    pub fn with_admission_outcome(mut self, outcome: ScheduleAdmissionOutcome) -> Self {
        self.admission_outcome = outcome;
        self
    }
}

#[derive(Debug, Clone)]
pub struct ScheduledPromptDispatch {
    pub prompt: ContentInput,
    /// Host-regenerated request-only context for this occurrence. Schedule
    /// definitions must not persist this value; it is attached at delivery.
    pub transient_turn_context: Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
    pub system_prompt: Option<String>,
    pub render_metadata: Option<RenderMetadata>,
    pub skill_refs: Vec<SkillRef>,
    pub additional_instructions: Vec<String>,
    pub materialized_session_id: Option<SessionId>,
}

#[derive(Debug, Clone)]
pub struct ScheduledEventDispatch {
    pub event_type: String,
    pub payload: serde_json::Value,
    pub render_metadata: Option<RenderMetadata>,
    pub materialized_session_id: Option<SessionId>,
}

/// The first line of the request-only context of the turn a fired
/// occurrence wakes: the wake's typed facts
/// ([`meerkat_schedule::ScheduleWake::turn_context_line`]), written from the
/// occurrence and never from the authored prompt or the event. It is the
/// same text for every delivery of the same occurrence.
fn scheduled_wake_line(occurrence: &Occurrence) -> Result<String, ScheduleDomainError> {
    meerkat_schedule::ScheduleWake::for_occurrence(occurrence)
        .turn_context_line()
        .map_err(|error| {
            ScheduleDomainError::Internal(format!(
                "wake facts of occurrence {} could not be written: {error}",
                occurrence.occurrence_id
            ))
        })
}

/// The request-only context a schedule host admits a scheduled event beside
/// (`MeerkatMachine::accept_queued_external_event_with_turn_context`): the
/// wake's own line ([`meerkat_schedule::ScheduleWake::turn_context_line`])
/// and nothing after it. What a
/// schedule's wake reads is written for the turn a prompt starts, by the
/// shared adapter, which is the one writer of
/// [`ScheduledPromptDispatch::transient_turn_context`].
pub fn scheduled_turn_context(
    occurrence: &Occurrence,
) -> Result<meerkat_core::lifecycle::run_primitive::TurnRequestContext, ScheduleDomainError> {
    meerkat_core::lifecycle::run_primitive::TurnRequestContext::new(scheduled_wake_line(
        occurrence,
    )?)
    .map_err(|error| ScheduleDomainError::Internal(error.to_string()))
}

/// The label of the line a WorkGraph wait's wake puts into the request-only
/// context of the turn it wakes.
#[cfg(not(target_arch = "wasm32"))]
const WORK_WAIT_WAKE_TURN_CONTEXT_LABEL: &str = "Work wait wake: ";

/// The typed facts of one wake a WorkGraph wait owes, as the woken turn
/// reads them.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Serialize)]
struct WorkWaitWakeFacts<'a> {
    /// Omitted, with the item, the recipient kind and the deadline, from the
    /// facts of a holder that is not given the item
    /// ([`holder_is_not_given_the_item`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    wait_id: Option<&'a meerkat_workgraph::WorkWaitId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    item_id: Option<&'a meerkat_workgraph::WorkItemId>,
    realm_id: &'a str,
    namespace: &'a meerkat_workgraph::WorkNamespace,
    reason: meerkat_workgraph::WorkWaitWakeReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    recipient: Option<meerkat_workgraph::WorkWaitWakeRecipientKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deadline_at: Option<chrono::DateTime<chrono::Utc>>,
    /// When the wait ended. Omitted whenever the cause is withheld, including
    /// a checklist wait whose recipient may read the parent but not its entries' facts.
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Whether `wake` is the one a wait owes the holder of its item, judged for
/// a holder that is not given that item
/// ([`meerkat_workgraph::WorkWaitWakeReason::ItemNotReadable`]).
///
/// Such a holder is told nothing of the item. A waiter named the item when
/// it opened its wait; a holder did not: the claim that names it may be
/// another caller's, and the id of the item, that it is held under the
/// holder's name and the wait's deadline are facts of an item the holder
/// may not read. The host delivers the wake to nobody, and the words and
/// the facts written for it hold none of the three.
///
/// The judgment is of the key the wait's record names. Where the host
/// delivers a holder's wake to another party than that key, the member a
/// name alone names or the member a holder's session is, it judges that
/// member alone, and what is written for the member says so
/// ([`WakeParty`]).
#[cfg(not(target_arch = "wasm32"))]
fn holder_is_not_given_the_item(wake: &meerkat_workgraph::WorkWaitWake) -> bool {
    wake.reason == meerkat_workgraph::WorkWaitWakeReason::ItemNotReadable
        && wake.recipient.kind() == meerkat_workgraph::WorkWaitWakeRecipientKind::Owner
}

/// Whom a wake is written for, where that is another party than the key
/// the wait's record names.
///
/// A wake names its recipient by the recorded key, and what that key is
/// given decides what the wake says. Two recipients are delivered to
/// another party: a holder named by a name alone is delivered to the member
/// the name names, and a holder named by the key of a session that is a mob
/// member's is delivered to that member. The host judges that member alone
/// before it delivers anything, and delivers nothing to a member that is
/// not given the item. A member that is given the item is told what the
/// recorded key and it are both given: where the recorded key is not given
/// the item that is the reduced form, with the item's id and its facts, as
/// before the holder's rule. That one wake is written for
/// [`WakeParty::GivenTheItem`]; every other wake is written for
/// [`WakeParty::AsRecorded`].
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WakeParty {
    /// The recipient the wait's record names: what its key is given decides
    /// what is written.
    AsRecorded,
    /// A party the host judged alone and found given the item, named by a
    /// key that is not given it.
    GivenTheItem,
}

/// Whether what is written of `wake` for `party` holds nothing of the
/// wake's item: the wake of a holder that is not given the item
/// ([`holder_is_not_given_the_item`]), unless it is written for a party the
/// host found given the item.
#[cfg(not(target_arch = "wasm32"))]
fn tells_nothing_of_the_item(wake: &meerkat_workgraph::WorkWaitWake, party: WakeParty) -> bool {
    party == WakeParty::AsRecorded && holder_is_not_given_the_item(wake)
}

/// The request-only context of the turn a WorkGraph wait's wake wakes: one
/// line, the label and one JSON object of the wake's typed facts, written
/// from the store's own record of the wait and the judgment of the wake's
/// recipient at the read that owes it. Two deliveries of the same wake carry
/// the same text while that judgment is the same; a wake read again after
/// the item's audience or the recipient's membership changed carries the
/// facts as they are judged then. The facts are for the model to read;
/// nothing reads them back.
///
/// The facts of a holder that is not given the item
/// ([`holder_is_not_given_the_item`]) name neither the wait nor the item,
/// and hold no recipient kind and no deadline: the realm, the namespace and
/// the reason alone.
#[cfg(not(target_arch = "wasm32"))]
fn work_wait_wake_turn_context(
    owed: &meerkat_workgraph::WorkWaitOwedWake,
) -> Result<meerkat_core::lifecycle::run_primitive::TurnRequestContext, ScheduleDomainError> {
    work_wait_wake_turn_context_for(owed, WakeParty::AsRecorded)
}

/// [`work_wait_wake_turn_context`] for the party the wake is written for
/// ([`WakeParty`]).
#[cfg(not(target_arch = "wasm32"))]
fn work_wait_wake_turn_context_for(
    owed: &meerkat_workgraph::WorkWaitOwedWake,
    party: WakeParty,
) -> Result<meerkat_core::lifecycle::run_primitive::TurnRequestContext, ScheduleDomainError> {
    let of_the_item = !tells_nothing_of_the_item(&owed.wake, party);
    let facts = serde_json::to_string(&WorkWaitWakeFacts {
        wait_id: of_the_item.then_some(&owed.wake.wait_id),
        item_id: of_the_item.then_some(&owed.wake.item_id),
        realm_id: &owed.realm_id,
        namespace: &owed.namespace,
        reason: owed.wake.reason,
        recipient: of_the_item.then(|| owed.wake.recipient.kind()),
        deadline_at: of_the_item.then_some(owed.deadline_at),
        ended_at: (!owed.wake.reason.withholds_cause()).then_some(owed.ended_at),
    })
    .map_err(|error| {
        ScheduleDomainError::Internal(format!(
            "wake facts of {} could not be written: {error}",
            owed.wake.wake_key
        ))
    })?;
    meerkat_core::lifecycle::run_primitive::TurnRequestContext::new(format!(
        "{WORK_WAIT_WAKE_TURN_CONTEXT_LABEL}{facts}"
    ))
    .map_err(|error| ScheduleDomainError::Internal(error.to_string()))
}

#[derive(Serialize)]
struct MobMemberScheduleIdentityKey<'a> {
    schema: &'static str,
    mob_id: &'a str,
    member: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub struct MobMemberScheduleIdentity {
    pub mob_id: String,
    pub member: String,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct OwnedMobMemberScheduleIdentityKey {
    schema: String,
    mob_id: String,
    member: String,
}

pub fn mob_member_schedule_identity(binding: &meerkat_core::MobMemberBinding) -> String {
    let key = MobMemberScheduleIdentityKey {
        schema: "meerkat.schedule.mob_member_identity.v2",
        mob_id: &binding.mob_id,
        member: &binding.member,
    };
    let json = serde_json::to_string(&key).unwrap_or_else(|_| {
        format!(
            "{{\"schema\":\"meerkat.schedule.mob_member_identity.v2\",\"mob_id\":\"{}\",\"member\":\"{}\"}}",
            binding.mob_id, binding.member
        )
    });
    format!(
        "{}{json}",
        meerkat_schedule::MOB_MEMBER_IDENTITY_TARGET_PREFIX
    )
}

#[derive(Debug, Clone)]
pub struct MobMemberCurrentSessionScheduleResolver {
    binding: meerkat_core::MobMemberBinding,
}

impl MobMemberCurrentSessionScheduleResolver {
    pub fn new(binding: meerkat_core::MobMemberBinding) -> Self {
        Self { binding }
    }

    pub fn binding(&self) -> &meerkat_core::MobMemberBinding {
        &self.binding
    }
}

impl meerkat_schedule::CurrentSessionScheduleTargetResolver
    for MobMemberCurrentSessionScheduleResolver
{
    fn resolve_current_session_target(
        &self,
        _current_session_id: &SessionId,
        action: ScheduledSessionAction,
    ) -> TargetBinding {
        TargetBinding::identity(IdentityTargetBinding::resumable(
            mob_member_schedule_identity(&self.binding),
            action,
        ))
    }
}

#[allow(dead_code)]
pub fn parse_mob_member_schedule_identity(identity: &str) -> Option<MobMemberScheduleIdentity> {
    let json = identity.strip_prefix(meerkat_schedule::MOB_MEMBER_IDENTITY_TARGET_PREFIX)?;
    let key: OwnedMobMemberScheduleIdentityKey = serde_json::from_str(json).ok()?;
    match key.schema.as_str() {
        "meerkat.schedule.mob_member_identity.v2" => Some(MobMemberScheduleIdentity {
            mob_id: key.mob_id,
            member: key.member,
        }),
        _ => None,
    }
}

/// Project a member from a session whose metadata has already been validated.
/// Hosts reading a stored snapshot use the fallible projection below.
pub fn recover_mob_member_identity_from_session_target(
    binding: &SessionTargetBinding,
    session: Option<&Session>,
) -> Option<IdentityTargetBinding> {
    let SessionTargetBinding::ResumableSession { action, .. } = binding else {
        return None;
    };
    let owner = session?.session_metadata()?.mob_member_binding?;
    Some(IdentityTargetBinding::resumable(
        mob_member_schedule_identity(&owner),
        action.clone(),
    ))
}

/// Recover a scheduled member without treating a rejected owner as absent.
pub fn try_recover_mob_member_identity_from_session_target(
    binding: &SessionTargetBinding,
    session: Option<&Session>,
) -> Result<Option<IdentityTargetBinding>, ScheduleDomainError> {
    let (SessionTargetBinding::ResumableSession { action, .. }, Some(session)) = (binding, session)
    else {
        return Ok(None);
    };
    let owner = session
        .restored_metadata()
        .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?
        .and_then(|metadata| metadata.mob_member_binding);
    Ok(owner.map(|owner| {
        IdentityTargetBinding::resumable(mob_member_schedule_identity(&owner), action.clone())
    }))
}

/// What a session host states about a session a wake is owed to
/// ([`SurfaceScheduleSessionHost::wake_session_standing`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WakeSessionStanding {
    /// The session is durably gone: its archive is committed, or its
    /// runtime is retired or destroyed. The wake can never be delivered.
    Ended { detail: String },
    /// The session is stored or live: a wake is delivered to it as a
    /// scheduled prompt is.
    Present,
    /// The session is stored and this host will never deliver a wake to it,
    /// by a typed fact this host holds about the session's record. It is a
    /// statement about this host alone: another host that serves the same
    /// store may still deliver the wake, and nothing says the session ended.
    /// A session that cannot be woken right now, and one this host cannot
    /// find, are not this case.
    ///
    /// The wait host asks no delivery for such a wake. The wake stays owed,
    /// and the wait is told at every pass, with the time the pass observes:
    /// once the wait's deadline plus its fixed age has passed the wait ends
    /// the wake as undeliverable, and the wait's carrier is armed for that
    /// time.
    ///
    /// A host whose schedule mandate gate refuses the wake does none of
    /// that: there the wake stays owed for the refusal, the wait is told
    /// nothing and the wake does not age.
    ///
    /// The default telling of a schedule's expiry reads this standing as
    /// the host's statement that it cannot tell: no wake is asked for, and
    /// the telling is not asked for again. It is the one answer of this
    /// name that ends that telling: the delivery's answer
    /// ([`WakePromptDelivery::NeverDeliveredHere`]) leaves it owed.
    NeverDeliveredHere { detail: String },
    /// This host states no such fact about the session.
    Unclassified,
}

/// What a session host answers a wake it was asked to deliver
/// ([`SurfaceScheduleSessionHost::deliver_wake_prompt`]).
///
/// Build a value through [`Self::admitted`] and
/// [`Self::never_delivered_here`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WakePromptDelivery {
    /// The wake's input was admitted under the wake's key: accepted now, or
    /// found as the admission an earlier delivery under the same key made.
    Admitted(ScheduleAdmissionOutcome),
    /// This host does not deliver the wake to this session: the delivery's
    /// own readying of the session found so, and nothing was admitted. It is
    /// the fact [`WakeSessionStanding::NeverDeliveredHere`] names, learned by
    /// asking the delivery where the standing states it before one is
    /// asked: a statement about this host alone. Another host that serves
    /// the same store may still deliver the wake, and nothing says the
    /// session ended.
    ///
    /// A host answers it for a cause that no later pass of this host mends
    /// by itself: another runtime owner serves the session (that owner's
    /// host delivers the wake), or the session's record is one this host
    /// does not make live. A cause that can be mended is not this case: a
    /// session that cannot be readied right now, and a stored session whose
    /// durable run is withheld from resume until an operator lifts the
    /// hold, are an error of the delivery
    /// ([`ScheduleDomainError::DeliveryRepairDeferred`] where the host types
    /// the cause, else the error the readying gave), and such a wake
    /// stays owed, is asked for again and does not age out. A session this
    /// host cannot find is not this case either.
    ///
    /// The wait host leaves such a wake owed and tells the wait at every
    /// pass, with the time the pass observes: once the wait's deadline plus
    /// its fixed age has passed the wait ends the wake as undeliverable, and
    /// the wait's carrier is armed for that time. Until then the delivery is
    /// asked again after the wait host's pause, by its own task, until it
    /// admits the wake or the wake ends: a host that delivers after all
    /// (the session's other owner let go of it) delivers the wake before it
    /// ends.
    ///
    /// The telling of a schedule's expiry has no such end to wait for. It
    /// reads this answer as a delivery that admitted nothing: the telling
    /// stays owed and is asked for again, with no end while the delivery
    /// keeps answering so, and is made once the delivery admits the wake.
    /// Only the standing's statement
    /// ([`WakeSessionStanding::NeverDeliveredHere`]), where one is read
    /// before a delivery is asked (the default telling), ends that telling
    /// with nobody told.
    NeverDeliveredHere { detail: String },
}

impl WakePromptDelivery {
    /// The wake's input was admitted, with what the admission answered.
    pub fn admitted(outcome: ScheduleAdmissionOutcome) -> Self {
        Self::Admitted(outcome)
    }

    /// This host does not deliver the wake to this session; `detail` says
    /// why, in the host's words.
    pub fn never_delivered_here(detail: impl Into<String>) -> Self {
        Self::NeverDeliveredHere {
            detail: detail.into(),
        }
    }
}

/// What a mob host answers a wake it was asked to deliver to an identity it
/// owns, outside any fired occurrence
/// ([`SurfaceScheduleMobHost::deliver_identity_wake`]).
///
/// Build a value through [`Self::admitted`], [`Self::ended`],
/// [`Self::never_delivered_here`], [`Self::delivery_failed`] and
/// [`Self::refused`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum IdentityWakeDelivery {
    /// The wake was delivered under the wake's key: now, or by an earlier
    /// delivery under the same key that this one found.
    Admitted(ScheduleAdmissionOutcome),
    /// The identity's life has ended, by a typed fact its mob holds. The
    /// wake can never be delivered.
    Ended { detail: String },
    /// This host does not deliver the wake to this identity, by a typed
    /// fact it holds about the identity as it stands (the identity is
    /// archived, the mob holds nothing for the name). Nothing says the
    /// identity ended, and the fact may change. An identity that takes no
    /// delivery right now is not this case: that is an error of the
    /// delivery, and the wake is asked for again.
    NeverDeliveredHere { detail: String },
    /// The delivery under the wake's key ended as failed, by the record the
    /// mob holds of it. Every later ask under the key is answered from that
    /// record, so asking again changes nothing.
    DeliveryFailed { detail: String },
    /// The host will not deliver the wake, by a fact that no later ask
    /// changes: a host that judges a delivery to a name by its schedule and
    /// holds nothing that will ever let it decide this one. It is not the
    /// deferral of a wake the host cannot decide right now: that is an
    /// error of the delivery, and the wake is asked for again.
    Refused { detail: String },
}

impl IdentityWakeDelivery {
    /// The wake was delivered, with what its admission answered.
    pub fn admitted(outcome: ScheduleAdmissionOutcome) -> Self {
        Self::Admitted(outcome)
    }

    /// The identity's life has ended; `detail` says how, in the mob's
    /// words.
    pub fn ended(detail: impl Into<String>) -> Self {
        Self::Ended {
            detail: detail.into(),
        }
    }

    /// This host does not deliver the wake to this identity; `detail` says
    /// why, in the host's words.
    pub fn never_delivered_here(detail: impl Into<String>) -> Self {
        Self::NeverDeliveredHere {
            detail: detail.into(),
        }
    }

    /// The delivery under the wake's key ended as failed, by the mob's own
    /// record of it; `detail` is what that record says.
    pub fn delivery_failed(detail: impl Into<String>) -> Self {
        Self::DeliveryFailed {
            detail: detail.into(),
        }
    }

    /// The host will not deliver the wake and no later ask changes that;
    /// `detail` says why, in the host's words.
    pub fn refused(detail: impl Into<String>) -> Self {
        Self::Refused {
            detail: detail.into(),
        }
    }
}

#[async_trait]
pub trait SurfaceScheduleSessionHost: Send + Sync {
    /// Read a prior admission on a displaced resident's original session.
    /// This must neither start that session nor submit any input. A missing
    /// record on an unavailable or retired session cannot establish absence.
    async fn recover_resident_admission(
        &self,
        _session_id: &SessionId,
        _occurrence: &Occurrence,
        _identity: &ScheduleDeliveryIdentity,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Err(delivery_lookup_unavailable(
            "original resident admission unavailable",
        ))
    }

    async fn probe_session_target(
        &self,
        binding: &SessionTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError>;

    /// Whether the session a wake is owed to is durably gone, as this host's
    /// session service states it. Only a positive fact answers
    /// [`WakeSessionStanding::Ended`]: a session this host merely cannot
    /// find is not ended.
    ///
    /// The default states no fact.
    async fn wake_session_standing(
        &self,
        session_id: &SessionId,
    ) -> Result<WakeSessionStanding, ScheduleDomainError> {
        let _ = session_id;
        Ok(WakeSessionStanding::Unclassified)
    }

    async fn probe_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        let _ = binding;
        Ok(TargetProbeOutcome::Missing {
            detail: Some(
                "scheduled identity targets are not supported by this session host".to_string(),
            ),
        })
    }

    async fn resolve_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<SessionId>, ScheduleDomainError> {
        let _ = binding;
        Ok(None)
    }

    /// Which identity the session of a session target is the session of,
    /// as this host's own record of that session says: for a session that
    /// is a mob member's, the member's identity target with the binding's
    /// action; `None` for a session whose record names no such identity.
    ///
    /// The schedule driver asks it for a schedule's session target whose
    /// session it does not find, and delivers to the identity it answers.
    /// The wait host asks it for the holder a claim names by a session
    /// owner key, with a resumable session target of that session: a holder
    /// whose session is a mob member's is woken as that member, by the
    /// member's mob host and in the realm of the member's mob alone, and
    /// not as a session. What decides is this host's record, never what a
    /// caller wrote.
    ///
    /// The default states nothing: the sessions of such a host are woken
    /// as sessions.
    async fn recover_session_target_identity(
        &self,
        binding: &SessionTargetBinding,
    ) -> Result<Option<IdentityTargetBinding>, ScheduleDomainError> {
        let _ = binding;
        Ok(None)
    }

    /// Materialize the on-demand session for `occurrence`.
    ///
    /// The session id MUST be derived deterministically from the occurrence
    /// identity (via [`Occurrence::materialized_session_id`]) so a redrive of
    /// the same occurrence reuses the existing session instead of minting a
    /// second orphan. Implementations are required to be create-or-reuse: a
    /// second materialize for an occurrence whose deterministic session id
    /// already exists is a no-op reuse, never a duplicate and never an error.
    /// Prompt-action System content is deliberately absent from this seam: it
    /// is an ordinary message delivered exactly once at the turn boundary.
    async fn materialize_session(
        &self,
        occurrence: &Occurrence,
        create: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError>;

    /// Whether this host decides a redelivery's existing-only admission
    /// ([`ExistingDelivery`]): its [`Self::deliver_prompt`] and
    /// [`Self::deliver_event`] admit through
    /// [`accept_scheduled_runtime_input`] on the calling task with the same
    /// runtime and admission fence. Hosts that wrap the runtime's errors
    /// can also use [`accept_schedule_runtime_input_with_reconciliation`] or
    /// [`accept_fenced_schedule_runtime_input_with_reconciliation`].
    /// The adapter runs a redelivery inside a scope that helper reads, so the
    /// runtime only finds the earlier admission and never admits the
    /// delivery fresh; a host that declares this and admits any other way is
    /// reported as an incident.
    ///
    /// The default `false` fails closed: the adapter never asks the host for
    /// an [`ExistingDelivery::UnprovenLate`] redelivery (the occurrence ends
    /// misfired, as before), and delivers an [`ExistingDelivery::Admitted`]
    /// one through the ordinary [`Self::deliver_prompt`] or
    /// [`Self::deliver_event`], whose stable-key deduplication finds the
    /// earlier admission (a host that lost it admits the delivery again).
    fn decides_existing_admission(&self) -> bool {
        false
    }

    /// Admit the prompt under `identity.idempotency_key` before returning.
    /// An exact replay must return the original admission result without a
    /// second input. Ordinary errors certify that admission did not occur;
    /// an unknown post-admission outcome uses `DeliveryRepairDeferred`. A
    /// host that declares [`Self::decides_existing_admission`] uses one of
    /// its admission helpers on this task.
    async fn deliver_prompt(
        &self,
        session_id: &SessionId,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledPromptDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError>;

    /// Admit the event under the same stable-key and ambiguous-outcome
    /// contract as [`Self::deliver_prompt`].
    async fn deliver_event(
        &self,
        session_id: &SessionId,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledEventDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError>;

    /// Admit a wake the host itself writes, outside any fired occurrence
    /// (the wake a WorkGraph wait owes its waiter or the item's owner),
    /// under `identity.idempotency_key` before returning. It is the session
    /// delivery [`Self::deliver_prompt`] makes, without an occurrence: an
    /// exact replay answers the first admission
    /// ([`ScheduleAdmissionOutcome::Deduplicated`]) and admits no second
    /// input, so a caller that repeats a wake under its key wakes the
    /// session at most once.
    ///
    /// The answer is a [`WakePromptDelivery`]: the admission, or the typed
    /// statement that this host does not deliver the wake to this session,
    /// for a cause no later pass of this host mends. A cause that can be
    /// mended (a session that cannot be readied right now, a stored session
    /// whose durable run is withheld from resume) is an error of the delivery
    /// ([`ScheduleDomainError::DeliveryRepairDeferred`] where the host types
    /// the cause, else the error the readying gave): the wake stays
    /// owed and is asked for again under its key.
    ///
    /// The default refuses: a session host that delivers no such wake leaves
    /// each wake of a wait owed. The telling of a schedule's expiry reads
    /// the refusal as the host's statement that it cannot tell: it is asked
    /// once, the expiry stays recorded with nobody told, and it is not
    /// asked again.
    async fn deliver_wake_prompt(
        &self,
        session_id: &SessionId,
        identity: &ScheduleDeliveryIdentity,
        dispatch: ScheduledPromptDispatch,
    ) -> Result<WakePromptDelivery, ScheduleDomainError> {
        let _ = (session_id, identity, dispatch);
        Err(ScheduleDomainError::InvalidSchedule(
            "this session host delivers no wake outside a fired occurrence".to_string(),
        ))
    }

    /// Make the session a fired wake is about to be delivered to live in
    /// this host, before the adapter reads what the wake refers to
    /// ([`SharedScheduleTargetAdapter::with_wake_reader`]): a work item is
    /// read as the wake's target, by the tools its live session holds. The
    /// adapter asks only for a wake of its own session delivery whose
    /// schedule names a work item, on a host that attached a reader.
    ///
    /// A host implements it with the step its own [`Self::deliver_prompt`]
    /// runs for a session it only stores. It loads nothing that delivery
    /// would not load, authors nothing, and is safe to repeat: the delivery
    /// runs the step again.
    ///
    /// An error is the host's refusal to make this session live now. It
    /// fails no wake: the adapter logs it, the wake's work items answer as
    /// they do for a target that is not live (unavailable), and the
    /// delivery is made and answers as it does without this method.
    ///
    /// The default does nothing: a target that is stored and not live in
    /// the delivering process has no tools to read, and its work items
    /// answer as unavailable.
    async fn make_wake_target_live(
        &self,
        session_id: &SessionId,
    ) -> Result<(), ScheduleDomainError> {
        let _ = session_id;
        Ok(())
    }
}

/// What a mob host states about the mob of a member's identity
/// ([`SurfaceScheduleMobHost::identity_holding`]). It is a fact for the
/// host's own composition, asked around a delivery: no caller, tool or
/// wire answer carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MobIdentityHolding {
    /// This host answers for the identity's mob: it holds the mob, running
    /// or stopped, loaded or stored and not loaded, or it holds the record
    /// that it destroyed the mob. The delivery is asked and decides: what
    /// became of a member of a destroyed mob is the delivery's to say, on
    /// that record.
    HeldHere,
    /// This host holds no mob of that id and no record that it destroyed
    /// one, and no mob it has yet to learn of can turn up. Nothing says the
    /// member ended.
    NotHeldHere,
    /// This host states no such fact: it has not yet learned every mob it
    /// holds, the identity is no mob member's, or it does not answer this
    /// question. The delivery is asked exactly as without the question.
    CannotSay,
}

/// Which member of a mob a holder's key names, as the mob's host states it
/// from the mob's recorded membership: the member a name alone names
/// ([`SurfaceScheduleMobHost::member_named`]), or the member the id of a
/// member owner key names ([`SurfaceScheduleMobHost::member_keyed`]). It
/// is a fact for the host's own composition, asked for the delivery of one
/// wake: no caller, tool or wire answer carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MobMemberNamed {
    /// Exactly one member of the mob is named: `member_id` is its id as the
    /// mob's roster holds it. A delivery is asked next, and decides as it
    /// does for a member named by its id: for a name, a delivery for that
    /// id; for a member owner key, the delivery by the key itself.
    Member { member_id: String },
    /// This host answers for the mob, and the mob's membership holds no
    /// member the name or the id names that this host wakes as a holder, or
    /// two. Nobody is woken for it.
    NoMember,
    /// This host answers for the mob and cannot read its membership now: the
    /// mob is stopped, or it could not be read. That is no statement about
    /// the name or the id: the question is put again.
    NotNow,
    /// This host states no such fact: it does not answer for the mob, or it
    /// does not answer this question.
    CannotSay,
}

#[async_trait]
pub trait SurfaceScheduleMobHost: Send + Sync {
    async fn probe_mob_target(
        &self,
        binding: &MobTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError>;

    /// Admit the mob action under `identity.idempotency_key`. Exact replays
    /// must deduplicate, and an ambiguous post-admission outcome must surface
    /// as `DeliveryRepairDeferred` rather than an ordinary terminal error.
    async fn deliver_mob_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &MobTargetBinding,
    ) -> Result<DeliveryDispatch, ScheduleDomainError>;

    async fn probe_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
        let _ = binding;
        Ok(None)
    }

    /// Resolve a stable identity owned by the mob host into its exact current
    /// session. Returning `None` delegates to the ordinary session host.
    /// Implementations must project actor-owned residency rather than search
    /// durable sessions heuristically.
    async fn resolve_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<SessionId>, ScheduleDomainError> {
        let _ = binding;
        Ok(None)
    }

    /// When this host owns the identity, delivery follows the same stable-key
    /// admission contract as [`Self::deliver_mob_target`].
    async fn deliver_identity_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
        let _ = (occurrence, identity, binding);
        Ok(None)
    }

    /// Whether this host holds the mob of the member `binding` names: held
    /// includes a mob this host holds stored and has not loaded, and the
    /// record that it destroyed the mob
    /// ([`MobIdentityHolding::HeldHere`]).
    ///
    /// Answering loads nothing and starts nothing: it reads what the host
    /// already knows. A host that wraps another answers from its own set
    /// first and asks the host it wraps only about a mob it does not know.
    /// A host that wraps several answers `HeldHere` when any of them does,
    /// `NotHeldHere` only when every one does, and `CannotSay` otherwise.
    ///
    /// The host's own composition asks this before a delivery, and once more
    /// after a delivery that took nothing for the member: what that
    /// delivery read may let a host say what it could not say before. It is
    /// not a way to learn whether a mob exists: an implementation writes no
    /// log line that names the mob or the member beside its answer, and no
    /// caller is answered with it.
    ///
    /// The default states no fact.
    async fn identity_holding(&self, binding: &IdentityTargetBinding) -> MobIdentityHolding {
        let _ = binding;
        MobIdentityHolding::CannotSay
    }

    /// Which member of the mob `mob_id` the name `name` names.
    ///
    /// An agent that claims a work item as itself can name itself by its
    /// name alone: an agent owner key that holds a name and no mob. The
    /// wait host asks this for such a key, with the mob whose WorkGraph
    /// realm the wait is in, inside the fired occurrence that would deliver
    /// the wake, and for nothing else. The mob's host answers from the
    /// mob's recorded membership, by the rule a mob reads a name by: a name
    /// names the member whose id it is, and the member whose id is the name
    /// in the mob's encoding of a name into a member id. A name that names
    /// two members names none ([`MobMemberNamed::NoMember`]).
    ///
    /// The name is what an agent wrote. The answer decides which member of
    /// that one mob is asked to take the wake the item's holder is owed,
    /// and nothing else: it grants nothing, and it is read from the mob's
    /// own record alone. Answering may load the mob as a delivery to one of
    /// its members would; it starts no member and delivers nothing.
    ///
    /// An implementation writes no log line that names the mob or the name
    /// beside its answer, and no caller is answered with it. A host that
    /// wraps another forwards this method, or the wrapped host is never
    /// asked and the wake of a holder named by its name stays owed.
    ///
    /// The default states no fact.
    async fn member_named(&self, mob_id: &str, name: &str) -> MobMemberNamed {
        let _ = (mob_id, name);
        MobMemberNamed::CannotSay
    }

    /// Which member of the mob `mob_id` the id `member_id` of a holder's
    /// member owner key names, among the members this host wakes as the
    /// holder of a work item.
    ///
    /// A claim can name the holder of a work item by a member owner key,
    /// which holds a mob and a member id. The wait host asks this for such
    /// a key, for the wake a wait owes the holder of its item, in the realm
    /// of the key's own mob, inside the fired occurrence that would deliver
    /// the wake and before that delivery, and for nothing else: a waiter
    /// named by such a key is not asked for.
    ///
    /// The wait host asks the same of a holder that a claim names by a
    /// session owner key, where the session host's record of that session
    /// says it is the session of a member of this mob
    /// ([`SurfaceScheduleSessionHost::recover_session_target_identity`]):
    /// `member_id` is then the id that record names, the three answers mean
    /// what they mean for a member owner key, and a wake that is delivered
    /// goes to the member and not to the session the key names.
    ///
    /// A host that answers states whom it wakes as a holder under the id.
    /// [`MobMemberNamed::Member`]: a member, and the wake is then delivered
    /// by the key itself, whatever id the answer names, exactly as without
    /// the question. [`MobMemberNamed::NoMember`]: the mob holds no member
    /// under the id that this host wakes as a holder; nobody is woken, the
    /// wait is told, and the wake ends as undeliverable once the wait's
    /// deadline plus the fixed age has passed, as for a holder's name that
    /// names no member. [`MobMemberNamed::NotNow`]: it cannot read the
    /// mob's membership now, and the question is put again. A host that
    /// gives one answer for every id it wakes nobody under, whatever the
    /// reason, tells a reader of the wait nothing about which ids the mob
    /// holds.
    ///
    /// Answering may load the mob as a delivery to one of its members
    /// would; it starts no member and delivers nothing. An implementation
    /// writes no log line that names the mob or the id beside its answer,
    /// and no caller is answered with it. A host that wraps another
    /// forwards this method, or the wrapped host is never asked.
    ///
    /// The default states no fact, and the wake is delivered by the key
    /// exactly as without the question: what a delivery finds of a member
    /// that ended, or of an id the mob never held, is then the delivery's
    /// to say.
    async fn member_keyed(&self, mob_id: &str, member_id: &str) -> MobMemberNamed {
        let _ = (mob_id, member_id);
        MobMemberNamed::CannotSay
    }

    /// Deliver a wake the host itself writes, outside any fired occurrence
    /// (the telling of a schedule's expiry to the member it targets), to
    /// the identity `binding` names, under `identity.idempotency_key`,
    /// before returning. The wake's words are the prompt of the binding's
    /// action. It is the delivery [`Self::deliver_identity_target`] makes,
    /// without an occurrence: the same lane reaches the member's current
    /// session, and an exact replay under the key finds the first delivery
    /// and makes no second.
    ///
    /// `schedule_id` is the schedule the wake is about. A host that judges
    /// a fired occurrence by its schedule before it delivers to a name
    /// judges this wake by the same schedule: the id is the typed fact it
    /// reads, never the delivery key.
    ///
    /// `None` says this host does not own the identity: the caller resolves
    /// it ([`Self::resolve_identity_target`], then the session host) and
    /// wakes the session it resolves to. An identity that takes no delivery
    /// right now is an error
    /// ([`ScheduleDomainError::DeliveryRepairDeferred`]): the wake is asked
    /// for again under its key.
    ///
    /// The default owns no identity. A host that wraps another forwards
    /// this method, or the wrapped host never sees the wake.
    async fn deliver_identity_wake(
        &self,
        schedule_id: &meerkat_schedule::ScheduleId,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<IdentityWakeDelivery>, ScheduleDomainError> {
        let _ = (schedule_id, identity, binding);
        Ok(None)
    }

    /// Deliver `occurrence` to the mob-owned target it names, with its wake
    /// ([`ScheduledWake`]). The shared adapter calls this for every mob
    /// target and every identity target of a fired occurrence; `None` says
    /// this host does not own the identity (the session host delivers it).
    ///
    /// A host that starts the member's turn itself asks the wake for the
    /// turn's request-only context, as the session of the member its
    /// delivery resolves, and carries it unchanged where its lane has a
    /// carrier. The default is the released delivery
    /// ([`Self::deliver_mob_target`], [`Self::deliver_identity_target`]):
    /// the wake's context is not carried. A host that wraps another
    /// forwards this method, or the wrapped host never sees the wake.
    async fn deliver_owned_occurrence_with_wake(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        wake: &ScheduledWake<'_>,
    ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
        let _ = wake;
        match &occurrence.target_snapshot {
            TargetBinding::Mob(binding) => self
                .deliver_mob_target(occurrence, identity, binding)
                .await
                .map(Some),
            TargetBinding::Identity(binding) => {
                self.deliver_identity_target(occurrence, identity, binding)
                    .await
            }
            TargetBinding::Session(_) | TargetBinding::HostRunnable(_) => Ok(None),
        }
    }

    /// Redeliver a mob target whose earlier attempt recorded its dispatch,
    /// without a fresh delivery ([`ExistingDelivery`]). The default delivers
    /// an admitted one through [`Self::deliver_mob_target`], whose durable
    /// stable-key records answer an exact replay, and answers
    /// [`ExistingDeliveryAnswer::NotAdmittedPastDeadline`] for an unproven
    /// late one: a host that cannot tell whether it admitted the delivery
    /// never delivers a late occurrence fresh.
    async fn deliver_existing_mob_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &MobTargetBinding,
        existing: ExistingDelivery,
    ) -> Result<ExistingDeliveryAnswer, ScheduleDomainError> {
        match existing {
            ExistingDelivery::Admitted => self
                .deliver_mob_target(occurrence, identity, binding)
                .await
                .map(ExistingDeliveryAnswer::Dispatch),
            _ => Ok(ExistingDeliveryAnswer::NotAdmittedPastDeadline),
        }
    }

    /// The same for an identity this host may own. `None` when it does not
    /// own the identity (the session host delivers it). The default
    /// delivers an admitted one through [`Self::deliver_identity_target`],
    /// and answers an unproven late one for an identity it owns (its probe
    /// answers) with [`ExistingDeliveryAnswer::NotAdmittedPastDeadline`].
    async fn deliver_existing_identity_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
        existing: ExistingDelivery,
    ) -> Result<Option<ExistingDeliveryAnswer>, ScheduleDomainError> {
        match existing {
            ExistingDelivery::Admitted => Ok(self
                .deliver_identity_target(occurrence, identity, binding)
                .await?
                .map(ExistingDeliveryAnswer::Dispatch)),
            _ => Ok(self
                .probe_identity_target(binding)
                .await
                .map_err(delivery_lookup_unavailable)?
                .map(|_| ExistingDeliveryAnswer::NotAdmittedPastDeadline)),
        }
    }
}

pub struct NoopScheduleMobHost {
    detail: String,
}

impl NoopScheduleMobHost {
    pub fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
        }
    }
}

#[async_trait]
impl SurfaceScheduleMobHost for NoopScheduleMobHost {
    async fn probe_mob_target(
        &self,
        _binding: &MobTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        Ok(TargetProbeOutcome::Missing {
            detail: Some(self.detail.clone()),
        })
    }

    async fn deliver_mob_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        _binding: &MobTargetBinding,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Ok(immediate_delivery_failure(
            occurrence,
            self.detail.clone(),
            DeliveryFailureReason::MobRejected,
            Some(identity.correlation_id.clone()),
            None,
        ))
    }

    async fn probe_identity_target(
        &self,
        _binding: &IdentityTargetBinding,
    ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
        Ok(None)
    }

    async fn deliver_identity_target(
        &self,
        _occurrence: &Occurrence,
        _identity: &ScheduleDeliveryIdentity,
        _binding: &IdentityTargetBinding,
    ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
        Ok(None)
    }

    /// A host that has no mobs holds no member of any name.
    async fn member_named(&self, _mob_id: &str, _name: &str) -> MobMemberNamed {
        MobMemberNamed::NoMember
    }
}

/// The agent a governed host's scheduled sessions act as, and its binding
/// onto a session the host materializes for a firing schedule.
///
/// A host composed with one (see
/// [`SharedScheduleTargetAdapter::with_session_agent_binding`]) fires a
/// schedule only when its recorded commissioning agent
/// ([`meerkat_schedule::ScheduleConfig::commissioning_agent`]) is
/// [`Self::agent`]; every other occurrence, a schedule recorded with no agent
/// included, fails as `schedule_mandate_unavailable` when it is delivered
/// (after the driver's target probe, before the target is resolved for
/// delivery). A session the host materializes or revives for a firing
/// schedule must be bound with [`Self::bind_scheduled_session`] after its
/// registration and before its agent is built, as an interactive session is.
/// The adapter only gates: the session host binds, and no session host in
/// this crate does yet.
#[async_trait]
pub trait ScheduledSessionAgentBinding: Send + Sync {
    /// The agent whose mandate this host's scheduled sessions act under.
    fn agent(&self) -> &meerkat_core::PrincipalRef;

    /// Bind [`Self::agent`] to `session_id`'s current registration on
    /// `machine`, before the session's agent is built. `configured_servers`
    /// are the configured MCP servers the session's build carries.
    async fn bind_scheduled_session(
        &self,
        machine: &meerkat_runtime::MeerkatMachine,
        session_id: &SessionId,
        configured_servers: &[meerkat_core::McpServerConfig],
    ) -> Result<(), ScheduleDomainError>;
}

/// The schedule mandate gate of one host: whether it may fire a schedule,
/// from the agent its session host binds onto scheduled sessions (if any)
/// and the agent its schedule service commissions schedules for (if any).
///
/// It is the one place the rule is written. The adapter asks it for every
/// occurrence it is given, the wait host asks it before it lends its
/// timer and before it delivers a session's wake, and the default telling
/// of an expiry asks it before anything of the schedule's target, so
/// neither a wait nor an expiry is a way around it.
struct ScheduleMandateGate<'a> {
    session_agent_binding: Option<Arc<dyn ScheduledSessionAgentBinding>>,
    schedule_service: &'a ScheduleService,
}

impl ScheduleMandateGate<'_> {
    /// Why this host does not fire `schedule`, which records
    /// `commissioned_by` as its commissioning agent; `None` when it fires
    /// it. A host that binds no agent fires every schedule when its service
    /// commissions for none (an ungoverned realm) and none when it does: it
    /// cannot bind that agent, whatever the schedule records. A host that
    /// binds an agent fires exactly the schedules that record that agent.
    fn refusal(
        &self,
        schedule: &dyn std::fmt::Display,
        commissioned_by: Option<&meerkat_core::PrincipalRef>,
    ) -> Option<String> {
        match (
            &self.session_agent_binding,
            self.schedule_service.commissioning_agent(),
        ) {
            (None, None) => None,
            (None, Some(commissioning)) => Some(format!(
                "{schedule} cannot fire: this host cannot bind agent {} onto its sessions",
                commissioning.id
            )),
            (Some(binding), _) => {
                let agent = binding.agent();
                match commissioned_by {
                    Some(commissioning) if commissioning == agent => None,
                    Some(commissioning) => Some(format!(
                        "{schedule} was commissioned by agent {} and this host acts as agent {}",
                        commissioning.id, agent.id
                    )),
                    None => Some(format!(
                        "{schedule} records no commissioning agent and this host acts as agent {}",
                        agent.id
                    )),
                }
            }
        }
    }

    /// Whether the answer for a schedule depends on what that schedule
    /// records: only a host that binds an agent reads it. For every other
    /// host the answer is the same for every schedule, the one it gives for
    /// a schedule of its own service.
    fn judges_by_the_schedules_record(&self) -> bool {
        self.session_agent_binding.is_some()
    }

    /// Why this host would not fire a schedule its own service creates now
    /// (such a schedule records the agent the service commissions for);
    /// `None` when it would.
    #[cfg(not(target_arch = "wasm32"))]
    fn refuses_own_schedules(&self) -> Option<String> {
        self.refusal(
            &"a schedule this host's own service creates",
            self.schedule_service.commissioning_agent(),
        )
    }

    /// Why this host does not fire `schedule`, as it is stored; `None` when
    /// it fires it.
    fn refuses_stored(&self, schedule: &meerkat_schedule::Schedule) -> Option<String> {
        self.refusal(
            &format_args!("schedule {}", schedule.schedule_id),
            schedule.config.commissioning_agent.as_ref(),
        )
    }

    /// Why this host does not fire the schedule `schedule_id`; `None` when
    /// it fires it. The schedule is read only where its record decides.
    async fn refuses_schedule(
        &self,
        schedule_id: &meerkat_schedule::ScheduleId,
    ) -> Result<Option<String>, ScheduleDomainError> {
        let commissioned_by = if self.judges_by_the_schedules_record() {
            self.schedule_service
                .get(schedule_id)
                .await?
                .config
                .commissioning_agent
        } else {
            None
        };
        Ok(self.refusal(
            &format_args!("schedule {schedule_id}"),
            commissioned_by.as_ref(),
        ))
    }
}

/// The label that opens the line of an expiry's facts in the request-only
/// context of the turn the host's fallback wake starts.
const SCHEDULE_EXPIRED_TURN_CONTEXT_LABEL: &str = "Schedule expired: ";

/// What the host's fallback wake says, as the authored part of the turn.
const SCHEDULE_EXPIRED_PROMPT: &str =
    "A schedule expired and names no successor. Its facts are in this turn's context.";

/// What the default wake says to the target of an expired schedule. It
/// states what the schedule's record holds, that the schedule targets the
/// session it wakes, and nothing about who made the schedule: the record
/// holds no maker.
const SCHEDULE_TARGET_EXPIRED_PROMPT: &str = "A schedule that targets this session expired and names no successor. Its facts are in this turn's context.";

/// What the default wake says to an identity an expired schedule targets
/// (a mob member, or another agent the hosts resolve), where the wake is
/// delivered to the session the identity resolves to. Like the session's
/// wake it names nobody as the schedule's maker.
const SCHEDULE_AGENT_TARGET_EXPIRED_PROMPT: &str = "A schedule that targets this agent expired and names no successor. Its facts are in this turn's context.";

/// The same where a mob host delivers the wake itself: the expired
/// schedule's facts follow as the last line of the wake's words.
const SCHEDULE_AGENT_TARGET_EXPIRED_WORDS: &str = "A schedule that targets this agent expired and names no successor. Its facts are on the next line.";

/// The typed facts of one expired schedule, as the woken turn reads them.
#[derive(Serialize)]
struct ScheduleExpiredFacts<'a> {
    schedule_id: &'a meerkat_schedule::ScheduleId,
    schedule_revision: meerkat_schedule::ScheduleRevision,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at_utc: Option<chrono::DateTime<chrono::Utc>>,
    expired_at_utc: chrono::DateTime<chrono::Utc>,
}

/// The host's telling of an expiry: a wake for the session the host
/// configured ([`SharedScheduleTargetAdapter::with_expiry_fallback`]),
/// delivered through the adapter's session host under a key of the
/// schedule and its revision.
struct ExpiryFallbackWake {
    session_host: Arc<dyn SurfaceScheduleSessionHost>,
    session_id: SessionId,
}

#[async_trait]
impl meerkat_schedule::ScheduleExpiryHost for ExpiryFallbackWake {
    async fn schedule_expired(
        &self,
        schedule: &meerkat_schedule::Schedule,
    ) -> Result<(), meerkat_schedule::ScheduleExpiryNotTold> {
        deliver_expiry_wake(
            self.session_host.as_ref(),
            &self.session_id,
            schedule,
            SCHEDULE_EXPIRED_PROMPT,
        )
        .await
    }
}

/// The telling of an expiry where the host configured nothing: a wake for
/// the target of the expired schedule, under the same key a configured
/// telling uses.
///
/// A target the schedule's own record names as a session is woken through
/// the adapter's session host, where that host does not state that the
/// session has ended
/// ([`SurfaceScheduleSessionHost::wake_session_standing`], asked before
/// any wake). A mob member the schedule targets, and an identity, are woken
/// through the adapter's mob host
/// ([`SurfaceScheduleMobHost::deliver_identity_wake`]), which reaches the
/// member's current session as a scheduled prompt for the member does; an
/// identity no mob host owns is woken as the session it resolves to. A
/// target that has ended, and a target that names nobody to wake (a session
/// each occurrence makes for itself, a flow, a helper a fire spawns, a host
/// runnable), have nobody to tell: the expiry stays recorded with nobody
/// told.
///
/// The telling is never a way around the schedule mandate gate
/// ([`ScheduleMandateGate`]): a host that would not fire the schedule
/// starts no turn for its expiry. The gate is asked first, before anything
/// of the target, and its refusal is the host's statement that it cannot
/// tell. So is a host's typed statement that it never delivers a wake to
/// the target.
struct TargetExpiryWake {
    session_host: Arc<dyn SurfaceScheduleSessionHost>,
    mob_host: Arc<dyn SurfaceScheduleMobHost>,
    schedule_service: ScheduleService,
    /// The agent the adapter's session host binds onto its scheduled
    /// sessions, as the adapter's builders tell it; `None` for a session
    /// host that binds none.
    session_agent_binding: std::sync::Mutex<Option<Arc<dyn ScheduledSessionAgentBinding>>>,
}

impl TargetExpiryWake {
    fn session_host_binds(&self, binding: Option<Arc<dyn ScheduledSessionAgentBinding>>) {
        *self
            .session_agent_binding
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = binding;
    }

    /// Why the adapter this host serves does not fire `schedule`; `None`
    /// when it fires it. The same binding and the same schedule service as
    /// the adapter's gate, so the same answers.
    fn mandate_refusal(&self, schedule: &meerkat_schedule::Schedule) -> Option<String> {
        ScheduleMandateGate {
            session_agent_binding: self
                .session_agent_binding
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
            schedule_service: &self.schedule_service,
        }
        .refuses_stored(schedule)
    }

    /// Tell the session `session_id` of the expiry, with `prompt` as the
    /// wake's words. The session host's typed standing of the session is
    /// asked before any wake.
    async fn tell_session(
        &self,
        schedule: &meerkat_schedule::Schedule,
        session_id: &SessionId,
        prompt: &str,
    ) -> Result<(), meerkat_schedule::ScheduleExpiryNotTold> {
        use meerkat_schedule::ScheduleExpiryNotTold;
        match self.session_host.wake_session_standing(session_id).await {
            Ok(WakeSessionStanding::Ended { detail }) => {
                return Err(ScheduleExpiryNotTold::nobody_to_tell(format!(
                    "the schedule's target has ended: {detail}"
                )));
            }
            Ok(WakeSessionStanding::NeverDeliveredHere { detail }) => {
                return Err(ScheduleExpiryNotTold::host_cannot_tell(detail));
            }
            Ok(_) => {}
            Err(error) => {
                return Err(ScheduleExpiryNotTold::new(format!(
                    "the standing of the schedule's target could not be read: {error}"
                )));
            }
        }
        deliver_expiry_wake(self.session_host.as_ref(), session_id, schedule, prompt).await
    }

    /// Tell the identity `identity` (a mob member's, or another the hosts
    /// of this composition resolve) of the expiry.
    ///
    /// The mob host is asked first. One that states it holds no mob of the
    /// identity is not asked to deliver. One that owns the identity
    /// delivers the wake itself, with the expiry's facts as the last line
    /// of the wake's words: its lanes take a prompt and no request-only
    /// context of the host's. An identity no mob host owns is told as the
    /// session it resolves to.
    async fn tell_identity(
        &self,
        schedule: &meerkat_schedule::Schedule,
        identity: &str,
    ) -> Result<(), meerkat_schedule::ScheduleExpiryNotTold> {
        use meerkat_schedule::ScheduleExpiryNotTold;
        let wake = ExpiryWake::of(schedule)?;
        let binding = IdentityTargetBinding::resumable(
            identity,
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::Text(format!(
                    "{SCHEDULE_AGENT_TARGET_EXPIRED_WORDS}\n{}",
                    wake.facts_line
                )),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        );
        if self.mob_host.identity_holding(&binding).await == MobIdentityHolding::NotHeldHere {
            return Err(ScheduleExpiryNotTold::host_cannot_tell(
                "this host holds no mob of the schedule's target",
            ));
        }
        match self
            .mob_host
            .deliver_identity_wake(&schedule.schedule_id, &wake.identity, &binding)
            .await
        {
            Ok(Some(IdentityWakeDelivery::Admitted(_))) => Ok(()),
            Ok(Some(IdentityWakeDelivery::Ended { detail })) => {
                Err(ScheduleExpiryNotTold::nobody_to_tell(format!(
                    "the schedule's target has ended: {detail}"
                )))
            }
            // A delivery's answer that this host does not deliver the wake
            // here stays owed and is asked again: another host of the same
            // store may deliver it. Only the refusal of the wake as one the
            // host does not deliver at all ends the telling.
            Ok(Some(IdentityWakeDelivery::NeverDeliveredHere { detail })) => {
                Err(ScheduleExpiryNotTold::new(detail))
            }
            // The mob host will not deliver the wake, by a fact no later
            // ask changes: the telling ends with nobody told and is not
            // asked for again.
            Ok(Some(IdentityWakeDelivery::Refused { detail })) => {
                Err(ScheduleExpiryNotTold::host_cannot_tell(detail))
            }
            // The mob's record of the delivery under the wake's key says
            // failed: every later ask is answered from that record, so the
            // telling ends with nobody told and is not asked for again.
            Ok(Some(IdentityWakeDelivery::DeliveryFailed { detail })) => {
                Err(ScheduleExpiryNotTold::host_cannot_tell(format!(
                    "the wake's delivery to the schedule's target ended as failed: {detail}"
                )))
            }
            Err(ScheduleDomainError::InvalidSchedule(detail)) => {
                Err(ScheduleExpiryNotTold::host_cannot_tell(detail))
            }
            Ok(None) => self.tell_resolved_identity(schedule, &binding).await,
            Err(error) => Err(ScheduleExpiryNotTold::new(error.to_string())),
        }
    }

    /// Tell an identity no mob host of this composition owns: it is told as
    /// the session it resolves to, by the mob host first and then by the
    /// session host, as a fired occurrence for it is delivered.
    async fn tell_resolved_identity(
        &self,
        schedule: &meerkat_schedule::Schedule,
        binding: &IdentityTargetBinding,
    ) -> Result<(), meerkat_schedule::ScheduleExpiryNotTold> {
        use meerkat_schedule::ScheduleExpiryNotTold;
        let resolved = match self.mob_host.resolve_identity_target(binding).await {
            Ok(None) => self.session_host.resolve_identity_target(binding).await,
            answered => answered,
        };
        match resolved {
            Ok(Some(session_id)) => {
                self.tell_session(schedule, &session_id, SCHEDULE_AGENT_TARGET_EXPIRED_PROMPT)
                    .await
            }
            Ok(None) => Err(ScheduleExpiryNotTold::host_cannot_tell(
                "no host of this composition holds the schedule's target",
            )),
            Err(ScheduleDomainError::InvalidSchedule(detail)) => {
                Err(ScheduleExpiryNotTold::host_cannot_tell(detail))
            }
            Err(error) => Err(ScheduleExpiryNotTold::new(format!(
                "the schedule's target could not be resolved: {error}"
            ))),
        }
    }
}

#[async_trait]
impl meerkat_schedule::ScheduleExpiryHost for TargetExpiryWake {
    async fn schedule_expired(
        &self,
        schedule: &meerkat_schedule::Schedule,
    ) -> Result<(), meerkat_schedule::ScheduleExpiryNotTold> {
        use meerkat_schedule::ScheduleExpiryNotTold;
        if let Some(refusal) = self.mandate_refusal(schedule) {
            return Err(ScheduleExpiryNotTold::host_cannot_tell(refusal));
        }
        match &schedule.target {
            TargetBinding::Session(binding) => {
                let Some(session_id) = binding.resolved_session_id() else {
                    return Err(ScheduleExpiryNotTold::nobody_to_tell(
                        "the schedule's target names no session to wake",
                    ));
                };
                self.tell_session(schedule, session_id, SCHEDULE_TARGET_EXPIRED_PROMPT)
                    .await
            }
            TargetBinding::Identity(binding) => {
                self.tell_identity(schedule, binding.identity()).await
            }
            TargetBinding::Mob(binding) => match binding.as_ref() {
                MobTargetBinding::Member {
                    mob_id, member_id, ..
                } => {
                    let identity = mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
                        mob_id: mob_id.clone(),
                        role: String::new(),
                        member: member_id.clone(),
                    });
                    self.tell_identity(schedule, &identity).await
                }
                _ => Err(ScheduleExpiryNotTold::nobody_to_tell(
                    "the schedule's mob target names no member to tell",
                )),
            },
            TargetBinding::HostRunnable(_) => Err(ScheduleExpiryNotTold::nobody_to_tell(
                "the schedule's target is a host runnable",
            )),
        }
    }
}

/// The parts every wake of one schedule's expiry shares: the identity it
/// is delivered under, a key of the schedule and its revision, and the
/// line of the expired schedule's typed facts.
struct ExpiryWake {
    identity: ScheduleDeliveryIdentity,
    facts_line: String,
}

impl ExpiryWake {
    fn of(
        schedule: &meerkat_schedule::Schedule,
    ) -> Result<Self, meerkat_schedule::ScheduleExpiryNotTold> {
        let not_told = |detail: String| meerkat_schedule::ScheduleExpiryNotTold::new(detail);
        let Some(ended) = schedule.ended() else {
            return Err(not_told("the schedule has not ended".to_string()));
        };
        let facts = serde_json::to_string(&ScheduleExpiredFacts {
            schedule_id: &schedule.schedule_id,
            schedule_revision: schedule.revision,
            name: schedule.config.name.as_deref(),
            expires_at_utc: schedule.expires_at_utc(),
            expired_at_utc: ended.at_utc,
        })
        .map_err(|error| not_told(format!("the expiry's facts could not be written: {error}")))?;
        let wake_key = format!(
            "schedule-expired:{}:{}",
            schedule.schedule_id, schedule.revision.0
        );
        Ok(Self {
            identity: ScheduleDeliveryIdentity {
                correlation_id: uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, wake_key.as_bytes())
                    .to_string(),
                idempotency_key: wake_key,
            },
            facts_line: format!("{SCHEDULE_EXPIRED_TURN_CONTEXT_LABEL}{facts}"),
        })
    }
}

/// Wake `session_id` for the expiry of `schedule`: the wake is the host's
/// own, outside any fired occurrence, with `prompt` as its authored part
/// and the expired schedule's typed facts in the turn's request-only
/// context, admitted under a key of the schedule and its revision. Told
/// only where the wake's input was admitted.
async fn deliver_expiry_wake(
    session_host: &dyn SurfaceScheduleSessionHost,
    session_id: &SessionId,
    schedule: &meerkat_schedule::Schedule,
    prompt: &str,
) -> Result<(), meerkat_schedule::ScheduleExpiryNotTold> {
    let not_told = |detail: String| meerkat_schedule::ScheduleExpiryNotTold::new(detail);
    let ExpiryWake {
        identity,
        facts_line,
    } = ExpiryWake::of(schedule)?;
    let context = meerkat_core::lifecycle::run_primitive::TurnRequestContext::new(facts_line)
        .map_err(|error| not_told(error.to_string()))?;
    let dispatch = ScheduledPromptDispatch {
        prompt: ContentInput::Text(prompt.to_string()),
        transient_turn_context: Some(context),
        system_prompt: None,
        render_metadata: None,
        skill_refs: Vec::new(),
        additional_instructions: Vec::new(),
        materialized_session_id: None,
    };
    // Told only where the wake's input was admitted. A delivery that
    // admitted nothing leaves the telling owed, and it is asked for again:
    // a delivery that failed (a target held from resume defers it), and a
    // delivery that answers that this host does not deliver the wake to
    // this session, which is about this host now (another runtime owner
    // serves the session) and may change. Only a host that refuses the
    // wake as one it does not deliver is not asked again (the answer the
    // trait itself gives for a wake outside a fired occurrence, and the one
    // the stock hosts give for a session they do not find or one that is
    // archived; read by its variant, as the wait host reads it): that
    // states that the host cannot tell. The standing's statement that this
    // host never delivers a wake to the session ends the telling too,
    // where one is read before this delivery is asked (the default
    // telling; the configured fallback reads none).
    match session_host
        .deliver_wake_prompt(session_id, &identity, dispatch)
        .await
    {
        Ok(WakePromptDelivery::Admitted(_)) => Ok(()),
        Ok(WakePromptDelivery::NeverDeliveredHere { detail }) => Err(not_told(detail)),
        Err(ScheduleDomainError::InvalidSchedule(detail)) => Err(
            meerkat_schedule::ScheduleExpiryNotTold::host_cannot_tell(detail),
        ),
        Err(error) => Err(not_told(error.to_string())),
    }
}

/// The wake of one fired occurrence, as the shared adapter hands it to a
/// mob host that makes the delivery itself
/// ([`SurfaceScheduleMobHost::deliver_owned_occurrence_with_wake`]).
///
/// The adapter stays the one writer of a wake's request-only context: a
/// mob host asks for it here and carries what it gets, unchanged.
pub struct ScheduledWake<'a> {
    adapter: &'a SharedScheduleTargetAdapter,
    occurrence: &'a Occurrence,
    /// The wake's one read of its schedule, made by the first question
    /// that needs it and kept for the next. `None` inside: the schedule
    /// could not be read.
    schedule: std::sync::OnceLock<Option<meerkat_schedule::Schedule>>,
}

impl<'a> ScheduledWake<'a> {
    fn new(adapter: &'a SharedScheduleTargetAdapter, occurrence: &'a Occurrence) -> Self {
        Self {
            adapter,
            occurrence,
            schedule: std::sync::OnceLock::new(),
        }
    }
}

impl ScheduledWake<'_> {
    /// The schedule of this wake as it is now, read once for the wake.
    async fn schedule(&self) -> Option<&meerkat_schedule::Schedule> {
        if let Some(read) = self.schedule.get() {
            return read.as_ref();
        }
        let read = self.adapter.schedule_for_wake(self.occurrence).await;
        self.schedule.get_or_init(|| read).as_ref()
    }

    /// Whether this wake reads a work item on this host: its schedule
    /// refers to one and the host has a reader for it. A mob host asks
    /// before it makes a member that is not live ready for the read; a
    /// wake that reads none needs nothing of the member before its
    /// delivery. The schedule is read here once and
    /// [`Self::turn_context`] uses the same read.
    pub async fn reads_a_work_item(&self) -> bool {
        let schedule = self.schedule().await;
        self.adapter.wake_reads_a_work_item(schedule)
    }

    /// The request-only context of the turn this wake starts: the wake's
    /// own line and after it one section for each reference the schedule
    /// holds, as the adapter's own session delivery writes them.
    ///
    /// `target` is the session of the member the delivery resolves: the
    /// schedule's work items are read as that session, never as the host.
    /// The member's session is the mob host's to keep live; the adapter
    /// does not ask its session host to make it live. With no session to
    /// name, the line is written and each work item answers as
    /// unavailable.
    pub async fn turn_context(
        &self,
        target: Option<&SessionId>,
    ) -> Result<meerkat_core::lifecycle::run_primitive::TurnRequestContext, ScheduleDomainError>
    {
        let schedule = self.schedule().await;
        self.adapter
            .scheduled_turn_context_of(
                self.occurrence,
                schedule,
                match target {
                    Some(session_id) => WakeReadTarget::Named(session_id),
                    None => WakeReadTarget::Unnamed,
                },
            )
            .await
    }
}

/// The session a wake's references are read as.
#[derive(Clone, Copy)]
enum WakeReadTarget<'a> {
    /// The session the adapter's own session delivery is about to be made
    /// to. The session host is asked to make it live before a work item is
    /// read for it ([`SurfaceScheduleSessionHost::make_wake_target_live`]).
    Delivered(&'a SessionId),
    /// The session a mob host named for the member it delivers to itself.
    Named(&'a SessionId),
    /// No session can be named: nothing is read.
    Unnamed,
}

pub struct SharedScheduleTargetAdapter {
    /// The governed agent this host fires schedules for, if any; see
    /// [`ScheduledSessionAgentBinding`].
    session_agent_binding: Option<Arc<dyn ScheduledSessionAgentBinding>>,
    schedule_service: ScheduleService,
    session_host: Arc<dyn SurfaceScheduleSessionHost>,
    mob_host: Arc<dyn SurfaceScheduleMobHost>,
    runnable_host: Option<Arc<dyn ScheduleRunnableHost>>,
    /// The host's read of what a schedule's wake refers to, if it attached
    /// one; see [`Self::with_wake_reader`].
    wake_reader: Option<Arc<dyn meerkat_schedule::ScheduleWakeReader>>,
    /// The host's conditions, kept here for the schedule service that
    /// holds them weakly; see [`Self::with_condition_host`].
    _condition_host: Option<Arc<dyn meerkat_schedule::ScheduleConditionHost>>,
    /// The host told of an expiry, kept here for the schedule service
    /// that holds it weakly; see [`Self::with_expiry_fallback`].
    _expiry_host: Option<Arc<dyn meerkat_schedule::ScheduleExpiryHost>>,
    /// The session the host configured for that telling.
    _expiry_fallback_session: Option<SessionId>,
    /// The telling of an expiry where the host configured none
    /// ([`TargetExpiryWake`]): the expired schedule's own target is woken.
    /// Kept here for the schedule service, which holds it weakly and asks
    /// it only while no host's own expiry host is attached, and told the
    /// agent this adapter's session host binds: it asks the mandate gate.
    default_expiry_wake: Arc<TargetExpiryWake>,
    /// The wait host of the WorkGraph store this adapter serves, if one is
    /// composed; see [`Self::with_workgraph_waits`].
    #[cfg(not(target_arch = "wasm32"))]
    workgraph_waits: Option<Arc<wait_host::WorkGraphWaitHost>>,
    /// The create-time identity-target probe attached to `schedule_service`.
    /// The service holds it weakly, so it judges for as long as this adapter
    /// (and with it the schedule host that delivers through it) lives.
    _identity_target_probe: Arc<dyn meerkat_schedule::ScheduleIdentityTargetProbe>,
}

/// Create-time identity-target deliverability judgment composed from the
/// same host pair the fire-time probe consults.
///
/// A mob host that recognizes the identity form vouches for the class even
/// when the member is currently absent: Ready, Busy, and Missing are all
/// fire-time conditions governed by `missing_target_policy`. Only an
/// identity no host recognizes (mob host disclaims it and the session host
/// probes Missing) is refused as never deliverable.
struct SurfaceIdentityTargetProbe {
    session_host: Arc<dyn SurfaceScheduleSessionHost>,
    mob_host: Arc<dyn SurfaceScheduleMobHost>,
}

#[async_trait]
impl meerkat_schedule::ScheduleIdentityTargetProbe for SurfaceIdentityTargetProbe {
    async fn probe_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<meerkat_schedule::IdentityTargetDeliverability, ScheduleDomainError> {
        if self
            .mob_host
            .probe_identity_target(binding)
            .await?
            .is_some()
        {
            return Ok(meerkat_schedule::IdentityTargetDeliverability::Deliverable);
        }
        match self.session_host.probe_identity_target(binding).await? {
            TargetProbeOutcome::Ready | TargetProbeOutcome::Busy { .. } => {
                Ok(meerkat_schedule::IdentityTargetDeliverability::Deliverable)
            }
            TargetProbeOutcome::Missing { detail } => {
                Ok(meerkat_schedule::IdentityTargetDeliverability::NeverDeliverable { detail })
            }
        }
    }
}

impl SharedScheduleTargetAdapter {
    /// Compose the delivery adapter for `schedule_service` from the surface's
    /// session and mob hosts.
    ///
    /// This also attaches both hosts to `schedule_service` as its create-time
    /// identity-target probe. The adapter owns the probe and the service holds
    /// it weakly, so the hosts judge identity targets only while this adapter
    /// lives (a schedule host keeps it until the host stops), and no clone of
    /// the service, such as one inside agent schedule tools, keeps the hosts
    /// or what they hold (a session service, mob state) alive. See
    /// [`spawn_schedule_host`] for what an identity create sees once the host
    /// has stopped.
    ///
    /// A host over a stock-governed realm passes the realm's commissioned
    /// service ([`crate::PersistenceBundle::schedule_service`]) and composes
    /// [`crate::PersistenceBundle::scheduled_session_agent_binding`] with
    /// [`Self::with_session_agent_binding`] once its session host binds
    /// scheduled sessions. Without the binding the adapter refuses each
    /// occurrence as `schedule_mandate_unavailable` when it is delivered,
    /// after the driver's target probe, before the target is resolved for
    /// delivery or a session is materialized. A service from
    /// [`ScheduleService::new`] over a governed realm's store commissions no
    /// agent, so the adapter fires its schedules unchecked and each fire
    /// materializes its session and then fails late (see Known issues).
    pub fn new(
        schedule_service: ScheduleService,
        session_host: Arc<dyn SurfaceScheduleSessionHost>,
        mob_host: Arc<dyn SurfaceScheduleMobHost>,
    ) -> Self {
        // Constructing the delivery adapter is the surface's declaration of
        // its host capabilities; attach them as the service's create-time
        // deliverability authority so `schedule_create` fails closed instead
        // of persisting schedules whose every occurrence would misfire.
        let identity_target_probe: Arc<dyn meerkat_schedule::ScheduleIdentityTargetProbe> =
            Arc::new(SurfaceIdentityTargetProbe {
                session_host: Arc::clone(&session_host),
                mob_host: Arc::clone(&mob_host),
            });
        schedule_service.attach_identity_target_probe(&identity_target_probe);
        // With no configuration of the host, an expiry that names no
        // successor is told to the schedule's own target. A host's own
        // expiry host ([`Self::with_expiry_fallback`]) is asked in its
        // place: the service asks this one only while none is attached.
        let default_expiry_wake = Arc::new(TargetExpiryWake {
            session_host: Arc::clone(&session_host),
            mob_host: Arc::clone(&mob_host),
            schedule_service: schedule_service.clone(),
            session_agent_binding: std::sync::Mutex::new(None),
        });
        let default_expiry_host: Arc<dyn meerkat_schedule::ScheduleExpiryHost> =
            Arc::clone(&default_expiry_wake) as Arc<dyn meerkat_schedule::ScheduleExpiryHost>;
        schedule_service.attach_default_expiry_host(&default_expiry_host);
        Self {
            session_agent_binding: None,
            schedule_service,
            session_host,
            mob_host,
            runnable_host: None,
            wake_reader: None,
            _condition_host: None,
            _expiry_host: None,
            _expiry_fallback_session: None,
            default_expiry_wake,
            #[cfg(not(target_arch = "wasm32"))]
            workgraph_waits: None,
            _identity_target_probe: identity_target_probe,
        }
    }

    /// Serve the waits of `store`: the schedule host this adapter delivers
    /// for becomes the timer and the deliverer of every wait opened over
    /// that store.
    ///
    /// While that host runs, its timer sits in the store's
    /// [`meerkat_workgraph::WorkWaitTimerSlot`], so `workgraph_wait` is
    /// offered by every tool surface over the same store handle, each
    /// deadline is armed as a one-off schedule on
    /// [`WORKGRAPH_WAIT_RUNNABLE`] in this adapter's schedule service, and
    /// each wake a wait owes is delivered once under the wake's own key:
    /// to a session through this adapter's session host, to a mob member
    /// through this adapter's mob host, by its identity delivery
    /// ([`SurfaceScheduleMobHost::deliver_identity_target`]) inside a fired
    /// occurrence of that runnable. When the host stops, its timer
    /// leaves the slot. An adapter built without this step serves no waits,
    /// and the slot of its store stays as it was.
    ///
    /// A wait is never a way around the schedule mandate gate (see
    /// [`Self::with_session_agent_binding`]). A host that would refuse the
    /// fire of a schedule its own service creates lends no timer, so
    /// `workgraph_wait` is not offered over the store and no wait is opened
    /// through it; it arms no carrier either. A session's wake is judged
    /// before it is delivered, as an occurrence of the wait's own timer
    /// schedule is judged; a refused wake readies and admits nothing and
    /// stays owed in the store. A host that binds an agent judges a mob
    /// member's wake by the same timer, so it arms no carrier for a wake
    /// the gate refuses and asks no mob host for it.
    ///
    /// What a host that offers the wait checks itself: the WorkGraph
    /// service opens a wait under the caller's realm and namespace. On a
    /// store that keeps named audiences it opens a wait only on an item
    /// the caller is given, and a wait on a checklist only for a reader of
    /// every audience of the namespace; it checks nothing else per item.
    /// A wait on a checklist speaks of the item's
    /// entries: its receipt carries their evidence count
    /// (`evidence_count_at_open`), and its two refusals at open say that
    /// the item has no entries or that its checklist is already complete.
    /// A host that hides some items of a namespace from some callers at a
    /// door of its own must apply that door to the item before it serves
    /// `workgraph_wait` for it.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn with_workgraph_waits(self, store: Arc<dyn meerkat_workgraph::WorkGraphStore>) -> Self {
        self.with_workgraph_waits_observed_by(store, Arc::new(chrono::Utc::now))
    }

    /// [`Self::with_workgraph_waits`] with the time source the wait host's
    /// passes observe the waits at. A host has no use for it: it reads the
    /// system clock. A test supplies a time of its own, to reach what
    /// depends on a wait's age without waiting for it.
    #[cfg(not(target_arch = "wasm32"))]
    #[doc(hidden)]
    #[must_use]
    pub fn with_workgraph_waits_observed_by(
        self,
        store: Arc<dyn meerkat_workgraph::WorkGraphStore>,
        clock: WorkGraphWaitClock,
    ) -> Self {
        self.compose_workgraph_waits(store, clock, None)
    }

    /// [`Self::with_workgraph_waits`] for a host that gives its callers
    /// named audiences: the waits of `host`'s store, with the recipient of
    /// every wake judged by the audiences `host` gives it.
    ///
    /// `host` is the host's own WorkGraph service value, the one that holds
    /// its membership source
    /// ([`meerkat_workgraph::WorkGraphService::with_audience_membership`])
    /// and its session resolver. Each recipient is bound on a copy as for
    /// its own tool calls. A waiter no longer given the item is told only
    /// that the wait on that item ID ended. A holder not given the item,
    /// or whose access cannot be established, gets no delivery at all.
    /// When a name or session resolves to a member, the member must be
    /// given the item and the wake says only what both the recorded key
    /// and the member may read. A reduced notice omits the cause and end
    /// timestamp, including when checklist details are withheld.
    ///
    /// [`Self::with_workgraph_waits`] judges every recipient as belonging
    /// to no audience. Use it when the host has no membership source.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn with_workgraph_waits_judged_by(
        self,
        host: &meerkat_workgraph::WorkGraphService,
    ) -> Self {
        self.with_workgraph_waits_judged_by_observed_by(host, Arc::new(chrono::Utc::now))
    }

    /// [`Self::with_workgraph_waits_judged_by`] with the time source the
    /// wait host's passes observe the waits at; for a test, as
    /// [`Self::with_workgraph_waits_observed_by`] is.
    #[cfg(not(target_arch = "wasm32"))]
    #[doc(hidden)]
    #[must_use]
    pub fn with_workgraph_waits_judged_by_observed_by(
        self,
        host: &meerkat_workgraph::WorkGraphService,
        clock: WorkGraphWaitClock,
    ) -> Self {
        self.compose_workgraph_waits(Arc::clone(host.store()), clock, Some(host))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn compose_workgraph_waits(
        mut self,
        store: Arc<dyn meerkat_workgraph::WorkGraphStore>,
        clock: WorkGraphWaitClock,
        recipients: Option<&meerkat_workgraph::WorkGraphService>,
    ) -> Self {
        // Both runnables are the host's own: a caller's schedule on the
        // wait runnable would be read as a wait's deadline, and a timer or
        // a carrier the host armed is a host object a caller neither makes
        // nor sees. The names are kept before the wait host exists, and a
        // host that cannot keep them serves no waits.
        let names = meerkat_schedule::HostRunnableName::parse(wait_host::WORKGRAPH_WAIT_RUNNABLE)
            .and_then(|timer| {
                meerkat_schedule::HostRunnableName::parse(
                    wait_host::WORKGRAPH_WAIT_CARRIER_RUNNABLE,
                )
                .map(|carrier| (timer, carrier))
            });
        let (timer, carrier) = match names {
            Ok(names) => names,
            Err(error) => {
                tracing::error!(
                    %error,
                    "the wait runnables' names cannot be kept; this schedule host serves no waits"
                );
                self.workgraph_waits = None;
                return self;
            }
        };
        self.workgraph_waits = wait_host::WorkGraphWaitHost::compose(
            store,
            recipients,
            self.schedule_service.clone(),
            Arc::clone(&self.session_host),
            Arc::clone(&self.mob_host),
            clock,
        );
        if let Some(waits) = &self.workgraph_waits {
            // Neither a timer nor a carrier is a caller's to see or write.
            // Every schedule service keeps both names from its
            // construction; the host keeps them again here.
            self.schedule_service.reserve_host_owned_runnable(timer);
            self.schedule_service.reserve_host_owned_runnable(carrier);
            // The wait host asks this adapter's mandate gate.
            waits.session_host_binds(self.session_agent_binding.clone());
        }
        self
    }

    /// One delivery pass over the wakes the served store owes, as the host
    /// runs it; `None` when this adapter serves no waits.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) async fn deliver_owed_workgraph_wakes(
        &self,
    ) -> Option<wait_host::WorkWaitDeliveryPass> {
        match &self.workgraph_waits {
            Some(waits) => Some(waits.deliver_owed().await),
            None => None,
        }
    }

    /// One delivery pass as a run of the reserved runnable makes it, inside
    /// the fired occurrence `occurrence`; `None` when this adapter serves no
    /// waits.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) async fn deliver_owed_workgraph_wakes_within(
        &self,
        occurrence: &Occurrence,
    ) -> Option<wait_host::WorkWaitDeliveryPass> {
        match &self.workgraph_waits {
            Some(waits) => Some(waits.deliver_owed_within(occurrence).await),
            None => None,
        }
    }

    /// For how many owed wakes the wait host remembers the member of the
    /// holder's session; `None` when this adapter serves no waits.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn workgraph_wait_holders_members_remembered(&self) -> Option<usize> {
        self.workgraph_waits
            .as_ref()
            .map(|waits| waits.holders_members_remembered())
    }

    /// One pass as a timer's run makes it: observe the waits due at
    /// `observed_at`, then deliver what the store owes; `None` when this
    /// adapter serves no waits.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) async fn observe_and_deliver_workgraph_wakes(
        &self,
        observed_at: chrono::DateTime<chrono::Utc>,
    ) -> Option<wait_host::WorkWaitDeliveryPass> {
        match &self.workgraph_waits {
            Some(waits) => Some(waits.observe_and_deliver(observed_at).await),
            None => None,
        }
    }

    /// Attach a host-runnable registry to this adapter.
    ///
    /// Default is no registry: `host_runnable` targets then probe `Missing`
    /// and deliveries fail with `TargetMissing`.
    pub fn with_runnable_host(mut self, runnable_host: Arc<dyn ScheduleRunnableHost>) -> Self {
        self.runnable_host = Some(runnable_host);
        self
    }

    /// Attach the host's read of what a schedule's wake refers to
    /// ([`meerkat_schedule::Schedule::read_at_wake`]).
    ///
    /// At each delivery of a prompt to a session this adapter resolved, it
    /// asks the reader for every work item the schedule refers to as the
    /// schedule is then, with that session as the target, and writes what
    /// the reader answers after the wake's own line in the turn's
    /// request-only context. Default is no reader: a work item then
    /// answers as unavailable in its own section and the wake fires.
    #[must_use]
    pub fn with_wake_reader(
        mut self,
        wake_reader: Arc<dyn meerkat_schedule::ScheduleWakeReader>,
    ) -> Self {
        self.wake_reader = Some(wake_reader);
        self
    }

    /// Attach the host's conditions
    /// ([`meerkat_schedule::ScheduleConditionHost`]) to the schedule
    /// service this adapter delivers for: the names a schedule may name as
    /// its condition, and the check the driver asks for before an
    /// occurrence of such a schedule fires. The adapter keeps the host and
    /// the service holds it weakly, so the conditions answer for as long
    /// as this adapter lives. Default is none: a write that names a
    /// condition is then refused.
    #[must_use]
    pub fn with_condition_host(
        mut self,
        condition_host: Arc<dyn meerkat_schedule::ScheduleConditionHost>,
    ) -> Self {
        self.schedule_service.attach_condition_host(&condition_host);
        self._condition_host = Some(condition_host);
        self
    }

    /// Wake `session_id` when a schedule of this adapter's service expires
    /// naming no successor ([`meerkat_schedule::ScheduleExpiryHost`]).
    ///
    /// The session is the host's own choice, made here in its
    /// composition: no schedule, tool argument or agent names it. The
    /// wake is the host's own, outside any fired occurrence: a short
    /// prompt, and in the turn's request-only context one line with the
    /// expired schedule's typed facts (its id, revision and name, its
    /// expiry and when the end was recorded). It is admitted under a key
    /// of the schedule and its revision, so a telling that is repeated
    /// wakes the session once. Without it the default applies: an expiry
    /// is told to the expired schedule's own target, where that target is
    /// a session the schedule names and the session has not ended (the
    /// wake then says that a schedule targeting the session expired); a
    /// schedule with any other target tells nobody. With it, the configured
    /// session is woken in the target's place.
    #[must_use]
    pub fn with_expiry_fallback(mut self, session_id: SessionId) -> Self {
        let host: Arc<dyn meerkat_schedule::ScheduleExpiryHost> = Arc::new(ExpiryFallbackWake {
            session_host: Arc::clone(&self.session_host),
            session_id: session_id.clone(),
        });
        self.schedule_service.attach_expiry_host(&host);
        self._expiry_host = Some(host);
        self._expiry_fallback_session = Some(session_id);
        self
    }

    /// Whether a host attached its wake reader to this adapter.
    #[cfg(test)]
    pub(crate) fn has_wake_reader(&self) -> bool {
        self.wake_reader.is_some()
    }

    /// Fire schedules only under `binding`'s agent: a governed host's
    /// composition supplies it (a stock-governed realm's opened agent, see
    /// [`crate::PersistenceBundle::scheduled_session_agent_binding`]). Each
    /// occurrence whose schedule records another commissioning agent, or
    /// none, fails as `schedule_mandate_unavailable` when it is delivered:
    /// after the driver's target probe (a target the probe finds missing
    /// still misfires or fails as `target_missing`), before the target is
    /// resolved for delivery or a session is materialized.
    ///
    /// This only gates. The surface's session host must itself bind the
    /// agent onto each session it materializes or revives for a fire
    /// ([`ScheduledSessionAgentBinding::bind_scheduled_session`]); no session
    /// host in this crate (nor rkat's, rkat-rpc's or the MCP server's) does
    /// yet, so a binding composed with one of them passes the gate and the
    /// fire's session still runs unbound.
    ///
    /// Without a binding, a schedule service that commissions schedules for
    /// an agent ([`ScheduleService::commissioning_agent`]) fires none of them:
    /// this host cannot bind that agent. Only a host whose service
    /// commissions none (an ungoverned realm) fires schedules unchecked.
    #[must_use]
    pub fn with_session_agent_binding(
        mut self,
        binding: Arc<dyn ScheduledSessionAgentBinding>,
    ) -> Self {
        // The wait host asks this adapter's mandate gate.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(waits) = &self.workgraph_waits {
            waits.session_host_binds(Some(Arc::clone(&binding)));
        }
        // So does the default telling of an expiry.
        self.default_expiry_wake
            .session_host_binds(Some(Arc::clone(&binding)));
        self.session_agent_binding = Some(binding);
        self
    }

    /// This host's schedule mandate gate.
    fn mandate_gate(&self) -> ScheduleMandateGate<'_> {
        ScheduleMandateGate {
            session_agent_binding: self.session_agent_binding.clone(),
            schedule_service: &self.schedule_service,
        }
    }

    /// The occurrence's failure when its schedule may not fire under this
    /// host's agent, or `None` when it may: its recorded commissioning agent
    /// is the bound agent, or this host is ungoverned.
    async fn refuse_foreign_mandate(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
    ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
        let Some(detail) = self
            .mandate_gate()
            .refuses_schedule(&occurrence.schedule_id)
            .await
            .map_err(delivery_lookup_unavailable)?
        else {
            return Ok(None);
        };
        // The driver requires every dispatch for the occurrence, a refusal
        // included, to name the session an earlier fire bound to its target.
        Ok(Some(immediate_delivery_failure(
            occurrence,
            detail,
            DeliveryFailureReason::ScheduleMandateUnavailable,
            Some(identity.correlation_id.clone()),
            bound_target_session_id(&occurrence.target_snapshot),
        )))
    }

    async fn resolve_session(
        &self,
        occurrence: &Occurrence,
        delivery_identity: &ScheduleDeliveryIdentity,
        binding: &SessionTargetBinding,
    ) -> Result<SessionResolution, ScheduleDomainError> {
        match binding {
            SessionTargetBinding::ExactSession { session_id, .. }
            | SessionTargetBinding::ResumableSession { session_id, .. } => {
                if matches!(
                    self.session_host
                        .probe_session_target(binding)
                        .await
                        .map_err(delivery_lookup_unavailable)?,
                    TargetProbeOutcome::Missing { .. }
                ) && let Some(identity) = self
                    .session_host
                    .recover_session_target_identity(binding)
                    .await
                    .map_err(delivery_lookup_unavailable)?
                {
                    match self
                        .mob_host
                        .deliver_identity_target(occurrence, delivery_identity, &identity)
                        .await
                    {
                        Ok(Some(dispatch)) => return Ok(SessionResolution::Dispatched(dispatch)),
                        Ok(None) => {}
                        Err(deferred @ ScheduleDomainError::DeliveryRepairDeferred { .. }) => {
                            return Err(deferred);
                        }
                        Err(error) => {
                            return Ok(SessionResolution::Dispatched(immediate_delivery_failure(
                                occurrence,
                                error.to_string(),
                                DeliveryFailureReason::TargetMaterializationFailed,
                                Some(delivery_identity.correlation_id.clone()),
                                None,
                            )));
                        }
                    }
                    return self
                        .resolve_identity(occurrence, delivery_identity, &identity)
                        .await;
                }
                Ok(SessionResolution::Resolved(ResolvedScheduledSession {
                    session_id: session_id.clone(),
                    materialized_session_id: None,
                }))
            }
            SessionTargetBinding::MaterializeOnDemandSession {
                bound_session_id: Some(session_id),
                ..
            } => Ok(SessionResolution::Resolved(ResolvedScheduledSession {
                session_id: session_id.clone(),
                materialized_session_id: Some(session_id.clone()),
            })),
            SessionTargetBinding::MaterializeOnDemandSession {
                create,
                action: _,
                bound_session_id: None,
            } => {
                // Layer B: defensive contractual reuse guard. The in-flight
                // occurrence snapshot can be stale — a prior attempt may have
                // committed the bound id to the authoritative schedule target
                // (and pending occurrences) after this snapshot was claimed.
                // Re-read the authoritative binding for THIS occurrence before
                // materializing; if a session is already bound, reuse it and
                // never mint a second one.
                if let Some(bound) = self.authoritative_bound_session_id(occurrence).await? {
                    // A lookup can see a successor's session. Recheck the
                    // dispatch that requested it before a fresh admission.
                    self.schedule_service
                        .bind_materialized_session_for_occurrence(occurrence, &bound)
                        .await
                        .map_err(delivery_lookup_unavailable)?;
                    return Ok(SessionResolution::Resolved(ResolvedScheduledSession {
                        session_id: bound.clone(),
                        materialized_session_id: Some(bound),
                    }));
                }
                // The stored spec is judged where its session would be
                // built, whoever wrote it and whenever: a member no writer
                // may write, a label this host keeps for itself, or a realm
                // that is not the schedule's own (the realm this host's
                // schedule service stands in), builds no session. The
                // occurrence fails naming the member, and the schedule
                // stays for its writer to change.
                let own_realm = self.schedule_service.realm();
                if let Some(refusal) = create
                    .fire_refusal(own_realm.as_ref())
                    .or_else(|| self.schedule_service.reserved_session_label_in(create))
                {
                    return Ok(SessionResolution::Dispatched(immediate_delivery_failure(
                        occurrence,
                        format!("no session is created for this schedule: {refusal}"),
                        DeliveryFailureReason::TargetMaterializationFailed,
                        Some(delivery_identity.correlation_id.clone()),
                        None,
                    )));
                }
                // The spec is handed to the session host as it is stored. A
                // realm it names is the schedule's own, or the fire was
                // refused above; where it names none, the session host
                // places the session.
                match self
                    .session_host
                    .materialize_session(occurrence, create)
                    .await
                {
                    Ok(session_id) => {
                        if let Err(error) = self
                            .schedule_service
                            .bind_materialized_session_for_occurrence(occurrence, &session_id)
                            .await
                        {
                            // Never admit a new prompt after losing the binding
                            // transaction. Recovery rechecks the stable identity.
                            return Err(delivery_lookup_unavailable(error));
                        }
                        Ok(SessionResolution::Resolved(ResolvedScheduledSession {
                            session_id: session_id.clone(),
                            materialized_session_id: Some(session_id),
                        }))
                    }
                    Err(error) => Ok(SessionResolution::Dispatched(immediate_delivery_failure(
                        occurrence,
                        error.to_string(),
                        DeliveryFailureReason::TargetMaterializationFailed,
                        Some(delivery_identity.correlation_id.clone()),
                        None,
                    ))),
                }
            }
        }
    }

    /// Re-read the authoritative bound session id for `occurrence`.
    ///
    /// `bind_materialized_session_for_occurrence` commits the materialized id
    /// to the schedule, dispatch and pending occurrences. If a legacy attempt
    /// committed that bind but died before the in-flight snapshot was synced,
    /// the occurrence handed to `resolve_session` can still report
    /// `bound_session_id: None`. This consults the freshest authoritative
    /// state — the re-read occurrence first, then the schedule target — so the
    /// adapter never materializes a second session for an already-bound
    /// occurrence. An unreadable binding cannot justify materialization
    /// or an absence report on redelivery.
    async fn authoritative_bound_session_id(
        &self,
        occurrence: &Occurrence,
    ) -> Result<Option<SessionId>, ScheduleDomainError> {
        let store = self.schedule_service.store();

        if let Some(current) = store
            .get_occurrence(&occurrence.occurrence_id)
            .await
            .map_err(delivery_lookup_unavailable)?
            && let TargetBinding::Session(binding) = &current.target_snapshot
            && let Some(session_id) = binding.resolved_session_id()
        {
            return Ok(Some(session_id.clone()));
        }

        if let Some(schedule) = store
            .get_schedule(&occurrence.schedule_id)
            .await
            .map_err(delivery_lookup_unavailable)?
            && schedule.revision == occurrence.schedule_revision
            && let TargetBinding::Session(binding) = &schedule.target
            && let Some(session_id) = binding.resolved_session_id()
        {
            return Ok(Some(session_id.clone()));
        }

        Ok(None)
    }

    /// Only a successful lookup can establish that no session owns this identity.
    async fn lookup_identity_session(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<ResolvedScheduledSession>, ScheduleDomainError> {
        let session = match self.mob_host.resolve_identity_target(binding).await {
            Ok(None) => self.session_host.resolve_identity_target(binding).await,
            answer => answer,
        }
        .map_err(delivery_lookup_unavailable)?;
        Ok(session.map(|session_id| ResolvedScheduledSession {
            session_id,
            materialized_session_id: None,
        }))
    }

    /// The projection names today's resident, while the occurrence owns
    /// the session of a delivery already exposed to the runtime. Re-read the
    /// occurrence even on same-claim retries: the driver can still have its
    /// pre-delivery snapshot after losing the admission reply.
    async fn resolve_resident_delivery(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
        existing_only: bool,
    ) -> Result<SessionResolution, ScheduleDomainError> {
        let projection = self.lookup_identity_session(binding).await;
        let store = self.schedule_service.store();
        let current = store
            .get_occurrence(&occurrence.occurrence_id)
            .await
            .map_err(delivery_lookup_unavailable)?
            .ok_or_else(|| delivery_lookup_unavailable("resident occurrence unavailable"))?;
        if current.target_snapshot != occurrence.target_snapshot
            || current.attempt_count != occurrence.attempt_count
            || ScheduleDeliveryIdentity::for_occurrence(&current) != *identity
        {
            return Err(delivery_lookup_unavailable("resident occurrence changed"));
        }
        let session = match projection {
            Err(_) if current.has_resident_session() => None,
            result => result?,
        };
        let token = occurrence
            .claim_token()
            .ok_or_else(|| delivery_lookup_unavailable("resident dispatch has no claim"))?;
        let now = store
            .get_store_time_utc()
            .await
            .map_err(delivery_lookup_unavailable)?;
        let write = current
            .resolve_resident_session(
                token,
                session.as_ref().map(|resolved| &resolved.session_id),
                existing_only,
                now,
            )
            .map_err(delivery_lookup_unavailable)?
            .into_authorized_write();
        let commit = store
            .commit_occurrence_write(write)
            .await
            .map_err(delivery_lookup_unavailable)?;
        let [
            meerkat_schedule::OccurrenceLifecycleEffect::ResidentSessionResolved {
                session_id,
                observe_only,
            },
        ] = commit.effects()
        else {
            return Err(delivery_lookup_unavailable(
                "missing resident session disposition",
            ));
        };
        if *observe_only {
            return self
                .session_host
                .recover_resident_admission(session_id, commit.successor(), identity)
                .await
                .map(SessionResolution::Dispatched);
        }
        Ok(SessionResolution::Resolved(ResolvedScheduledSession {
            session_id: session_id.clone(),
            materialized_session_id: None,
        }))
    }

    async fn resolve_identity(
        &self,
        occurrence: &Occurrence,
        delivery_identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
    ) -> Result<SessionResolution, ScheduleDomainError> {
        match self.lookup_identity_session(binding).await? {
            Some(session) => Ok(SessionResolution::Resolved(session)),
            None => Ok(SessionResolution::Dispatched(immediate_delivery_failure(
                occurrence,
                format!(
                    "scheduled identity target not found: {}",
                    binding.identity()
                ),
                DeliveryFailureReason::TargetMaterializationFailed,
                Some(delivery_identity.correlation_id.clone()),
                None,
            ))),
        }
    }

    /// Explicit one-time compatibility boundary for released schedules whose
    /// durable target is a recoverable Session id rather than an identity.
    ///
    /// This intentionally performs catalog-wide work and therefore must be
    /// invoked by an owning activation/migration transaction, never by the
    /// long-lived schedule worker or its restart supervisor. The caller owns
    /// recording completion before starting the worker.
    pub async fn migrate_recoverable_session_targets(&self) -> Result<usize, ScheduleDomainError> {
        let schedules = self
            .schedule_service
            .store()
            .list_schedules(ScheduleFilter {
                include_deleted: false,
                ..ScheduleFilter::default()
            })
            .await?;
        let mut migrated = 0usize;

        for schedule in schedules {
            let TargetBinding::Session(binding) = &schedule.target else {
                continue;
            };
            let Some(identity) = self
                .session_host
                .recover_session_target_identity(binding)
                .await?
            else {
                continue;
            };
            self.schedule_service
                .update(
                    &schedule.schedule_id,
                    UpdateScheduleRequest {
                        expected_revision: Some(schedule.revision),
                        target: Some(TargetBinding::identity(identity)),
                        ..UpdateScheduleRequest::default()
                    },
                )
                .await?;
            migrated += 1;
        }

        Ok(migrated)
    }

    /// The request-only context of the turn a fired occurrence wakes in the
    /// session `target`. This is the one writer of
    /// [`ScheduledPromptDispatch::transient_turn_context`]: its first line
    /// is the wake's typed facts ([`scheduled_wake_line`]), and after it
    /// comes one section for each reference the schedule holds
    /// ([`Self::read_at_wake_sections`]). A wake of a schedule that holds
    /// no reference is that first line alone.
    async fn scheduled_turn_context(
        &self,
        occurrence: &Occurrence,
        target: WakeReadTarget<'_>,
    ) -> Result<meerkat_core::lifecycle::run_primitive::TurnRequestContext, ScheduleDomainError>
    {
        let schedule = self.schedule_for_wake(occurrence).await;
        self.scheduled_turn_context_of(occurrence, schedule.as_ref(), target)
            .await
    }

    /// [`Self::scheduled_turn_context`] over a read of the schedule its
    /// caller already made for this wake ([`Self::schedule_for_wake`]).
    async fn scheduled_turn_context_of(
        &self,
        occurrence: &Occurrence,
        schedule: Option<&meerkat_schedule::Schedule>,
        target: WakeReadTarget<'_>,
    ) -> Result<meerkat_core::lifecycle::run_primitive::TurnRequestContext, ScheduleDomainError>
    {
        let mut context = scheduled_wake_line(occurrence)?;
        for section in self
            .read_at_wake_sections(occurrence, schedule, target)
            .await?
        {
            context.push('\n');
            context.push_str(&section);
        }
        meerkat_core::lifecycle::run_primitive::TurnRequestContext::new(context)
            .map_err(|error| ScheduleDomainError::Internal(error.to_string()))
    }

    /// The schedule of `occurrence` as it is now, read for its wake: the
    /// one store read a wake makes. `None` when it cannot be read, which
    /// is logged here.
    async fn schedule_for_wake(
        &self,
        occurrence: &Occurrence,
    ) -> Option<meerkat_schedule::Schedule> {
        match self.schedule_service.get(&occurrence.schedule_id).await {
            Ok(schedule) => Some(schedule),
            Err(error) => {
                tracing::warn!(
                    schedule_id = %occurrence.schedule_id,
                    occurrence_id = %occurrence.occurrence_id,
                    error = %error,
                    "the references of a schedule could not be read at its wake; the wake says so"
                );
                None
            }
        }
    }

    /// Whether a wake of `schedule` reads a work item on this host: the
    /// schedule refers to one and a reader is attached
    /// ([`Self::with_wake_reader`]).
    fn wake_reads_a_work_item(&self, schedule: Option<&meerkat_schedule::Schedule>) -> bool {
        self.wake_reader.is_some()
            && schedule.is_some_and(|schedule| {
                schedule.read_at_wake().iter().any(|reference| {
                    matches!(
                        reference,
                        meerkat_schedule::ScheduleWakeReference::WorkItem { .. }
                    )
                })
            })
    }

    /// What the wake of `occurrence` reads for the turn it starts in
    /// `target`: one section for each reference of the schedule as the
    /// schedule is now, in the schedule's order
    /// ([`meerkat_schedule::Schedule::read_at_wake`]). Nothing here was
    /// read when the occurrence was planned and nothing read is stored: a
    /// redelivery reads again.
    ///
    /// A work item is read by the host's reader as `target`
    /// ([`Self::with_wake_reader`]); without a reader it answers as
    /// unavailable. A file is named and not read: this host opens no file
    /// for a wake, and the path goes to the turn as it was given. A
    /// reference of a kind this build does not answer says so. Each
    /// outcome is its own section's, so one item that cannot be
    /// read costs only itself and the wake fires. When the schedule itself
    /// could not be read (`schedule` is `None`), the wake fires with one
    /// line that says its references are not known. With no `target` to
    /// read as (a mob host
    /// that cannot name the member's session), nothing is read: each
    /// reference answers as it does where no reader is attached.
    ///
    /// The target of the adapter's own session delivery may be a session
    /// the host only stores, whose tools the reader cannot read. Before a
    /// work item is read for it, the session host is asked to make it live
    /// ([`SurfaceScheduleSessionHost::make_wake_target_live`]). A refusal
    /// is logged and fails nothing: the items then answer as they do for a
    /// target that is not live, and the delivery is made as before.
    async fn read_at_wake_sections(
        &self,
        occurrence: &Occurrence,
        schedule: Option<&meerkat_schedule::Schedule>,
        target: WakeReadTarget<'_>,
    ) -> Result<Vec<String>, ScheduleDomainError> {
        let written = |section: Result<String, serde_json::Error>| {
            section.map_err(|error| {
                ScheduleDomainError::Internal(format!(
                    "what the wake of occurrence {} read could not be written: {error}",
                    occurrence.occurrence_id
                ))
            })
        };
        let Some(schedule) = schedule else {
            return Ok(vec![written(
                meerkat_schedule::ScheduleWakeReference::unreadable_list_section(chrono::Utc::now()),
            )?]);
        };
        if let WakeReadTarget::Delivered(session_id) = target
            && self.wake_reads_a_work_item(Some(schedule))
            && let Err(error) = self.session_host.make_wake_target_live(session_id).await
        {
            tracing::warn!(
                schedule_id = %occurrence.schedule_id,
                occurrence_id = %occurrence.occurrence_id,
                session_id = %session_id,
                error = %error,
                "the target of a wake was not made live before its work items were read; they answer as unavailable unless it is live already"
            );
        }
        let read_as = match target {
            WakeReadTarget::Delivered(session_id) | WakeReadTarget::Named(session_id) => {
                Some(session_id)
            }
            WakeReadTarget::Unnamed => None,
        };
        let mut sections = Vec::with_capacity(schedule.read_at_wake().len());
        for reference in schedule.read_at_wake() {
            let answer = match read_as {
                Some(target) => {
                    reference
                        .answer_for_wake(self.wake_reader.as_deref(), target)
                        .await
                }
                None => reference.answer_without_a_reader(),
            };
            sections.push(written(
                reference.turn_context_section(&answer, chrono::Utc::now()),
            )?);
        }
        Ok(sections)
    }

    async fn deliver_session_action(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        resolved: ResolvedScheduledSession,
        action: &ScheduledSessionAction,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        match action {
            ScheduledSessionAction::Prompt {
                prompt,
                system_prompt,
                render_metadata,
                skill_refs,
                additional_instructions,
            } => {
                let transient_turn_context = Some(
                    self.scheduled_turn_context(
                        occurrence,
                        WakeReadTarget::Delivered(&resolved.session_id),
                    )
                    .await?,
                );
                self.session_host
                    .deliver_prompt(
                        &resolved.session_id,
                        occurrence,
                        identity,
                        ScheduledPromptDispatch {
                            prompt: prompt.clone(),
                            transient_turn_context,
                            system_prompt: system_prompt.clone(),
                            render_metadata: render_metadata.clone(),
                            skill_refs: skill_refs.clone(),
                            additional_instructions: additional_instructions.clone(),
                            materialized_session_id: resolved.materialized_session_id,
                        },
                    )
                    .await
            }
            ScheduledSessionAction::Event {
                event_type,
                payload,
                render_metadata,
            } => {
                self.session_host
                    .deliver_event(
                        &resolved.session_id,
                        occurrence,
                        identity,
                        ScheduledEventDispatch {
                            event_type: event_type.clone(),
                            payload: payload.clone(),
                            render_metadata: render_metadata.clone(),
                            materialized_session_id: resolved.materialized_session_id,
                        },
                    )
                    .await
            }
        }
    }

    /// Dispatch a `host_runnable` target through the in-process runnable seam.
    ///
    /// Failure mapping for an in-process callback (deliberate decision):
    /// - unregistered runnable or no configured registry → `TargetMissing`
    ///   (the named target does not exist on this host);
    /// - a callback's `Failed` → `RuntimeRejected`
    /// - `DeliveryRepairDeferred` leaves the occurrence open for recovery
    ///   under the same delivery key.
    /// - `TransportError` is deliberately NOT reachable: there is no
    ///   transport hop in an in-process invocation, so no outcome can
    ///   honestly be a transport fault. (Counter-precedent: mob targets own
    ///   the target-kind-specific `MobRejected` reason; host runnables map
    ///   onto the existing shared reasons instead of minting a new
    ///   machine-vocabulary variant.)
    fn deliver_host_runnable(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &HostRunnableTargetBinding,
    ) -> DeliveryDispatch {
        // A wait deadline and a wait's carrier are this adapter's own
        // runnables, handled before the host's registry so that no registry
        // can shadow them. Without a wait host each name is a runnable like
        // any other.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(waits) = &self.workgraph_waits
            && wait_host::WorkGraphWaitHost::is_wait_runnable(&binding.runnable)
        {
            return waits.deliver_reserved_occurrence(occurrence, identity, binding);
        }
        let Some(runnable_host) = &self.runnable_host else {
            return immediate_delivery_failure(
                occurrence,
                format!(
                    "host runnable '{}' is unavailable: no runnable registry is configured on this surface",
                    binding.runnable
                ),
                DeliveryFailureReason::TargetMissing,
                Some(identity.correlation_id.clone()),
                None,
            );
        };
        if runnable_host.probe_runnable(&binding.runnable) == RunnableProbe::Unknown {
            return immediate_delivery_failure(
                occurrence,
                format!("host runnable '{}' is not registered", binding.runnable),
                DeliveryFailureReason::TargetMissing,
                Some(identity.correlation_id.clone()),
                None,
            );
        }

        let invocation = HostRunnableInvocation {
            occurrence_id: occurrence.occurrence_id.clone(),
            schedule_id: occurrence.schedule_id.clone(),
            delivery_idempotency_key: identity.idempotency_key.clone(),
            runnable: binding.runnable.clone(),
            trigger_time: occurrence.due_at_utc,
            params: binding.params.clone().map(HostRunnableParams::into_raw),
        };
        let runnable_host = Arc::clone(runnable_host);
        async_completion_dispatch(
            occurrence,
            Some(identity.correlation_id.clone()),
            Box::pin(async move {
                Ok(match runnable_host.run_occurrence(invocation).await {
                    Ok(_) => DeliveryTerminal::completed(None),
                    Err(meerkat_schedule::HostRunnableError::DeliveryRepairDeferred { detail }) => {
                        return Err(ScheduleDomainError::DeliveryRepairDeferred { detail });
                    }
                    // Unregistered is the same semantic condition the probe
                    // reports as Unknown: one condition, one terminal class,
                    // regardless of where it is detected.
                    Err(error @ meerkat_schedule::HostRunnableError::Unregistered { .. }) => {
                        DeliveryTerminal::delivery_failed(
                            error.to_string(),
                            DeliveryFailureReason::TargetMissing,
                        )
                    }
                    Err(error @ meerkat_schedule::HostRunnableError::Failed { .. }) => {
                        DeliveryTerminal::delivery_failed(
                            error.to_string(),
                            DeliveryFailureReason::RuntimeRejected,
                        )
                    }
                })
            }),
        )
    }
}

#[async_trait]
impl ScheduleTargetProbe for SharedScheduleTargetAdapter {
    async fn probe_target(
        &self,
        occurrence: &Occurrence,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        match &occurrence.target_snapshot {
            TargetBinding::Session(binding) => {
                let probe = self.session_host.probe_session_target(binding).await?;
                if matches!(probe, TargetProbeOutcome::Missing { .. })
                    && let Some(identity) = self
                        .session_host
                        .recover_session_target_identity(binding)
                        .await?
                {
                    if let Some(probe) = self.mob_host.probe_identity_target(&identity).await? {
                        return Ok(probe);
                    }
                    return self.session_host.probe_identity_target(&identity).await;
                }
                Ok(probe)
            }
            TargetBinding::Identity(binding) => {
                if let Some(probe) = self.mob_host.probe_identity_target(binding).await? {
                    return Ok(probe);
                }
                self.session_host.probe_identity_target(binding).await
            }
            TargetBinding::Mob(binding) => self.mob_host.probe_mob_target(binding).await,
            TargetBinding::HostRunnable(binding) => {
                // The runnables of wait deadlines and of carriers are this
                // adapter's own: they are answered before the host's
                // registry is looked at.
                #[cfg(not(target_arch = "wasm32"))]
                if self.workgraph_waits.is_some()
                    && wait_host::WorkGraphWaitHost::is_wait_runnable(&binding.runnable)
                {
                    return Ok(TargetProbeOutcome::Ready);
                }
                let Some(runnable_host) = &self.runnable_host else {
                    return Ok(TargetProbeOutcome::Missing {
                        detail: Some(format!(
                            "host runnable '{}' is unavailable: no runnable registry is configured on this surface",
                            binding.runnable
                        )),
                    });
                };
                Ok(match runnable_host.probe_runnable(&binding.runnable) {
                    RunnableProbe::Registered => TargetProbeOutcome::Ready,
                    RunnableProbe::Unknown => TargetProbeOutcome::Missing {
                        detail: Some(format!(
                            "host runnable '{}' is not registered",
                            binding.runnable
                        )),
                    },
                })
            }
        }
    }
}

#[async_trait]
impl ScheduleTargetDelivery for SharedScheduleTargetAdapter {
    async fn deliver_occurrence(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        // A governed host fires a schedule only under the agent whose mandate
        // commissioned it: refused here, after the driver's target probe and
        // before the target is resolved for delivery or materialized.
        if let Some(refused) = self.refuse_foreign_mandate(occurrence, identity).await? {
            return Ok(refused);
        }
        match &occurrence.target_snapshot {
            TargetBinding::Session(binding) => {
                let resolved = match self.resolve_session(occurrence, identity, binding).await? {
                    SessionResolution::Resolved(resolved) => resolved,
                    SessionResolution::Dispatched(dispatch) => return Ok(dispatch),
                };

                self.deliver_session_action(occurrence, identity, resolved, binding.action())
                    .await
            }
            TargetBinding::Identity(binding) => {
                let wake = ScheduledWake::new(self, occurrence);
                if !occurrence.has_resident_session()
                    && let Some(dispatch) = self
                        .mob_host
                        .deliver_owned_occurrence_with_wake(occurrence, identity, &wake)
                        .await?
                {
                    return Ok(dispatch);
                }
                let resolution = if parse_mob_member_schedule_identity(binding.identity()).is_some()
                {
                    self.resolve_resident_delivery(occurrence, identity, binding, false)
                        .await?
                } else {
                    self.resolve_identity(occurrence, identity, binding).await?
                };
                let resolved = match resolution {
                    SessionResolution::Resolved(resolved) => resolved,
                    SessionResolution::Dispatched(dispatch) => return Ok(dispatch),
                };
                self.deliver_session_action(occurrence, identity, resolved, binding.action())
                    .await
            }
            TargetBinding::Mob(binding) => {
                let wake = ScheduledWake::new(self, occurrence);
                match self
                    .mob_host
                    .deliver_owned_occurrence_with_wake(occurrence, identity, &wake)
                    .await?
                {
                    Some(dispatch) => Ok(dispatch),
                    // A host that answers none for a mob target leaves it
                    // to its released delivery.
                    None => {
                        self.mob_host
                            .deliver_mob_target(occurrence, identity, binding)
                            .await
                    }
                }
            }
            TargetBinding::HostRunnable(binding) => {
                Ok(self.deliver_host_runnable(occurrence, identity, binding))
            }
        }
    }

    /// Redeliver a reclaimed occurrence whose earlier attempt recorded its
    /// dispatch. Nothing is materialized or created first: an on-demand
    /// session target the occurrence holds unbound is looked for only where an
    /// earlier attempt could have admitted it
    /// (`Self::deliver_existing_unbound_session`). A session target's
    /// runtime admission may only deduplicate against the earlier input (the
    /// runtime's deduplicate-only admission, decided where it decides
    /// deduplication); mob targets and mob-owned identities go to the mob
    /// host.
    #[cfg(not(target_arch = "wasm32"))]
    async fn deliver_existing_occurrence(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        existing: ExistingDelivery,
    ) -> Result<ExistingDeliveryAnswer, ScheduleDomainError> {
        if let Some(refused) = self.refuse_foreign_mandate(occurrence, identity).await? {
            return Ok(ExistingDeliveryAnswer::Dispatch(refused));
        }
        match &occurrence.target_snapshot {
            TargetBinding::Session(binding) => {
                let session_id = match binding.as_ref() {
                    SessionTargetBinding::ExactSession { session_id, .. }
                    | SessionTargetBinding::ResumableSession { session_id, .. } => {
                        session_id.clone()
                    }
                    SessionTargetBinding::MaterializeOnDemandSession {
                        bound_session_id: Some(session_id),
                        ..
                    } => session_id.clone(),
                    SessionTargetBinding::MaterializeOnDemandSession {
                        bound_session_id: None,
                        ..
                    } => {
                        return self
                            .deliver_existing_unbound_session(
                                occurrence,
                                identity,
                                binding.action(),
                                existing,
                            )
                            .await;
                    }
                };
                let materialized_session_id = bound_target_session_id(&occurrence.target_snapshot);
                let resolved = ResolvedScheduledSession {
                    session_id,
                    materialized_session_id,
                };
                self.deliver_existing_session_action(
                    occurrence,
                    identity,
                    resolved,
                    binding.action(),
                    existing,
                )
                .await
            }
            TargetBinding::Identity(binding) => {
                if !occurrence.has_resident_session()
                    && let Some(answer) = self
                        .mob_host
                        .deliver_existing_identity_target(occurrence, identity, binding, existing)
                        .await?
                {
                    return Ok(answer);
                }
                let resolved = if parse_mob_member_schedule_identity(binding.identity()).is_some() {
                    match self
                        .resolve_resident_delivery(occurrence, identity, binding, true)
                        .await?
                    {
                        SessionResolution::Resolved(resolved) => resolved,
                        SessionResolution::Dispatched(dispatch) => {
                            return Ok(ExistingDeliveryAnswer::Dispatch(dispatch));
                        }
                    }
                } else if let Some(resolved) = self.lookup_identity_session(binding).await? {
                    resolved
                } else {
                    return Ok(existing_delivery_absent(occurrence, identity, existing));
                };
                self.deliver_existing_session_action(
                    occurrence,
                    identity,
                    resolved,
                    binding.action(),
                    existing,
                )
                .await
            }
            TargetBinding::Mob(binding) => {
                self.mob_host
                    .deliver_existing_mob_target(occurrence, identity, binding, existing)
                    .await
            }
            // An in-process callback keeps no admission record: an admitted
            // one runs as before, an unproven late one is never run fresh.
            // A wait deadline and a carrier are the exception: such a run only
            // observes the store at the host's own time and delivers each
            // owed wake under the wake's own key, so running it again,
            // however late, wakes nobody twice.
            TargetBinding::HostRunnable(binding) => match existing {
                ExistingDelivery::Admitted => Ok(ExistingDeliveryAnswer::Dispatch(
                    self.deliver_host_runnable(occurrence, identity, binding),
                )),
                _ if self.workgraph_waits.is_some()
                    && wait_host::WorkGraphWaitHost::is_wait_runnable(&binding.runnable) =>
                {
                    Ok(ExistingDeliveryAnswer::Dispatch(
                        self.deliver_host_runnable(occurrence, identity, binding),
                    ))
                }
                _ => Ok(ExistingDeliveryAnswer::NotAdmittedPastDeadline),
            },
        }
    }
}

/// The answer for a redelivery whose target holds no earlier admission: an
/// admitted one fails with nothing admitted, an unproven late one was never
/// admitted.
#[cfg(not(target_arch = "wasm32"))]
fn existing_delivery_absent(
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    existing: ExistingDelivery,
) -> ExistingDeliveryAnswer {
    match existing {
        ExistingDelivery::Admitted => ExistingDeliveryAnswer::Dispatch(immediate_delivery_failure(
            occurrence,
            "the admitted input is no longer known to the target; nothing was admitted".to_string(),
            DeliveryFailureReason::RuntimeRejected,
            Some(identity.correlation_id.clone()),
            None,
        )),
        ExistingDelivery::UnprovenBusy => ExistingDeliveryAnswer::NotAdmittedWhileBusy,
        _ => ExistingDeliveryAnswer::NotAdmittedPastDeadline,
    }
}

/// A redelivery in progress whose runtime admission may only deduplicate
/// against the earlier input ([`ExistingDelivery`]). The adapter sets it
/// around the session host's delivery. Each admission helper reads the
/// scope in `reconcile_fenced_schedule_input` and uses the runtime's
/// deduplicate-only admission while it is set. `not_admitted` records that
/// an unproven late redelivery found no earlier admission; `consumed` that
/// the helper read the scope, the witness that the host admitted through it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct ExistingAdmissionScope {
    existing: ExistingDelivery,
    not_admitted: Arc<std::sync::atomic::AtomicBool>,
    consumed: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(not(target_arch = "wasm32"))]
tokio::task_local! {
    static EXISTING_ADMISSION: ExistingAdmissionScope;
}

/// The redelivery scope of the current delivery, if any.
#[cfg(not(target_arch = "wasm32"))]
fn existing_admission_scope() -> Option<ExistingAdmissionScope> {
    EXISTING_ADMISSION.try_with(Clone::clone).ok()
}

impl SharedScheduleTargetAdapter {
    /// Redeliver to an on-demand session target the occurrence holds unbound.
    ///
    /// Nothing is materialized. The binding is read again first, as the
    /// ordinary delivery does before it materializes: another attempt may
    /// have committed it since this occurrence was claimed. Without one, the
    /// occurrence's own deterministic session
    /// ([`Occurrence::materialized_session_id`]) is probed read-only, since an
    /// earlier attempt that materialized and admitted into it while no bind
    /// reached this occurrence left the admission only there. Only a missing
    /// session proves absence. An unavailable probe defers the redelivery.
    ///
    /// The dispatch reports the probed session as materialized only when the
    /// runtime found the earlier admission in it (deduplicated), so the
    /// driver binds and records it exactly as it does for an ordinary
    /// dispatch; a failure, or nothing admitted, binds nothing.
    ///
    /// A fresh materialization binds the occurrence and schedule before
    /// admission. A competing first bind defers submission. For a custom
    /// adapter that has already admitted elsewhere, a recorded session
    /// stays pinned to that occurrence across reclaim. Legacy admissions
    /// lost before *any* session was recorded may still need repair.
    #[cfg(not(target_arch = "wasm32"))]
    async fn deliver_existing_unbound_session(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        action: &ScheduledSessionAction,
        existing: ExistingDelivery,
    ) -> Result<ExistingDeliveryAnswer, ScheduleDomainError> {
        if let Some(bound) = self.authoritative_bound_session_id(occurrence).await? {
            let resolved = ResolvedScheduledSession {
                session_id: bound.clone(),
                materialized_session_id: Some(bound),
            };
            return self
                .deliver_existing_session_action(occurrence, identity, resolved, action, existing)
                .await;
        }
        let session_id = occurrence.materialized_session_id();
        let probe = SessionTargetBinding::ExactSession {
            session_id: session_id.clone(),
            action: action.clone(),
        };
        match self
            .session_host
            .probe_session_target(&probe)
            .await
            .map_err(delivery_lookup_unavailable)?
        {
            TargetProbeOutcome::Ready | TargetProbeOutcome::Busy { .. } => {}
            TargetProbeOutcome::Missing { .. } => {
                return Ok(existing_delivery_absent(occurrence, identity, existing));
            }
        }
        let resolved = ResolvedScheduledSession {
            session_id: session_id.clone(),
            materialized_session_id: None,
        };
        let answer = self
            .deliver_existing_session_action(occurrence, identity, resolved, action, existing)
            .await?;
        let mut dispatch = match answer {
            ExistingDeliveryAnswer::Dispatch(dispatch) => dispatch,
            not_dispatched => return Ok(not_dispatched),
        };
        let found_earlier_admission = dispatch.receipt.stage
            == DeliveryReceiptStage::DispatchAccepted
            && matches!(
                dispatch.receipt.runtime_outcome,
                Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
            );
        if found_earlier_admission {
            dispatch.materialized_session_id = Some(session_id.clone());
            dispatch.receipt.materialized_session_id = Some(session_id);
        }
        Ok(ExistingDeliveryAnswer::Dispatch(dispatch))
    }

    /// Deliver a session action as a redelivery that may only find the
    /// earlier admission.
    ///
    /// A session host that does not decide an existing-only admission
    /// ([`SurfaceScheduleSessionHost::decides_existing_admission`]) is never
    /// asked for an unproven late redelivery, and gets an admitted one
    /// through its ordinary delivery, like the other defaults. A host that
    /// does runs it inside the redelivery scope; if it reports an admission
    /// without its helper having read the scope, it admitted some other way,
    /// possibly fresh: an incident.
    #[cfg(not(target_arch = "wasm32"))]
    async fn deliver_existing_session_action(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        resolved: ResolvedScheduledSession,
        action: &ScheduledSessionAction,
        existing: ExistingDelivery,
    ) -> Result<ExistingDeliveryAnswer, ScheduleDomainError> {
        if !self.session_host.decides_existing_admission() {
            return match existing {
                ExistingDelivery::Admitted => self
                    .deliver_session_action(occurrence, identity, resolved, action)
                    .await
                    .map(ExistingDeliveryAnswer::Dispatch),
                _ => Ok(ExistingDeliveryAnswer::NotAdmittedPastDeadline),
            };
        }
        let not_admitted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let consumed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let scope = ExistingAdmissionScope {
            existing,
            not_admitted: Arc::clone(&not_admitted),
            consumed: Arc::clone(&consumed),
        };
        let delivered = EXISTING_ADMISSION
            .scope(
                scope,
                self.deliver_session_action(occurrence, identity, resolved, action),
            )
            .await;
        if not_admitted.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(match existing {
                ExistingDelivery::UnprovenBusy => ExistingDeliveryAnswer::NotAdmittedWhileBusy,
                _ => ExistingDeliveryAnswer::NotAdmittedPastDeadline,
            });
        }
        let bypassed = !consumed.load(std::sync::atomic::Ordering::SeqCst)
            && matches!(
                &delivered,
                Ok(dispatch) if dispatch.receipt.stage == DeliveryReceiptStage::DispatchAccepted
            );
        if bypassed {
            tracing::error!(
                occurrence_id = %occurrence.occurrence_id,
                ?existing,
                "a session host that decides existing-only admission admitted a redelivery without consulting the redelivery scope; it may have admitted the delivery fresh"
            );
        }
        debug_assert!(
            !bypassed,
            "redelivery admitted without consulting the redelivery scope ({existing:?})"
        );
        delivered.map(ExistingDeliveryAnswer::Dispatch)
    }
}

pub fn schedule_host_supported(kind: ScheduleStoreKind) -> bool {
    !matches!(kind, ScheduleStoreKind::Disabled | ScheduleStoreKind::Jsonl)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScheduleHostIncidentClass {
    DriverTickFailed,
    DriverRowFaults,
    /// The store holds the firing lease under the driver's own executor
    /// owner id and the driver holds no witness for it.
    ExecutorLeaseSelfLockout,
    NextActionReadFailed,
    DurableWakeFailed,
    WorkerExited,
    WorkerPanicked,
}

impl ScheduleHostIncidentClass {
    fn as_str(self) -> &'static str {
        match self {
            Self::DriverTickFailed => "driver_tick_failed",
            Self::DriverRowFaults => "driver_row_faults",
            Self::ExecutorLeaseSelfLockout => "executor_lease_self_lockout",
            Self::NextActionReadFailed => "next_action_read_failed",
            Self::DurableWakeFailed => "durable_wake_failed",
            Self::WorkerExited => "worker_exited",
            Self::WorkerPanicked => "worker_panicked",
        }
    }
}

#[derive(Debug)]
struct ScheduleHostIncident {
    class: ScheduleHostIncidentClass,
    detail: String,
}

impl ScheduleHostIncident {
    fn new(class: ScheduleHostIncidentClass, detail: impl Into<String>) -> Self {
        Self {
            class,
            detail: detail.into(),
        }
    }
}

/// Host-health bookkeeping keyed by a bounded incident class, never by
/// volatile row ids, page contents, or transport prose. Detail is refreshed
/// for the next heartbeat, but a changing detail inside the same class cannot
/// punch through the rate limiter and create an ERROR/page flood.
struct ScheduleHostIncidentTracker {
    class: Option<ScheduleHostIncidentClass>,
    /// Observations in the CURRENT incident class (heartbeat counter).
    consecutive: u64,
    /// Total unhealthy observations since the loop was last healthy, across
    /// class changes — the outage length reported on recovery.
    outage_observations: u64,
    last_logged: Option<meerkat_core::time_compat::Instant>,
    heartbeat_every: std::time::Duration,
}

#[derive(Debug)]
enum ScheduleHostHealthLog {
    Quiet,
    /// A new incident class: log at ERROR.
    Incident {
        class: ScheduleHostIncidentClass,
        detail: String,
    },
    /// The same class persists: rate-limited WARN heartbeat with the latest
    /// bounded detail.
    Heartbeat {
        class: ScheduleHostIncidentClass,
        detail: String,
        consecutive: u64,
    },
    /// The loop recovered after `after` unhealthy observations.
    Recovered {
        class: ScheduleHostIncidentClass,
        after: u64,
    },
}

impl ScheduleHostIncidentTracker {
    fn new(heartbeat_every: std::time::Duration) -> Self {
        Self {
            class: None,
            consecutive: 0,
            outage_observations: 0,
            last_logged: None,
            heartbeat_every,
        }
    }

    fn observe(
        &mut self,
        incident: Option<ScheduleHostIncident>,
        now: meerkat_core::time_compat::Instant,
    ) -> ScheduleHostHealthLog {
        match incident {
            None => {
                let after = self.outage_observations;
                let class = self.class.take();
                self.consecutive = 0;
                self.outage_observations = 0;
                self.last_logged = None;
                match class {
                    Some(class) => ScheduleHostHealthLog::Recovered { class, after },
                    None => ScheduleHostHealthLog::Quiet,
                }
            }
            Some(incident) => {
                self.outage_observations += 1;
                self.consecutive += 1;
                let class_changed = self.class != Some(incident.class);
                if class_changed {
                    self.class = Some(incident.class);
                    self.consecutive = 1;
                    self.last_logged = Some(now);
                    return ScheduleHostHealthLog::Incident {
                        class: incident.class,
                        detail: incident.detail,
                    };
                }
                if self
                    .last_logged
                    .is_none_or(|last| now.duration_since(last) >= self.heartbeat_every)
                {
                    self.last_logged = Some(now);
                    return ScheduleHostHealthLog::Heartbeat {
                        class: incident.class,
                        detail: incident.detail,
                        consecutive: self.consecutive,
                    };
                }
                ScheduleHostHealthLog::Quiet
            }
        }
    }
}

fn log_schedule_host_health(action: ScheduleHostHealthLog) {
    match action {
        ScheduleHostHealthLog::Quiet => {}
        ScheduleHostHealthLog::Incident { class, detail } => {
            tracing::error!(
                incident_class = class.as_str(),
                %detail,
                "schedule host entered an unhealthy state"
            );
        }
        ScheduleHostHealthLog::Heartbeat {
            class,
            detail,
            consecutive,
        } => {
            tracing::warn!(
                incident_class = class.as_str(),
                %detail,
                consecutive,
                "schedule host incident persists"
            );
        }
        ScheduleHostHealthLog::Recovered { class, after } => {
            tracing::info!(
                incident_class = class.as_str(),
                after,
                "schedule host recovered"
            );
        }
    }
}

/// Consecutive no-progress ticks tolerated at the base interval before the
/// host starts backing off (errors escalate immediately). Sits beside the
/// driver policy literals (`claim_limit`, `lease_duration`) in
/// [`spawn_schedule_host`] as the host's tick-pacing policy.
const IDLE_TICKS_BEFORE_BACKOFF: u32 = 8;

const MAX_FAULT_LOG_SAMPLES: usize = 3;
const MAX_FAULT_LOG_SAMPLE_CHARS: usize = 512;

/// Exponential tick pacing for the schedule host loop (2026-07-29 incident:
/// a failing or no-progress tick retried at a fixed 4Hz forever — on a
/// remote store that is query spam priced in currency; a BigQuery-store
/// consumer flagged it as a parity blocker).
///
/// Policy: a failing tick escalates immediately; a run of
/// `idle_grace_ticks` no-progress ticks starts escalating too (doubling,
/// capped); any healthy tick that moves work snaps back to the base interval.
struct TickBackoff {
    base: Duration,
    cap: Duration,
    idle_grace_ticks: u32,
    current: Duration,
    consecutive_unproductive: u32,
}

impl TickBackoff {
    fn new(base: Duration, cap: Duration, idle_grace_ticks: u32) -> Self {
        Self {
            base,
            cap,
            idle_grace_ticks,
            current: base,
            consecutive_unproductive: 0,
        }
    }

    /// Observe one tick outcome and return the delay to sleep before the
    /// next tick.
    #[cfg(test)]
    fn observe(
        &mut self,
        outcome: &Result<
            meerkat_schedule::ScheduleTickReport,
            meerkat_schedule::ScheduleDomainError,
        >,
    ) -> Duration {
        match outcome {
            Err(_) => self.observe_failure(),
            Ok(report) => self.observe_report(report),
        }
        self.current
    }

    fn observe_failure(&mut self) {
        // A failing tick is retried with immediate escalation: at the fixed
        // interval every retry hammered the failing store.
        self.consecutive_unproductive = self.consecutive_unproductive.saturating_add(1);
        self.escalate();
    }

    fn observe_report(&mut self, report: &meerkat_schedule::ScheduleTickReport) {
        if report.made_progress() {
            self.consecutive_unproductive = 0;
            self.current = self.base;
        } else {
            // Successful but unproductive: keep the fast cadence through the
            // grace run for exact due work, then back off. Idle durable stores
            // use their declared wake mode rather than this cadence.
            self.consecutive_unproductive = self.consecutive_unproductive.saturating_add(1);
            if self.consecutive_unproductive > self.idle_grace_ticks {
                self.escalate();
            }
        }
    }

    fn escalate(&mut self) {
        self.current = self.current.saturating_mul(2).min(self.cap);
    }
}

struct RestartBackoff {
    base: Duration,
    cap: Duration,
    next: Duration,
}

impl RestartBackoff {
    fn new(base: Duration, cap: Duration) -> Self {
        Self {
            base,
            cap,
            next: base,
        }
    }

    fn after_failure(&mut self) -> Duration {
        let delay = self.next;
        self.next = self.next.saturating_mul(2).min(self.cap);
        delay
    }

    fn reset(&mut self) {
        self.next = self.base;
    }
}

fn duration_until_store_action(
    action: meerkat_schedule::ScheduleStoreActionTime,
) -> Option<Duration> {
    action.next_action_at_utc.map(|next_action_at_utc| {
        next_action_at_utc
            .signed_duration_since(action.store_now_utc)
            .to_std()
            .unwrap_or(Duration::ZERO)
    })
}

fn idle_delay_for_store_action(
    action: meerkat_schedule::ScheduleStoreActionTime,
    wake_mode: ScheduleStoreWakeMode,
    backoff_delay: Duration,
    base_interval: Duration,
) -> Option<Duration> {
    let until_action = duration_until_store_action(action);
    match wake_mode {
        ScheduleStoreWakeMode::ProcessLocal | ScheduleStoreWakeMode::Push => match until_action {
            Some(delay) if delay.is_zero() => Some(backoff_delay),
            Some(delay) => Some(delay),
            None => None,
        },
        ScheduleStoreWakeMode::BoundedPoll { max_interval } => {
            // A zero custom interval cannot create a hot loop. A non-zero
            // declaration is the store's exact maximum convergence interval,
            // including intervals tighter than the host's ordinary base
            // cadence, and must never be silently widened.
            let poll_interval = if max_interval.is_zero() {
                base_interval
            } else {
                max_interval
            };
            match until_action {
                Some(delay) if delay.is_zero() => Some(backoff_delay),
                Some(delay) => Some(delay.min(poll_interval)),
                None => Some(poll_interval),
            }
        }
    }
}

fn incident_from_tick_report(
    report: &meerkat_schedule::ScheduleTickReport,
) -> Option<ScheduleHostIncident> {
    (report.fault_count() > 0).then(|| {
        ScheduleHostIncident::new(
            ScheduleHostIncidentClass::DriverRowFaults,
            format!(
                "tick degraded with {} fault(s):\n{}",
                report.fault_count(),
                report.bounded_fault_summary(MAX_FAULT_LOG_SAMPLES, MAX_FAULT_LOG_SAMPLE_CHARS)
            ),
        )
    })
}

/// A tick that found the driver locked out behind its own executor lease is
/// an incident for the health log, never a healthy standby. It is kept apart
/// from [`incident_from_tick_report`] because the tick itself succeeded: the
/// host paces a locked-out driver exactly as it paces any standby.
fn executor_lockout_incident(
    report: &meerkat_schedule::ScheduleTickReport,
) -> Option<ScheduleHostIncident> {
    report.executor_lockout.as_ref().map(|lockout| {
        let held_since = lockout.held_since_utc.map_or_else(
            || "at an unknown time".to_string(),
            |held_since| held_since.to_rfc3339(),
        );
        ScheduleHostIncident::new(
            ScheduleHostIncidentClass::ExecutorLeaseSelfLockout,
            format!(
                "schedule driver is locked out behind its own executor lease: the store holds it \
                 under this driver's executor owner id {} (acquired {held_since}, expires {}) and \
                 the driver holds no witness for it; nothing is claimed until that lease expires",
                lockout.holder_owner_id,
                lockout.expires_at_utc.to_rfc3339(),
            ),
        )
    })
}

async fn optional_schedule_host_sleep(delay: Option<Duration>) {
    match delay {
        Some(delay) => schedule_host_tokio::time::sleep(delay).await,
        None => std::future::pending::<()>().await,
    }
}

async fn wait_for_worker_shutdown_or<F>(
    shutdown_rx: &mut watch::Receiver<bool>,
    operation: F,
) -> Option<F::Output>
where
    F: std::future::Future,
{
    schedule_host_tokio::pin!(operation);
    schedule_host_tokio::select! {
        biased;
        () = wait_for_worker_shutdown(shutdown_rx) => None,
        output = &mut operation => Some(output),
    }
}

async fn wait_for_worker_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    loop {
        if *shutdown_rx.borrow_and_update() {
            return;
        }
        if shutdown_rx.changed().await.is_err() {
            return;
        }
    }
}

async fn wait_for_durable_store_wake(
    store: Arc<dyn meerkat_schedule::ScheduleStore>,
    wake_mode: ScheduleStoreWakeMode,
) -> Result<(), meerkat_schedule::ScheduleStoreError> {
    match wake_mode {
        ScheduleStoreWakeMode::Push => store.wait_for_durable_wake().await,
        ScheduleStoreWakeMode::ProcessLocal | ScheduleStoreWakeMode::BoundedPoll { .. } => {
            std::future::pending::<Result<(), meerkat_schedule::ScheduleStoreError>>().await
        }
    }
}

#[derive(Debug)]
enum ScheduleHostWorkerExit {
    DurableWakeFailed(meerkat_schedule::ScheduleStoreError),
    MutationSignalClosed,
}

#[derive(Clone)]
struct ScheduleHostWorkerShutdown {
    sender: watch::Sender<bool>,
}

impl Default for ScheduleHostWorkerShutdown {
    fn default() -> Self {
        let (sender, _) = watch::channel(false);
        Self { sender }
    }
}

impl ScheduleHostWorkerShutdown {
    fn subscribe(&self) -> watch::Receiver<bool> {
        self.sender.subscribe()
    }

    fn signal(&self) {
        self.sender.send_replace(true);
    }
}

struct ScheduleHostWorkerTask {
    join: JoinHandle<Result<(), ScheduleHostWorkerExit>>,
}

#[derive(Clone, Copy)]
struct ScheduleHostTiming {
    wake_mode: ScheduleStoreWakeMode,
    base_interval: Duration,
    backoff_cap: Duration,
    stable_window: Duration,
}

impl ScheduleHostWorkerTask {
    fn spawn(
        schedule_service: ScheduleService,
        driver: Arc<ScheduleDriver>,
        timing: ScheduleHostTiming,
        shutdown_rx: watch::Receiver<bool>,
    ) -> Self {
        Self {
            join: schedule_host_tokio::task::spawn(run_schedule_host_worker(
                schedule_service,
                driver,
                timing,
                shutdown_rx,
            )),
        }
    }

    fn join_mut(&mut self) -> &mut JoinHandle<Result<(), ScheduleHostWorkerExit>> {
        &mut self.join
    }
}

impl Drop for ScheduleHostWorkerTask {
    fn drop(&mut self) {
        self.join.abort();
    }
}

impl ScheduleHostWorkerExit {
    fn into_incident(self) -> ScheduleHostIncident {
        match self {
            Self::DurableWakeFailed(error) => ScheduleHostIncident::new(
                ScheduleHostIncidentClass::DurableWakeFailed,
                format!("durable schedule wake failed: {error}"),
            ),
            Self::MutationSignalClosed => ScheduleHostIncident::new(
                ScheduleHostIncidentClass::WorkerExited,
                "process-local schedule mutation signal closed",
            ),
        }
    }
}

async fn run_schedule_host_worker(
    schedule_service: ScheduleService,
    driver: Arc<ScheduleDriver>,
    timing: ScheduleHostTiming,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), ScheduleHostWorkerExit> {
    let mut health = ScheduleHostIncidentTracker::new(std::time::Duration::from_mins(1));

    let mut backoff = TickBackoff::new(
        timing.base_interval,
        timing.backoff_cap,
        IDLE_TICKS_BEFORE_BACKOFF,
    );
    let mut delay = Some(timing.base_interval);
    let mut mutation_rx = schedule_service.subscribe_mutations();
    let store = schedule_service.store();

    loop {
        schedule_host_tokio::select! {
            biased;
            () = wait_for_worker_shutdown(&mut shutdown_rx) => return Ok(()),
            mutation = mutation_rx.changed() => {
                if mutation.is_err() {
                    return Err(ScheduleHostWorkerExit::MutationSignalClosed);
                }
            }
            durable_wake = wait_for_durable_store_wake(Arc::clone(&store), timing.wake_mode) => {
                if let Err(error) = durable_wake {
                    return Err(ScheduleHostWorkerExit::DurableWakeFailed(error));
                }
            }
            () = optional_schedule_host_sleep(delay) => {}
        }

        let outcome = match driver
            .tick_once_until_cancelled(wait_for_worker_shutdown(&mut shutdown_rx))
            .await
        {
            Ok(Some(report)) => Ok(report),
            Ok(None) => return Ok(()),
            Err(error) => Err(error),
        };
        let (next_delay, incident) = match outcome {
            Err(error) => {
                backoff.observe_failure();
                (
                    Some(backoff.current),
                    Some(ScheduleHostIncident::new(
                        ScheduleHostIncidentClass::DriverTickFailed,
                        format!("schedule driver tick failed: {error}"),
                    )),
                )
            }
            Ok(report) if report.made_progress() => {
                let incident = incident_from_tick_report(&report);
                if incident.is_some() {
                    backoff.observe_failure();
                } else {
                    backoff.observe_report(&report);
                }
                (Some(backoff.current), incident)
            }
            Ok(report) => {
                match wait_for_worker_shutdown_or(&mut shutdown_rx, store.next_action_time_utc())
                    .await
                {
                    None => return Ok(()),
                    Some(action) => match action {
                        Err(error) => {
                            backoff.observe_failure();
                            (
                                Some(backoff.current),
                                Some(ScheduleHostIncident::new(
                                    ScheduleHostIncidentClass::NextActionReadFailed,
                                    format!("could not read next durable action time: {error}"),
                                )),
                            )
                        }
                        Ok(action) => {
                            let incident = incident_from_tick_report(&report);
                            if incident.is_some() {
                                backoff.observe_failure();
                            } else {
                                backoff.observe_report(&report);
                            }
                            (
                                idle_delay_for_store_action(
                                    action,
                                    timing.wake_mode,
                                    backoff.current,
                                    timing.base_interval,
                                ),
                                incident.or_else(|| executor_lockout_incident(&report)),
                            )
                        }
                    },
                }
            }
        };
        log_schedule_host_health(
            health.observe(incident, meerkat_core::time_compat::Instant::now()),
        );
        let heartbeat = driver.executor_heartbeat_interval();
        delay = Some(next_delay.map_or(heartbeat, |delay| delay.min(heartbeat)));
    }
}

async fn supervise_schedule_host(
    schedule_service: ScheduleService,
    driver: Arc<ScheduleDriver>,
    timing: ScheduleHostTiming,
    mut shutdown_rx: oneshot::Receiver<()>,
    worker_shutdown: ScheduleHostWorkerShutdown,
) {
    let mut health = ScheduleHostIncidentTracker::new(std::time::Duration::from_mins(1));
    let mut restart_backoff = RestartBackoff::new(timing.base_interval, timing.backoff_cap);

    loop {
        let worker_shutdown_rx = worker_shutdown.subscribe();
        let mut worker = ScheduleHostWorkerTask::spawn(
            schedule_service.clone(),
            Arc::clone(&driver),
            timing,
            worker_shutdown_rx,
        );
        let mut stable_timer = Box::pin(schedule_host_tokio::time::sleep(timing.stable_window));
        let mut stable = false;

        let worker_result = loop {
            schedule_host_tokio::select! {
                biased;
                _ = &mut shutdown_rx => {
                    worker_shutdown.signal();
                    match worker.join_mut().await {
                        Ok(Ok(())) => {}
                        Ok(Err(exit)) => log_schedule_host_health(health.observe(
                            Some(exit.into_incident()),
                            meerkat_core::time_compat::Instant::now(),
                        )),
                        Err(error) => log_schedule_host_health(health.observe(
                            Some(ScheduleHostIncident::new(
                                ScheduleHostIncidentClass::WorkerPanicked,
                                format!("schedule host worker task terminated during shutdown: {error}"),
                            )),
                            meerkat_core::time_compat::Instant::now(),
                        )),
                    }
                    if let Err(error) = driver.release_executor_lease().await {
                        tracing::warn!(%error, "failed to release schedule executor lease during shutdown");
                    }
                    return;
                }
                result = worker.join_mut() => break result,
                () = &mut stable_timer, if !stable => {
                    stable = true;
                    restart_backoff.reset();
                    log_schedule_host_health(health.observe(
                        None,
                        meerkat_core::time_compat::Instant::now(),
                    ));
                }
            }
        };
        let incident = match worker_result {
            Ok(Ok(())) => ScheduleHostIncident::new(
                ScheduleHostIncidentClass::WorkerExited,
                "schedule host worker exited without supervisor shutdown",
            ),
            Ok(Err(exit)) => exit.into_incident(),
            Err(error) => ScheduleHostIncident::new(
                ScheduleHostIncidentClass::WorkerPanicked,
                format!("schedule host worker task terminated: {error}"),
            ),
        };
        log_schedule_host_health(
            health.observe(Some(incident), meerkat_core::time_compat::Instant::now()),
        );

        let restart_delay = restart_backoff.after_failure();
        schedule_host_tokio::select! {
            biased;
            _ = &mut shutdown_rx => {
                if let Err(error) = driver.release_executor_lease().await {
                    tracing::warn!(%error, "failed to release schedule executor lease during shutdown");
                }
                return;
            },
            () = schedule_host_tokio::time::sleep(restart_delay) => {}
        }
    }
}

/// The claim lease every schedule host fires occurrences under. The
/// completion waiter renews it at half this period while a delivery runs.
const SCHEDULE_HOST_LEASE_SECONDS: i64 = 60;

/// How long a delivery whose admission is proven re-reads its input's
/// terminal outcome while that outcome cannot be read yet: five periods of
/// [`SCHEDULE_HOST_LEASE_SECONDS`]. The waiter keeps the claim's lease through
/// the wait, so nothing reclaims the occurrence and its misfire policy plays
/// no part. At the bound the occurrence ends delivery_failed with
/// runtime_completion_authority_unavailable.
const ADMITTED_OUTCOME_REREAD_BOUND: Duration = Duration::from_mins(5);

/// Bound on one read of that outcome: a quarter of
/// [`SCHEDULE_HOST_LEASE_SECONDS`]. The first read runs inside the delivery,
/// before the waiter starts renewing, so it must end well inside the claim's
/// lease. A read that hits this bound counts as not readable yet.
const ADMITTED_OUTCOME_READ_BOUND: Duration = Duration::from_secs(15);

/// First pause between two reads. It doubles up to
/// [`ADMITTED_OUTCOME_READ_BOUND`].
const ADMITTED_OUTCOME_REREAD_FIRST_BACKOFF: Duration = Duration::from_secs(1);

/// The claim lease of the [`ScheduleDriver`] the in-crate host tests run
/// with the test profile of the bounds below.
#[cfg(test)]
const TEST_SCHEDULE_DRIVER_LEASE: Duration = Duration::from_secs(1);

/// Test profile of [`ADMITTED_OUTCOME_REREAD_BOUND`]. It exceeds a 2 s
/// misfire window plus one [`TEST_SCHEDULE_DRIVER_LEASE`], so a wait that
/// gave its lease up at the bound would see its reclaim land past the misfire
/// deadline.
#[cfg(test)]
const TEST_ADMITTED_OUTCOME_REREAD_BOUND: Duration = Duration::from_secs(4);

/// Test profile of [`ADMITTED_OUTCOME_READ_BOUND`]. It stays below
/// [`TEST_SCHEDULE_DRIVER_LEASE`]: the first read runs before the waiter
/// renews the claim, and a slower read would let the lease lapse before the
/// wait starts.
#[cfg(test)]
const TEST_ADMITTED_OUTCOME_READ_BOUND: Duration = Duration::from_millis(500);

/// Test profile of [`ADMITTED_OUTCOME_REREAD_FIRST_BACKOFF`].
#[cfg(test)]
const TEST_ADMITTED_OUTCOME_REREAD_FIRST_BACKOFF: Duration = Duration::from_millis(100);

/// Spawn the schedule host: the driver that plans and fires
/// `schedule_service`'s occurrences and delivers them through `adapter`.
/// Dropping the returned handle stops the host without waiting for it;
/// [`ScheduleHostHandle::shutdown`] stops it and waits until it has finished.
///
/// # Teardown
///
/// The host keeps `adapter` until it stops, and with it the identity-target
/// probe that [`SharedScheduleTargetAdapter::new`] attached to
/// `schedule_service`; the service and its clones hold that probe only
/// weakly. Agent-facing schedule tools in a factory builder's
/// `default_schedule_tools` slot hold a clone of the service, and the
/// session service owns that builder, but once this host has stopped (and
/// any delivery still in flight has settled), nothing reached through the
/// service keeps the runtime-backed session host (from
/// `spawn_runtime_backed_schedule_host` and its `_with_mobs` variants) and
/// the session service it holds, or a mob host such as the
/// `meerkat-mob-mcp` schedule host and the mob state it holds. An embedder
/// that tears these down while its process keeps running clears nothing in
/// the builder; anything it holds itself, such as a registry that resolves
/// schedule targets to mob state, stays its own to release.
///
/// Once no attached probe is alive, the service has no surface left to judge
/// identity targets: an identity-target create, or an update that sets an
/// identity target, fails with [`ScheduleDomainError::DriverStopped`], which
/// the agent-facing schedule tools report as temporarily unavailable. Every
/// other schedule operation keeps working against the store, and a host
/// spawned later for the same service attaches its own probe and judges
/// again.
pub fn spawn_schedule_host(
    schedule_service: ScheduleService,
    adapter: Arc<SharedScheduleTargetAdapter>,
    owner_id: impl Into<String>,
) -> ScheduleHostHandle {
    let worker_shutdown = ScheduleHostWorkerShutdown::default();
    // A host that serves WorkGraph waits lends its timer from now until it
    // stops, and runs its start-up pass over what the store already owes.
    #[cfg(not(target_arch = "wasm32"))]
    let workgraph_waits = adapter
        .workgraph_waits
        .as_ref()
        .map(|waits| waits.start(worker_shutdown.subscribe()));
    let driver = Arc::new(ScheduleDriver::new(
        schedule_service.clone(),
        schedule_service.store(),
        adapter.clone(),
        adapter,
        owner_id,
        ScheduleDriverConfig {
            claim_limit: 32,
            lease_duration: ChronoDuration::seconds(SCHEDULE_HOST_LEASE_SECONDS),
        },
    ));
    let wake_mode = schedule_service.store().wake_mode();
    // Tick pacing: base interval while work flows, exponential backoff to
    // the cap while ticks fail or make no progress (see `TickBackoff`). The
    // in-crate test profile keeps both bounds small so host tests never wait
    // on an escalated interval.
    let (base_interval, backoff_cap, stable_window) = if cfg!(test) {
        (
            Duration::from_millis(50),
            Duration::from_millis(400),
            Duration::from_millis(200),
        )
    } else {
        (
            Duration::from_millis(250),
            Duration::from_secs(30),
            Duration::from_mins(1),
        )
    };
    let timing = ScheduleHostTiming {
        wake_mode,
        base_interval,
        backoff_cap,
        stable_window,
    };
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let join = schedule_host_tokio::task::spawn(supervise_schedule_host(
        schedule_service,
        driver,
        timing,
        shutdown_rx,
        worker_shutdown.clone(),
    ));

    ScheduleHostHandle {
        shutdown_tx: Some(shutdown_tx),
        worker_shutdown,
        join: Some(join),
        #[cfg(not(target_arch = "wasm32"))]
        workgraph_waits,
    }
}

pub fn build_dispatch_from_accepted(
    occurrence: &Occurrence,
    accepted: AcceptedScheduledInput,
    materialized_session_id: Option<SessionId>,
) -> DeliveryDispatch {
    let mut receipt = DeliveryReceipt::new(
        occurrence.occurrence_id.clone(),
        occurrence.attempt_count,
        DeliveryReceiptStage::DispatchAccepted,
    );
    receipt.correlation_id = accepted.correlation_id.clone();
    receipt.runtime_outcome = Some(accepted.admission_outcome.runtime_outcome());
    receipt.materialized_session_id = materialized_session_id.clone();

    let completion = schedule_completion_from_runtime_completion(
        accepted.completion,
        materialized_session_id.clone(),
    );

    DeliveryDispatch {
        receipt,
        correlation_id: accepted.correlation_id,
        materialized_session_id,
        completion,
    }
}

fn schedule_completion_from_runtime_completion(
    completion: AcceptedScheduledInputCompletion,
    materialized_session_id: Option<SessionId>,
) -> DeliveryCompletion {
    Box::pin(async move {
        let outcome = match completion {
            AcceptedScheduledInputCompletion::Handle { wait, outcome_read } => match wait.await {
                Ok(outcome) => outcome,
                // The input's known status, from the body-free generated
                // observation; its result or callback arguments are withheld
                // from this reader.
                Err(CompletionWaitError::DisclosureRefused { observed }) => {
                    let outcome = match observed {
                        RuntimeCompletionObservedOutcome::Completed => {
                            meerkat_schedule::RuntimeCompletionOutcome::Completed
                        }
                        RuntimeCompletionObservedOutcome::CallbackPending => {
                            meerkat_schedule::RuntimeCompletionOutcome::CallbackPending
                        }
                        _ => {
                            let error = CompletionWaitError::DisclosureRefused { observed };
                            return Err(ScheduleDomainError::DeliveryCompletionFailed {
                                reason: completion_wait_failure_reason(&error),
                                detail: error.to_string(),
                            });
                        }
                    };
                    return Ok(DeliveryTerminal::runtime_completion(outcome, None, None));
                }
                Err(error) => completion_after_wait_failure(error, outcome_read).await?,
            },
            AcceptedScheduledInputCompletion::Terminal(terminal) => {
                return delivery_terminal_from_completion_outcome(
                    terminal,
                    materialized_session_id,
                );
            }
            AcceptedScheduledInputCompletion::AuthorityUnavailable { detail } => {
                return Err(authority_unavailable_completion(detail));
            }
            #[cfg(not(target_arch = "wasm32"))]
            AcceptedScheduledInputCompletion::Reread(reread) => {
                reread_admitted_input_outcome(reread).await?
            }
        };
        delivery_terminal_from_completion_outcome(outcome, materialized_session_id)
    })
}

fn authority_unavailable_completion(detail: String) -> ScheduleDomainError {
    ScheduleDomainError::DeliveryCompletionFailed {
        reason: DeliveryCompletionFailureReason::RuntimeCompletionAuthorityUnavailable,
        detail,
    }
}

/// The delivery failure a failed live wait records when nothing reads past
/// it.
fn wait_failure_completion(error: &CompletionWaitError) -> ScheduleDomainError {
    ScheduleDomainError::DeliveryCompletionFailed {
        reason: completion_wait_failure_reason(error),
        detail: format!("runtime completion authority unavailable: {error}"),
    }
}

/// The completion of a live wait that failed.
///
/// A rolled-back boundary ([`CompletionWaitError::BoundaryRolledBack`]), an
/// unknown durable outcome ([`CompletionWaitError::DurableOutcomeUnknown`])
/// or a failure the generated wait-failure authority resolves as resumable (a
/// graceful stop that kept the input queued,
/// [`CompletionWaitError::RequeuedAcrossStop`]) leaves the input durably
/// admitted with its terminal still to come: it runs again after its session
/// reloads, its stalled commit lands, or the next start runs it. None of these
/// failures is the input's outcome, so when the host knows the input
/// (`outcome_read`), the completion reads the input's own terminal through
/// the bounded re-read loop ([`reread_admitted_input_outcome`]), under the
/// driver's lease renewal, and resolves the occurrence from it; at the bound
/// it ends delivery_failed with runtime_completion_authority_unavailable.
/// Every other wait failure ends the delivery with that failure at once.
#[cfg(not(target_arch = "wasm32"))]
async fn completion_after_wait_failure(
    error: CompletionWaitError,
    outcome_read: Option<AdmittedInputOutcomeRead>,
) -> Result<CompletionOutcome, ScheduleDomainError> {
    let Some(outcome_read) = outcome_read else {
        return Err(wait_failure_completion(&error));
    };
    let input_continues =
        error.is_boundary_rolled_back() || error.is_durable_outcome_unknown() || {
            let resumable = (outcome_read.resumable)(error.clone());
            resumable.await
        };
    if input_continues {
        reread_admitted_input_outcome(outcome_read.into_reread(error.to_string())).await
    } else {
        Err(wait_failure_completion(&error))
    }
}

/// Browser builds run no schedule driver, so no lease is renewed across a
/// re-read there: a failed wait ends the delivery with its failure.
#[cfg(target_arch = "wasm32")]
async fn completion_after_wait_failure(
    error: CompletionWaitError,
    _outcome_read: Option<AdmittedInputOutcomeRead>,
) -> Result<CompletionOutcome, ScheduleDomainError> {
    Err(wait_failure_completion(&error))
}

fn completion_wait_failure_reason(error: &CompletionWaitError) -> DeliveryCompletionFailureReason {
    use meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailureObservation;
    match error.wait_failure_observation() {
        Some(RuntimeCompletionWaitFailureObservation::ChannelClosed) => {
            DeliveryCompletionFailureReason::RuntimeCompletionChannelClosed
        }
        Some(RuntimeCompletionWaitFailureObservation::AuthorityUnavailable) => {
            DeliveryCompletionFailureReason::RuntimeCompletionAuthorityUnavailable
        }
        // A kept input the host cannot read past: this delivery holds no
        // authority over the outcome the next start gives it.
        Some(RuntimeCompletionWaitFailureObservation::RequeuedAcrossStop) => {
            DeliveryCompletionFailureReason::RuntimeCompletionAuthorityUnavailable
        }
        // A disclosure refusal is no wait failure. It is only reached for an
        // observation that carries no payload, which a refusal never has.
        None => DeliveryCompletionFailureReason::CompletionFutureFailed,
    }
}

fn delivery_terminal_from_completion_outcome(
    outcome: CompletionOutcome,
    _materialized_session_id: Option<SessionId>,
) -> Result<DeliveryTerminal, ScheduleDomainError> {
    Ok(match outcome {
        CompletionOutcome::Completed(_) | CompletionOutcome::CompletedWithoutResult => {
            DeliveryTerminal::runtime_completion(
                meerkat_schedule::RuntimeCompletionOutcome::Completed,
                None,
                None,
            )
        }
        CompletionOutcome::CallbackPending {
            tool_name, args, ..
        } => {
            let runtime_outcome =
                meerkat_schedule::RuntimeDeliveryOutcome::CompletionCallbackPending {
                    tool_name,
                    payload: args,
                };
            terminal_from_runtime_completion_outcome(
                meerkat_schedule::RuntimeCompletionOutcome::CallbackPending,
                runtime_outcome,
            )
        }
        CompletionOutcome::CallbackBatchPending { pending_tool_calls } => {
            let first = pending_tool_calls.first();
            let tool_name = first
                .map(|call| call.tool_name.clone())
                .unwrap_or_else(|| "callback_batch".to_string());
            let runtime_outcome =
                meerkat_schedule::RuntimeDeliveryOutcome::CompletionCallbackPending {
                    tool_name,
                    payload: serde_json::json!({
                        "pending_tool_calls": pending_tool_calls,
                    }),
                };
            terminal_from_runtime_completion_outcome(
                meerkat_schedule::RuntimeCompletionOutcome::CallbackPending,
                runtime_outcome,
            )
        }
        CompletionOutcome::Cancelled => {
            let runtime_outcome = meerkat_schedule::RuntimeDeliveryOutcome::CompletionAbandoned {
                detail: "request cancelled".to_string(),
            };
            terminal_from_runtime_completion_outcome(
                meerkat_schedule::RuntimeCompletionOutcome::Cancelled,
                runtime_outcome,
            )
        }
        CompletionOutcome::Abandoned { reason, error }
        | CompletionOutcome::AbandonedWithError { reason, error } => {
            let error_detail =
                serde_json::to_string(&error).unwrap_or_else(|_| "<unserializable>".to_string());
            let runtime_outcome = meerkat_schedule::RuntimeDeliveryOutcome::CompletionAbandoned {
                detail: format!("{reason}; error={error_detail}"),
            };
            terminal_from_runtime_completion_outcome(
                meerkat_schedule::RuntimeCompletionOutcome::Abandoned,
                runtime_outcome,
            )
        }
        CompletionOutcome::CompletedWithFinalizationFailure { error, .. } => {
            let detail = serde_json::to_string(&error)
                .unwrap_or_else(|_| "turn finalization failed".to_string());
            DeliveryTerminal::runtime_completion(
                meerkat_schedule::RuntimeCompletionOutcome::FinalizationFailed,
                Some(detail),
                None,
            )
        }
        CompletionOutcome::RuntimeTerminated { reason, error } => {
            let error_detail =
                serde_json::to_string(&error).unwrap_or_else(|_| "<unserializable>".to_string());
            let runtime_outcome =
                meerkat_schedule::RuntimeDeliveryOutcome::CompletionRuntimeTerminated {
                    detail: format!("{reason}; error={error_detail}"),
                };
            terminal_from_runtime_completion_outcome(
                meerkat_schedule::RuntimeCompletionOutcome::RuntimeTerminated,
                runtime_outcome,
            )
        }
        // No runtime completion class is honest here: the run that consumed
        // the input may have acted on it. The delivery records that it holds
        // no authority over the outcome, which is neither a completion nor a
        // runtime rejection, and nothing is redelivered.
        CompletionOutcome::OutcomeUnknown { run_id } => {
            return Err(authority_unavailable_completion(format!(
                "outcome unknown: run {run_id} consumed the scheduled input without a receipt"
            )));
        }
    })
}

fn terminal_from_runtime_completion_outcome(
    outcome: meerkat_schedule::RuntimeCompletionOutcome,
    runtime_outcome: meerkat_schedule::RuntimeDeliveryOutcome,
) -> DeliveryTerminal {
    let detail = runtime_outcome.detail();
    DeliveryTerminal::runtime_completion(outcome, Some(detail), Some(runtime_outcome))
}

pub fn immediate_completed_dispatch(
    occurrence: &Occurrence,
    correlation_id: Option<String>,
) -> DeliveryDispatch {
    immediate_completed_dispatch_with_admission_outcome(
        occurrence,
        correlation_id,
        ScheduleAdmissionOutcome::Accepted,
    )
}

pub fn immediate_completed_dispatch_with_admission_outcome(
    occurrence: &Occurrence,
    correlation_id: Option<String>,
    admission_outcome: ScheduleAdmissionOutcome,
) -> DeliveryDispatch {
    let mut receipt = DeliveryReceipt::new(
        occurrence.occurrence_id.clone(),
        occurrence.attempt_count,
        DeliveryReceiptStage::DispatchAccepted,
    );
    receipt.correlation_id = correlation_id.clone();
    receipt.runtime_outcome = Some(admission_outcome.runtime_outcome());
    DeliveryDispatch {
        receipt,
        correlation_id,
        materialized_session_id: None,
        completion: Box::pin(async { Ok(DeliveryTerminal::completed(None)) }),
    }
}

pub fn async_completion_dispatch(
    occurrence: &Occurrence,
    correlation_id: Option<String>,
    completion: DeliveryCompletion,
) -> DeliveryDispatch {
    async_completion_dispatch_with_admission_outcome(
        occurrence,
        correlation_id,
        ScheduleAdmissionOutcome::Accepted,
        completion,
    )
}

pub fn async_completion_dispatch_with_admission_outcome(
    occurrence: &Occurrence,
    correlation_id: Option<String>,
    admission_outcome: ScheduleAdmissionOutcome,
    completion: DeliveryCompletion,
) -> DeliveryDispatch {
    let mut receipt = DeliveryReceipt::new(
        occurrence.occurrence_id.clone(),
        occurrence.attempt_count,
        DeliveryReceiptStage::DispatchAccepted,
    );
    receipt.correlation_id = correlation_id.clone();
    receipt.runtime_outcome = Some(admission_outcome.runtime_outcome());
    DeliveryDispatch {
        receipt,
        correlation_id,
        materialized_session_id: None,
        completion,
    }
}

/// The session an earlier fire bound to a materialize-on-demand target.
fn bound_target_session_id(target: &TargetBinding) -> Option<SessionId> {
    let TargetBinding::Session(binding) = target else {
        return None;
    };
    match binding.as_ref() {
        SessionTargetBinding::MaterializeOnDemandSession {
            bound_session_id, ..
        } => bound_session_id.clone(),
        SessionTargetBinding::ExactSession { .. }
        | SessionTargetBinding::ResumableSession { .. } => None,
    }
}

pub fn immediate_delivery_failure(
    occurrence: &Occurrence,
    detail: String,
    failure_reason: DeliveryFailureReason,
    correlation_id: Option<String>,
    materialized_session_id: Option<SessionId>,
) -> DeliveryDispatch {
    let mut receipt = DeliveryReceipt::new(
        occurrence.occurrence_id.clone(),
        occurrence.attempt_count,
        DeliveryReceiptStage::DispatchStarted,
    );
    receipt.correlation_id = correlation_id.clone();
    receipt.materialized_session_id = materialized_session_id.clone();
    DeliveryDispatch {
        receipt,
        correlation_id,
        materialized_session_id,
        completion: Box::pin(async move {
            Ok(DeliveryTerminal {
                phase: OccurrencePhase::DeliveryFailed,
                receipt: None,
                detail: Some(detail),
                delivery_failure_reason: Some(failure_reason),
                runtime_completion_outcome: None,
                runtime_outcome: None,
            })
        }),
    }
}

/// One answer of the runtime's exact terminal-completion read for an admitted
/// input ([`SessionServiceRuntimeExt::input_terminal_completion`]).
type AdmittedOutcomeAnswer = Result<Option<CompletionOutcome>, RuntimeDriverError>;

/// One read of an admitted input's terminal outcome. Browser builds run no
/// schedule driver, and their runtime reads are not `Send`.
#[cfg(not(target_arch = "wasm32"))]
type AdmittedOutcomeReadFuture = Pin<Box<dyn Future<Output = AdmittedOutcomeAnswer> + Send>>;
#[cfg(target_arch = "wasm32")]
type AdmittedOutcomeReadFuture = Pin<Box<dyn Future<Output = AdmittedOutcomeAnswer>>>;

/// The read the bounded re-read loop calls for each round: the runtime's
/// read in production, a scripted one in tests.
type AdmittedOutcomeReadFn = Box<dyn FnMut() -> AdmittedOutcomeReadFuture + Send>;

/// One wait on an admitted input's live completion: the runtime handle's
/// [`CompletionHandle::try_wait`] in production, a scripted wait in tests.
type AdmittedCompletionWait =
    Pin<Box<dyn Future<Output = Result<CompletionOutcome, CompletionWaitError>> + Send>>;

/// Whether the generated wait-failure authority resolves a failed live wait
/// as resumable: the input stays admitted and its terminal is still to come.
#[cfg(not(target_arch = "wasm32"))]
type AdmittedWaitResumableFuture = Pin<Box<dyn Future<Output = bool> + Send>>;
#[cfg(target_arch = "wasm32")]
type AdmittedWaitResumableFuture = Pin<Box<dyn Future<Output = bool>>>;

/// The resolution [`completion_after_wait_failure`] asks: the runtime's
/// generated wait-failure authority for the input's session
/// ([`runtime_wait_failure_resumable`]).
type AdmittedWaitResumableFn =
    Box<dyn Fn(CompletionWaitError) -> AdmittedWaitResumableFuture + Send>;

/// How to read one admitted input's own terminal past a live wait that
/// failed without saying it: the input, the bounds of the wait and the read.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct AdmittedInputOutcomeRead {
    input_id: InputId,
    bounds: AdmittedOutcomeRereadBounds,
    read: AdmittedOutcomeReadFn,
    resumable: AdmittedWaitResumableFn,
}

#[cfg(not(target_arch = "wasm32"))]
impl AdmittedInputOutcomeRead {
    /// The bounded re-read loop's input for a wait that failed with
    /// `first_cause`. The overall bound counts from now.
    fn into_reread(self, first_cause: String) -> AdmittedOutcomeReread {
        AdmittedOutcomeReread {
            input_id: self.input_id,
            started: meerkat_core::time_compat::Instant::now(),
            first_cause,
            bounds: self.bounds,
            read: self.read,
        }
    }
}

/// The bounds of one wait for an admitted input's readable outcome.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AdmittedOutcomeRereadBounds {
    /// The whole wait, from the first read on.
    overall: Duration,
    /// One read; a read that hits it counts as not readable yet.
    per_read: Duration,
    /// The first pause between reads, doubling up to `per_read`.
    first_backoff: Duration,
}

impl AdmittedOutcomeRereadBounds {
    const HOST: Self = Self {
        overall: ADMITTED_OUTCOME_REREAD_BOUND,
        per_read: ADMITTED_OUTCOME_READ_BOUND,
        first_backoff: ADMITTED_OUTCOME_REREAD_FIRST_BACKOFF,
    };

    #[cfg(test)]
    const TEST: Self = Self {
        overall: TEST_ADMITTED_OUTCOME_REREAD_BOUND,
        per_read: TEST_ADMITTED_OUTCOME_READ_BOUND,
        first_backoff: TEST_ADMITTED_OUTCOME_REREAD_FIRST_BACKOFF,
    };

    /// The bounds every runtime-backed schedule host uses. The in-crate test
    /// profile shortens them, as the host's tick pacing does.
    fn for_host() -> Self {
        #[cfg(test)]
        {
            Self::TEST
        }
        #[cfg(not(test))]
        {
            Self::HOST
        }
    }
}

/// What one bounded read of an admitted input's terminal outcome said.
#[derive(Debug)]
enum AdmittedOutcomeRead {
    /// The input's own exact terminal completion.
    Readable(CompletionOutcome),
    /// Not readable yet, with its cause: no finalized receipt yet, a store
    /// read failure, or a read that hit its bound.
    NotYetReadable(String),
    /// A typed answer no later read changes: the input ended without a
    /// public completion, its receipt cannot be read, or the runtime does not
    /// know it.
    Unavailable(String),
}

/// Classify one answer of the exact terminal-completion read. `Ok(None)` and
/// `Internal` are not readable yet: the first means no finalized receipt
/// yet, and the second is a store read failure, which says nothing about the
/// input. Every other typed error is final.
fn classify_admitted_outcome_answer(
    input_id: &InputId,
    answer: AdmittedOutcomeAnswer,
) -> AdmittedOutcomeRead {
    match answer {
        Ok(Some(outcome)) => AdmittedOutcomeRead::Readable(outcome),
        Ok(None) => AdmittedOutcomeRead::NotYetReadable("no finalized receipt yet".to_string()),
        Err(RuntimeDriverError::Internal(error)) => {
            AdmittedOutcomeRead::NotYetReadable(format!("store read failed: {error}"))
        }
        // A degraded session whose driver a stalled commit still holds: the
        // reload settles that commit, so read again within the bound.
        Err(RuntimeDriverError::InputTerminalNotYetReadable { reason, .. }) => {
            AdmittedOutcomeRead::NotYetReadable(reason)
        }
        Err(error) => AdmittedOutcomeRead::Unavailable(format!(
            "runtime could not provide the exact terminal completion receipt for input {input_id}: {error}"
        )),
    }
}

/// Run one read under `bound`. A read that hits it is not readable yet.
async fn read_admitted_outcome_within(
    input_id: &InputId,
    bound: Duration,
    read: AdmittedOutcomeReadFuture,
) -> AdmittedOutcomeRead {
    match schedule_host_tokio::time::timeout(bound, read).await {
        Ok(answer) => classify_admitted_outcome_answer(input_id, answer),
        Err(_) => {
            AdmittedOutcomeRead::NotYetReadable(format!("the read did not answer within {bound:?}"))
        }
    }
}

/// The input of the bounded re-read loop: the admitted input, when its first
/// read started and the cause that read gave, the bounds, and the read itself.
#[cfg(not(target_arch = "wasm32"))]
struct AdmittedOutcomeReread {
    input_id: InputId,
    started: meerkat_core::time_compat::Instant,
    first_cause: String,
    bounds: AdmittedOutcomeRereadBounds,
    read: AdmittedOutcomeReadFn,
}

/// The one bounded re-read loop for an admitted input whose terminal outcome
/// cannot be read yet. It runs as the delivery's completion, so the driver's
/// waiter keeps renewing the claim's lease through it: the occurrence stays
/// AwaitingCompletion, its attempt count does not change, and nothing
/// reclaims it. Each round backs off (doubling from the first backoff up to
/// the per-read bound) and reads again under the per-read bound:
/// - the input's exact terminal completion ends the loop with it;
/// - a final typed answer ends it with the typed terminal at once;
/// - not readable yet reads again.
///
/// At the overall bound it ends delivery_failed with
/// runtime_completion_authority_unavailable, naming the bound and the last
/// cause. It never gives the occurrence up for a reclaim. Nothing in the
/// loop reloads a degraded session: a reload comes from the session's own
/// traffic, and without one the bound is the only end.
#[cfg(not(target_arch = "wasm32"))]
async fn reread_admitted_input_outcome(
    reread: AdmittedOutcomeReread,
) -> Result<CompletionOutcome, ScheduleDomainError> {
    let AdmittedOutcomeReread {
        input_id,
        started,
        first_cause,
        bounds,
        mut read,
    } = reread;
    let mut cause = first_cause;
    let mut backoff = bounds.first_backoff;
    loop {
        let remaining = bounds.overall.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        schedule_host_tokio::time::sleep(backoff.min(remaining)).await;
        let remaining = bounds.overall.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        match read_admitted_outcome_within(&input_id, bounds.per_read.min(remaining), read()).await
        {
            AdmittedOutcomeRead::Readable(outcome) => return Ok(outcome),
            AdmittedOutcomeRead::Unavailable(detail) => {
                return Err(authority_unavailable_completion(detail));
            }
            AdmittedOutcomeRead::NotYetReadable(next) => cause = next,
        }
        backoff = backoff.saturating_mul(2).min(bounds.per_read);
    }
    Err(authority_unavailable_completion(format!(
        "input {input_id} terminal unreadable for {:?}: {cause}",
        bounds.overall
    )))
}

/// Read an admitted input's terminal outcome once, under the per-read bound,
/// and map the answer to the completion the driver waits for. This read runs
/// inside the delivery, before the waiter starts renewing the claim, and its
/// bound keeps it inside the claim's lease.
/// - The input's exact terminal completion: the occurrence resolves from it.
/// - Not readable yet: the completion enters the bounded re-read loop
///   ([`reread_admitted_input_outcome`]), under the waiter's lease renewal.
/// - Any other typed answer: delivery_failed with
///   runtime_completion_authority_unavailable at once.
async fn admitted_input_completion(
    input_id: InputId,
    bounds: AdmittedOutcomeRereadBounds,
    mut read: AdmittedOutcomeReadFn,
) -> AcceptedScheduledInputCompletion {
    #[cfg(not(target_arch = "wasm32"))]
    let started = meerkat_core::time_compat::Instant::now();
    match read_admitted_outcome_within(&input_id, bounds.per_read, read()).await {
        AdmittedOutcomeRead::Readable(outcome) => {
            AcceptedScheduledInputCompletion::Terminal(outcome)
        }
        AdmittedOutcomeRead::Unavailable(detail) => {
            AcceptedScheduledInputCompletion::AuthorityUnavailable { detail }
        }
        #[cfg(not(target_arch = "wasm32"))]
        AdmittedOutcomeRead::NotYetReadable(first_cause) => {
            AcceptedScheduledInputCompletion::Reread(AdmittedOutcomeReread {
                input_id,
                started,
                first_cause,
                bounds,
                read,
            })
        }
        // Browser builds run no schedule driver, so no lease is renewed
        // across a re-read there.
        #[cfg(target_arch = "wasm32")]
        AdmittedOutcomeRead::NotYetReadable(cause) => {
            let _ = read;
            AcceptedScheduledInputCompletion::AuthorityUnavailable {
                detail: format!("input {input_id} terminal unreadable: {cause}"),
            }
        }
    }
}

/// The runtime's exact terminal-completion read of one admitted input, as
/// [`admitted_input_completion`] and the re-read loop call it.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn runtime_admitted_outcome_read(
    runtime_adapter: &MeerkatMachine,
    session_id: &SessionId,
    input_id: &InputId,
) -> AdmittedOutcomeReadFn {
    let runtime_adapter = runtime_adapter.clone();
    let session_id = session_id.clone();
    let input_id = input_id.clone();
    Box::new(move || {
        let runtime_adapter = runtime_adapter.clone();
        let session_id = session_id.clone();
        let input_id = input_id.clone();
        Box::pin(async move {
            runtime_adapter
                .input_terminal_completion(&session_id, &input_id)
                .await
        })
    })
}

/// The generated wait-failure resolution of `session_id`'s failed waits, as
/// [`completion_after_wait_failure`] asks it. A resolution that fails says
/// not resumable.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn runtime_wait_failure_resumable(
    runtime_adapter: &MeerkatMachine,
    session_id: &SessionId,
) -> AdmittedWaitResumableFn {
    let runtime_adapter = runtime_adapter.clone();
    let session_id = session_id.clone();
    Box::new(move |error| {
        let runtime_adapter = runtime_adapter.clone();
        let session_id = session_id.clone();
        Box::pin(async move {
            runtime_adapter
                .resolve_runtime_completion_wait_failure(&session_id, &error)
                .await
                .is_ok_and(|authority| authority.resumable)
        })
    })
}

/// Project one runtime admission into the schedule driver's typed delivery
/// contract.
///
/// Runtime returns no live completion handle when an accepted or
/// deduplicated input is already terminal at admission, or when no
/// completion is registered for it. Admission is proven either way. This
/// single adapter path reads the machine-authorized exact rich completion
/// receipt and replays it, so every schedule surface preserves the same
/// result class and payload; a coarse input-terminal class is never treated
/// as completion authority. The occurrence's terminal comes only from that
/// input's own outcome:
/// - the exact receipt: the occurrence resolves from it;
/// - `Ok(None)`, no finalized receipt yet: the input's receipt batch is
///   staged and not finalized yet (a session whose durability degraded keeps
///   it so until its reload), or the input has left the runtime (cold
///   recovery discarded its row, or a store-less runtime archived it). Like
///   a store read failure (`Internal`) or a read that hits its bound, this
///   is not readable yet: the completion re-reads the outcome while the
///   driver keeps the claim's lease, for up to five lease periods, then ends
///   delivery_failed with runtime_completion_authority_unavailable. An input
///   that left the runtime ends so at the bound, with no second admission;
/// - any other typed error (the input ended without a public completion,
///   its receipt cannot be read, the runtime does not know it):
///   delivery_failed with runtime_completion_authority_unavailable at once.
///
/// With a live completion handle the occurrence resolves from the handle's
/// outcome. A wait on it that fails with a rolled-back boundary or an
/// unknown durable outcome leaves the input admitted with its terminal still
/// to come, so the completion reads that terminal through the same bounded
/// loop instead of recording the wait failure.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub async fn runtime_delivery_dispatch_from_admission(
    runtime_adapter: &MeerkatMachine,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    outcome: meerkat_runtime::accept::AcceptOutcome,
    handle: Option<CompletionHandle>,
    materialized_session_id: Option<SessionId>,
) -> Result<DeliveryDispatch, ScheduleDomainError> {
    let (input_id, admission_outcome) = match outcome {
        meerkat_runtime::accept::AcceptOutcome::Accepted { input_id, .. } => {
            (input_id, ScheduleAdmissionOutcome::Accepted)
        }
        meerkat_runtime::accept::AcceptOutcome::Deduplicated { existing_id, .. } => {
            (existing_id, ScheduleAdmissionOutcome::Deduplicated)
        }
        meerkat_runtime::accept::AcceptOutcome::Rejected { reason } => {
            return Ok(immediate_delivery_failure(
                occurrence,
                reason.to_string(),
                DeliveryFailureReason::RuntimeRejected,
                Some(identity.correlation_id.clone()),
                materialized_session_id,
            ));
        }
        _ => {
            return Ok(immediate_delivery_failure(
                occurrence,
                "runtime returned an unknown admission outcome".to_string(),
                DeliveryFailureReason::RuntimeRejected,
                Some(identity.correlation_id.clone()),
                materialized_session_id,
            ));
        }
    };
    let correlation_id = Some(identity.correlation_id.clone());

    let accepted = match handle {
        Some(handle) => {
            // A wait that fails with a rolled-back boundary, an unknown
            // durable outcome or a failure the generated authority resolves
            // as resumable reads this input's own terminal.
            let read = runtime_admitted_outcome_read(runtime_adapter, session_id, &input_id);
            AcceptedScheduledInput {
                correlation_id: correlation_id.clone(),
                admission_outcome: ScheduleAdmissionOutcome::Accepted,
                completion: AcceptedScheduledInputCompletion::Handle {
                    wait: Box::pin(handle.try_wait()),
                    outcome_read: Some(AdmittedInputOutcomeRead {
                        input_id,
                        bounds: AdmittedOutcomeRereadBounds::for_host(),
                        read,
                        resumable: runtime_wait_failure_resumable(runtime_adapter, session_id),
                    }),
                },
            }
        }
        None => {
            let read = runtime_admitted_outcome_read(runtime_adapter, session_id, &input_id);
            AcceptedScheduledInput {
                correlation_id: correlation_id.clone(),
                admission_outcome: ScheduleAdmissionOutcome::Accepted,
                completion: admitted_input_completion(
                    input_id,
                    AdmittedOutcomeRereadBounds::for_host(),
                    read,
                )
                .await,
            }
        }
    }
    .with_admission_outcome(admission_outcome);

    Ok(build_dispatch_from_accepted(
        occurrence,
        accepted,
        materialized_session_id,
    ))
}

/// Admit one scheduled runtime input and reconcile the ambiguous error seam.
///
/// Persistent runtime admission can fail after the idempotency binding and
/// input row committed (for example while archiving terminal in-memory
/// carriers). An ordinary adapter error would falsely certify that no target
/// effect was admitted and make the Schedule driver terminalize the durable
/// `DispatchStarted` intent. This helper first re-drives the exact same input,
/// then consults the store-owned idempotency index. Only an authoritative miss
/// may return an ordinary pre-admission error; a committed binding or an
/// unavailable reconciliation read remains reclaimable as
/// `DeliveryRepairDeferred`.
///
/// When the host receives [`meerkat_runtime::RuntimeDriverError`] directly,
/// use [`accept_scheduled_runtime_input`] to preserve retryable build handoffs.
/// This helper accepts displayable errors from an unfenced admission. A
/// host whose admission is fenced uses
/// [`accept_fenced_schedule_runtime_input_with_reconciliation`], so that a
/// redelivery's existing-only admission keeps the same fence.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub async fn accept_schedule_runtime_input_with_reconciliation<F, Fut, E>(
    runtime_adapter: &MeerkatMachine,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    input: meerkat_runtime::Input,
    materialized_session_id: Option<SessionId>,
    accept: F,
) -> Result<DeliveryDispatch, ScheduleDomainError>
where
    F: FnMut(meerkat_runtime::Input) -> Fut,
    Fut: std::future::Future<
            Output = Result<
                (
                    meerkat_runtime::AcceptOutcome,
                    Option<meerkat_runtime::CompletionHandle>,
                ),
                E,
            >,
        >,
    E: std::fmt::Display,
{
    accept_fenced_schedule_runtime_input_with_reconciliation(
        runtime_adapter,
        session_id,
        occurrence,
        identity,
        input,
        materialized_session_id,
        ScheduleAdmissionFence::Unfenced,
        accept,
    )
    .await
}

/// The fence a session host admits a scheduled input under. A redelivery's
/// existing-only admission runs under the same fence as the host's ordinary
/// admission ([`accept_fenced_schedule_runtime_input_with_reconciliation`]).
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum ScheduleAdmissionFence<'a> {
    /// The runtime's admission with no attachment or member-residency fence.
    Unfenced,
    /// A mob member's session, admitted as
    /// [`MeerkatMachine::accept_input_with_completion_for_attachment_and_member_residency`]
    /// admits: only through this exact executor attachment, and only while
    /// the member's residency is `expected_member` (`None` is a peer-only
    /// member, never a vacant placement).
    AttachmentAndMemberResidency {
        attachment: &'a meerkat_runtime::RuntimeExecutorAttachmentWitness,
        expected_member:
            Option<&'a meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation>,
    },
}

impl ScheduleAdmissionFence<'_> {
    /// The failed attempt's attachment or placement was replaced. A retry
    /// will resolve the target again, including whether its owner still
    /// exists. Never use this read to authorize an input.
    async fn changed(self, runtime: &MeerkatMachine, session_id: &SessionId) -> bool {
        let Self::AttachmentAndMemberResidency {
            attachment,
            expected_member,
        } = self
        else {
            return false;
        };
        attachment.session_id() == session_id
            && (runtime
                .current_executor_attachment_witness(session_id)
                .await
                .as_ref()
                != Some(attachment)
                || runtime.member_incarnation(session_id).as_ref() != expected_member)
    }
}

/// [`accept_schedule_runtime_input_with_reconciliation`] for a host whose
/// `accept` admits under `fence`. A redelivery's existing-only admission
/// runs under the same fence, so it never answers from an attachment or a
/// member incarnation the host's ordinary admission would refuse; a fence
/// refusal there says nothing about the earlier admission and leaves the
/// occurrence reclaimable, as any other runtime error does.
/// For a runtime's typed errors, [`accept_scheduled_runtime_input`] also
/// keeps a pending build's fresh occurrence eligible for retry.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub async fn accept_fenced_schedule_runtime_input_with_reconciliation<F, Fut, E>(
    runtime_adapter: &MeerkatMachine,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    input: meerkat_runtime::Input,
    materialized_session_id: Option<SessionId>,
    fence: ScheduleAdmissionFence<'_>,
    accept: F,
) -> Result<DeliveryDispatch, ScheduleDomainError>
where
    F: FnMut(meerkat_runtime::Input) -> Fut,
    Fut: std::future::Future<
            Output = Result<
                (
                    meerkat_runtime::AcceptOutcome,
                    Option<meerkat_runtime::CompletionHandle>,
                ),
                E,
            >,
        >,
    E: std::fmt::Display,
{
    reconcile_fenced_schedule_input(
        runtime_adapter,
        session_id,
        occurrence,
        identity,
        input,
        materialized_session_id,
        fence,
        accept,
        |_| false,
    )
    .await
}

/// Admit a scheduled occurrence using the runtime's typed answer. Keep a
/// pending build's occurrence reclaimable under its original identity when
/// both attempts fail and the runtime confirms it has no admission yet.
/// A previous admission still takes precedence, including on redelivery
/// under an attachment and member residency fence.
#[allow(clippy::too_many_arguments)]
pub async fn accept_scheduled_runtime_input<F, Fut>(
    runtime_adapter: &MeerkatMachine,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    input: meerkat_runtime::Input,
    materialized_session_id: Option<SessionId>,
    fence: ScheduleAdmissionFence<'_>,
    accept: F,
) -> Result<DeliveryDispatch, ScheduleDomainError>
where
    F: FnMut(meerkat_runtime::Input) -> Fut,
    Fut: std::future::Future<
            Output = Result<
                (
                    meerkat_runtime::AcceptOutcome,
                    Option<meerkat_runtime::CompletionHandle>,
                ),
                meerkat_runtime::RuntimeDriverError,
            >,
        >,
{
    reconcile_fenced_schedule_input(
        runtime_adapter,
        session_id,
        occurrence,
        identity,
        input,
        materialized_session_id,
        fence,
        accept,
        |error| {
            matches!(
                error,
                meerkat_runtime::RuntimeDriverError::BuildReleasePending { .. }
            )
        },
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn reconcile_fenced_schedule_input<F, Fut, E>(
    runtime_adapter: &MeerkatMachine,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    input: meerkat_runtime::Input,
    materialized_session_id: Option<SessionId>,
    fence: ScheduleAdmissionFence<'_>,
    mut accept: F,
    release_pending: fn(&E) -> bool,
) -> Result<DeliveryDispatch, ScheduleDomainError>
where
    F: FnMut(meerkat_runtime::Input) -> Fut,
    Fut: std::future::Future<
            Output = Result<
                (
                    meerkat_runtime::AcceptOutcome,
                    Option<meerkat_runtime::CompletionHandle>,
                ),
                E,
            >,
        >,
    E: std::fmt::Display,
{
    let idempotency_key = input
        .header()
        .idempotency_key
        .as_ref()
        .map(|key| key.0.clone())
        .filter(|key| !key.is_empty())
        .ok_or_else(|| {
            ScheduleDomainError::Internal(
                "scheduled runtime input omitted its stable idempotency key".to_string(),
            )
        })?;
    // A redelivery of an occurrence whose earlier attempt recorded its
    // dispatch admits only as a replay of that attempt's input.
    #[cfg(not(target_arch = "wasm32"))]
    let existing = existing_admission_scope();
    #[cfg(target_arch = "wasm32")]
    let existing: Option<std::convert::Infallible> = None;
    if let Some(existing) = existing {
        #[cfg(not(target_arch = "wasm32"))]
        existing
            .consumed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        return accept_existing_schedule_runtime_input(
            runtime_adapter,
            session_id,
            occurrence,
            identity,
            input,
            materialized_session_id,
            existing,
            fence,
        )
        .await;
    }
    let redrive = input.clone();
    let redrive_input_id = redrive.id().clone();
    match accept(input).await {
        Ok((outcome, handle)) => {
            return runtime_delivery_dispatch_from_admission(
                runtime_adapter,
                session_id,
                occurrence,
                identity,
                outcome,
                handle,
                materialized_session_id,
            )
            .await;
        }
        Err(first_error) => match accept(redrive).await {
            Ok((
                outcome @ (meerkat_runtime::AcceptOutcome::Accepted { .. }
                | meerkat_runtime::AcceptOutcome::Deduplicated { .. }),
                handle,
            )) => {
                runtime_delivery_dispatch_from_admission(
                    runtime_adapter,
                    session_id,
                    occurrence,
                    identity,
                    outcome,
                    handle,
                    materialized_session_id,
                )
                .await
            }
            Ok((outcome, _)) => {
                let redrive_detail = format!("runtime returned {outcome:?} on exact redrive");
                reconcile_schedule_runtime_admission_binding(
                    runtime_adapter,
                    session_id,
                    occurrence,
                    identity,
                    redrive_input_id,
                    &idempotency_key,
                    materialized_session_id,
                    first_error.to_string(),
                    redrive_detail,
                    Ok(outcome),
                )
                .await
            }
            Err(redrive_error) => {
                let detail = format!(
                    "runtime admission failed before any durable binding for stable key {idempotency_key} ({first_error}; redrive: {redrive_error})"
                );
                let missing = if release_pending(&first_error)
                    || release_pending(&redrive_error)
                    || fence.changed(runtime_adapter, session_id).await
                {
                    ScheduleDomainError::DeliveryRepairDeferred { detail }
                } else {
                    ScheduleDomainError::Internal(detail)
                };
                reconcile_schedule_runtime_admission_binding(
                    runtime_adapter,
                    session_id,
                    occurrence,
                    identity,
                    redrive_input_id,
                    &idempotency_key,
                    materialized_session_id,
                    first_error.to_string(),
                    redrive_error.to_string(),
                    Err(missing),
                )
                .await
            }
        },
    }
}

/// Admit a redelivery through the runtime's deduplicate-only admission,
/// which decides it where it decides deduplication: the earlier input's
/// replay, or [`RuntimeDriverError::NoExistingAdmission`] with nothing
/// admitted. No admission is retried or reconciled here, since none can be
/// fresh.
/// - The replay: the occurrence waits for that input's own outcome.
/// - No earlier admission of an admitted redelivery (recovery discarded the
///   row, or a store-less runtime archived it): delivery_failed, nothing
///   admitted.
/// - No earlier admission of an unproven late redelivery: the adapter answers
///   that the target never admitted it, and the occurrence ends misfired.
/// - Any other error says nothing about the earlier admission: the
///   occurrence stays reclaimable (`DeliveryRepairDeferred`). A refusal of
///   the host's `fence` is one: the lookup did not run, and the next attempt
///   takes the host's attachment and member residency afresh.
///
/// The admission runs under the host's `fence`, as its ordinary admission
/// does.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
async fn accept_existing_schedule_runtime_input(
    runtime_adapter: &MeerkatMachine,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    input: meerkat_runtime::Input,
    materialized_session_id: Option<SessionId>,
    scope: ExistingAdmissionScope,
    fence: ScheduleAdmissionFence<'_>,
) -> Result<DeliveryDispatch, ScheduleDomainError> {
    let admitted = match fence {
        ScheduleAdmissionFence::Unfenced => {
            runtime_adapter
                .accept_existing_input_with_completion(session_id, input)
                .await
        }
        ScheduleAdmissionFence::AttachmentAndMemberResidency {
            attachment,
            expected_member,
        } => {
            runtime_adapter
                .accept_existing_input_with_completion_for_attachment_and_member_residency(
                    attachment,
                    input,
                    expected_member,
                )
                .await
        }
    };
    match admitted {
        Ok((outcome, handle)) => {
            runtime_delivery_dispatch_from_admission(
                runtime_adapter,
                session_id,
                occurrence,
                identity,
                outcome,
                handle,
                materialized_session_id,
            )
            .await
        }
        Err(RuntimeDriverError::NoExistingAdmission { key }) => match scope.existing {
            ExistingDelivery::Admitted => Ok(immediate_delivery_failure(
                occurrence,
                format!(
                    "the admitted input is no longer known to the runtime (idempotency key {key}); nothing was admitted"
                ),
                DeliveryFailureReason::RuntimeRejected,
                Some(identity.correlation_id.clone()),
                materialized_session_id,
            )),
            _ => {
                scope
                    .not_admitted
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                Err(ScheduleDomainError::DeliveryFailed {
                    occurrence_id: occurrence.occurrence_id.clone(),
                    reason: format!(
                        "the runtime never admitted idempotency key {key}; nothing was admitted"
                    ),
                })
            }
        },
        Err(error) => Err(ScheduleDomainError::DeliveryRepairDeferred {
            detail: format!("the redelivery could not read its earlier admission: {error}"),
        }),
    }
}

/// Browser builds run no schedule driver, so nothing redelivers there.
#[cfg(target_arch = "wasm32")]
#[allow(clippy::too_many_arguments)]
async fn accept_existing_schedule_runtime_input(
    _runtime_adapter: &MeerkatMachine,
    _session_id: &SessionId,
    _occurrence: &Occurrence,
    _identity: &ScheduleDeliveryIdentity,
    _input: meerkat_runtime::Input,
    _materialized_session_id: Option<SessionId>,
    scope: std::convert::Infallible,
    _fence: ScheduleAdmissionFence<'_>,
) -> Result<DeliveryDispatch, ScheduleDomainError> {
    match scope {}
}

/// Read only the original resident's durable binding. The current host's
/// projection is not an admission ledger and cannot prove a negative.
#[cfg(any(test, feature = "session-store"))]
pub(super) async fn recover_resident_runtime_admission(
    runtime_adapter: &MeerkatMachine,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
) -> Result<DeliveryDispatch, ScheduleDomainError> {
    let key = schedule_runtime_delivery_idempotency_key(
        runtime_adapter,
        session_id,
        occurrence,
        &identity.idempotency_key,
    )
    .await?;
    let stored = runtime_adapter
        .input_state_by_idempotency_key(session_id, &key)
        .await
        .map_err(delivery_lookup_unavailable)?
        .ok_or_else(|| delivery_lookup_unavailable("original resident admission unproven"))?;
    let existing_id = stored.state.input_id.clone();
    runtime_delivery_dispatch_from_admission(
        runtime_adapter,
        session_id,
        occurrence,
        identity,
        meerkat_runtime::AcceptOutcome::Deduplicated {
            input_id: existing_id.clone(),
            existing_id,
            existing_seed: stored.seed,
        },
        None,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn reconcile_schedule_runtime_admission_binding(
    runtime_adapter: &MeerkatMachine,
    session_id: &SessionId,
    occurrence: &Occurrence,
    identity: &ScheduleDeliveryIdentity,
    redrive_input_id: meerkat_core::lifecycle::InputId,
    idempotency_key: &str,
    materialized_session_id: Option<SessionId>,
    first_error: String,
    redrive_detail: String,
    no_binding_outcome: Result<meerkat_runtime::AcceptOutcome, ScheduleDomainError>,
) -> Result<DeliveryDispatch, ScheduleDomainError> {
    match runtime_adapter
        .input_state_by_idempotency_key(session_id, idempotency_key)
        .await
    {
        Ok(Some(stored)) => {
            let existing_id = stored.state.input_id.clone();
            tracing::warn!(
                %idempotency_key,
                %existing_id,
                %first_error,
                %redrive_detail,
                "recovered scheduled runtime admission from durable idempotency binding"
            );
            runtime_delivery_dispatch_from_admission(
                runtime_adapter,
                session_id,
                occurrence,
                identity,
                meerkat_runtime::AcceptOutcome::Deduplicated {
                    input_id: redrive_input_id,
                    existing_id,
                    existing_seed: stored.seed,
                },
                None,
                materialized_session_id,
            )
            .await
        }
        Ok(None) => {
            runtime_delivery_dispatch_from_admission(
                runtime_adapter,
                session_id,
                occurrence,
                identity,
                no_binding_outcome?,
                None,
                materialized_session_id,
            )
            .await
        }
        Err(reconciliation_error) => Err(ScheduleDomainError::DeliveryRepairDeferred {
            detail: format!(
                "runtime admission outcome for stable key {idempotency_key} is unknown after errors ({first_error}; redrive: {redrive_detail}); durable reconciliation failed: {reconciliation_error}"
            ),
        }),
    }
}

/// Runtime-facing delivery identity for a scheduled occurrence: schedule +
/// occurrence ONLY.
///
/// `attempt_count` is deliberately excluded (2026-07 P0, renamed from
/// `schedule_attempt_idempotency_key`): the runtime dedupes admissions on
/// this exact string, so an attempt-varying key admitted every lease-expiry
/// reclaim as a brand-new input while the previous attempt's turn was still
/// running — a duplicate turn per reclaim. With the occurrence-level key, a
/// retry of a live or already-ran delivery deduplicates at admission and
/// attaches to the existing input's completion instead. Attempt counts and
/// claim tokens remain store-side claim FENCING only (stale-completion
/// screening is unchanged).
pub fn schedule_delivery_idempotency_key(occurrence: &Occurrence) -> String {
    ScheduleDeliveryIdentity::for_occurrence(occurrence).idempotency_key
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn schedule_v0810_predecessor_delivery_keys(
    occurrence: &Occurrence,
) -> impl Iterator<Item = String> + '_ {
    (1..occurrence.attempt_count)
        .rev()
        .map(|predecessor_attempt| {
            format!(
                "schedule:{}:occurrence:{}:attempt:{predecessor_attempt}",
                occurrence.schedule_id, occurrence.occurrence_id
            )
        })
}

/// Resolve the one supported schedule-key upgrade boundary.
///
/// Meerkat 0.8.10 keyed a delivery by claim attempt. A redrive under 0.8.11
/// increments the durable attempt before delivery, so any earlier durable
/// attempt key can name work originally admitted by 0.8.10. The resolver
/// walks that finite key family newest-first: this remains correct after
/// repeated 0.8.11 reclaims that reused the same old binding. New occurrences
/// use the driver's 0.8.11 occurrence-stable key. This is intentionally not a
/// general legacy alias mechanism.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub async fn schedule_runtime_delivery_idempotency_key(
    runtime_adapter: &MeerkatMachine,
    session_id: &SessionId,
    occurrence: &Occurrence,
    canonical_idempotency_key: &str,
) -> Result<String, ScheduleDomainError> {
    let canonical_key = canonical_idempotency_key.to_owned();
    if occurrence.attempt_count <= 1 {
        return Ok(canonical_key);
    }

    // Prefer the canonical 0.8.11 binding once it exists. Otherwise walk the
    // finite set of prior durable claim attempts newest-first. This remains
    // correct across more than one 0.8.11 crash: attempt N may have reused an
    // attempt-1 key admitted by 0.8.10, so checking only N-1 would lose the
    // bridge on the next reclaim.
    let canonical = runtime_adapter
        .input_state_by_idempotency_key(session_id, &canonical_key)
        .await
        .map_err(delivery_lookup_unavailable)?;
    if canonical.is_some() {
        return Ok(canonical_key);
    }

    for candidate_key in schedule_v0810_predecessor_delivery_keys(occurrence) {
        let predecessor = runtime_adapter
            .input_state_by_idempotency_key(session_id, &candidate_key)
            .await
            .map_err(delivery_lookup_unavailable)?;
        if predecessor.is_some() {
            if candidate_key != canonical_key {
                tracing::info!(
                    schedule_id = %occurrence.schedule_id,
                    occurrence_id = %occurrence.occurrence_id,
                    predecessor_key = %candidate_key,
                    "reusing Meerkat 0.8.10 schedule delivery identity"
                );
            }
            return Ok(candidate_key);
        }
    }
    Ok(canonical_key)
}

/// Project the driver's canonical string correlation into the runtime's UUID
/// carrier. Parsing here makes the schedule/runtime seam fail closed if those
/// two typed representations ever drift.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn schedule_runtime_correlation_id(
    identity: &ScheduleDeliveryIdentity,
) -> Result<meerkat_runtime::CorrelationId, ScheduleDomainError> {
    let uuid = identity.correlation_id.parse().map_err(|error| {
        ScheduleDomainError::Internal(format!("invalid schedule correlation id: {error}"))
    })?;
    Ok(meerkat_runtime::CorrelationId::from_uuid(uuid))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    mod expiry_member_rows;
    #[cfg(not(target_arch = "wasm32"))]
    mod unavailable_lookup;

    #[tokio::test]
    async fn unpolled_schedule_host_shutdown_stops_blocked_supervisor() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct TaskDrop(Arc<AtomicBool>);

        impl Drop for TaskDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let task_dropped = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = oneshot::channel();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let join = schedule_host_tokio::task::spawn({
            let task_dropped = Arc::clone(&task_dropped);
            async move {
                let _drop = TaskDrop(task_dropped);
                let _ = started_tx.send(());
                let _ = shutdown_rx.await;
            }
        });
        started_rx.await.expect("blocked supervisor should start");
        let handle = ScheduleHostHandle {
            shutdown_tx: Some(shutdown_tx),
            worker_shutdown: ScheduleHostWorkerShutdown::default(),
            join: Some(join),
            workgraph_waits: None,
        };

        let shutdown = handle.shutdown();
        drop(shutdown);

        tokio::time::timeout(Duration::from_secs(1), async {
            while !task_dropped.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("dropping an unpolled shutdown must stop the supervisor");
    }

    #[tokio::test]
    async fn cancelling_polled_shutdown_stops_worker_installed_after_signal() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct TaskDrop(Arc<AtomicBool>);

        impl Drop for TaskDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let worker_dropped = Arc::new(AtomicBool::new(false));
        let worker_shutdown = ScheduleHostWorkerShutdown::default();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let (shutdown_observed_tx, shutdown_observed_rx) = oneshot::channel();
        let (cleanup_tx, cleanup_rx) = oneshot::channel();
        let (cleanup_complete_tx, cleanup_complete_rx) = oneshot::channel();
        let join = schedule_host_tokio::task::spawn({
            let worker_dropped = Arc::clone(&worker_dropped);
            let worker_shutdown = worker_shutdown.clone();
            async move {
                let _ = shutdown_rx.await;
                let mut worker_shutdown_rx = worker_shutdown.subscribe();
                {
                    let _drop = TaskDrop(worker_dropped);
                    wait_for_worker_shutdown(&mut worker_shutdown_rx).await;
                }
                let _ = shutdown_observed_tx.send(());
                let _ = cleanup_rx.await;
                let _ = cleanup_complete_tx.send(());
            }
        });
        let handle = ScheduleHostHandle {
            shutdown_tx: Some(shutdown_tx),
            worker_shutdown,
            join: Some(join),
            workgraph_waits: None,
        };

        let shutdown_task = schedule_host_tokio::task::spawn(handle.shutdown());
        tokio::time::timeout(Duration::from_secs(1), shutdown_observed_rx)
            .await
            .expect("shutdown should reach the supervisor")
            .expect("supervisor should install the in-flight worker");
        shutdown_task.abort();
        let _ = shutdown_task.await;

        assert!(worker_dropped.load(Ordering::Acquire));
        let _ = cleanup_tx.send(());
        tokio::time::timeout(Duration::from_secs(1), cleanup_complete_rx)
            .await
            .expect("detached supervisor cleanup should finish")
            .expect("supervisor should report cleanup completion");
    }

    #[tokio::test]
    async fn shutdown_cancels_pending_next_action_read() {
        use std::sync::atomic::{AtomicBool, Ordering};

        struct OperationDrop(Arc<AtomicBool>);

        impl Drop for OperationDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let operation_dropped = Arc::new(AtomicBool::new(false));
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let (started_tx, started_rx) = oneshot::channel();
        let wait_task = schedule_host_tokio::task::spawn({
            let operation_dropped = Arc::clone(&operation_dropped);
            async move {
                wait_for_worker_shutdown_or(&mut shutdown_rx, async move {
                    let _drop = OperationDrop(operation_dropped);
                    let _ = started_tx.send(());
                    std::future::pending::<()>().await;
                })
                .await
            }
        });
        started_rx
            .await
            .expect("pending next-action read should start");

        shutdown_tx.send_replace(true);
        let result = tokio::time::timeout(Duration::from_secs(1), wait_task)
            .await
            .expect("shutdown should stop the pending next-action read")
            .expect("wait task should not panic");
        assert!(result.is_none());
        assert!(operation_dropped.load(Ordering::Acquire));
    }

    /// Detail churn inside one stable class cannot punch through the incident
    /// rate limit. The latest detail is retained for the next heartbeat.
    #[test]
    fn incident_tracker_rate_limits_by_stable_class() {
        let heartbeat = std::time::Duration::from_mins(1);
        let mut tracker = ScheduleHostIncidentTracker::new(heartbeat);
        let start = meerkat_core::time_compat::Instant::now();

        assert!(matches!(
            tracker.observe(None, start),
            ScheduleHostHealthLog::Quiet
        ));

        assert!(matches!(
            tracker.observe(
                Some(ScheduleHostIncident::new(
                    ScheduleHostIncidentClass::DriverTickFailed,
                    "page 1 failed"
                )),
                start
            ),
            ScheduleHostHealthLog::Incident {
                class: ScheduleHostIncidentClass::DriverTickFailed,
                ..
            }
        ));

        // Different volatile detail, same class: still rate limited.
        assert!(matches!(
            tracker.observe(
                Some(ScheduleHostIncident::new(
                    ScheduleHostIncidentClass::DriverTickFailed,
                    "page 2 failed"
                )),
                start + std::time::Duration::from_millis(250)
            ),
            ScheduleHostHealthLog::Quiet
        ));

        match tracker.observe(
            Some(ScheduleHostIncident::new(
                ScheduleHostIncidentClass::DriverTickFailed,
                "page 3 failed",
            )),
            start + heartbeat + std::time::Duration::from_secs(1),
        ) {
            ScheduleHostHealthLog::Heartbeat {
                detail,
                consecutive,
                ..
            } => {
                assert_eq!(consecutive, 3);
                assert_eq!(detail, "page 3 failed");
            }
            other => panic!("expected heartbeat, got {other:?}"),
        }

        // A mechanism/class change is a distinct incident.
        assert!(matches!(
            tracker.observe(
                Some(ScheduleHostIncident::new(
                    ScheduleHostIncidentClass::NextActionReadFailed,
                    "index unavailable"
                )),
                start + heartbeat + std::time::Duration::from_secs(2)
            ),
            ScheduleHostHealthLog::Incident {
                class: ScheduleHostIncidentClass::NextActionReadFailed,
                ..
            }
        ));

        match tracker.observe(None, start + heartbeat + std::time::Duration::from_secs(3)) {
            ScheduleHostHealthLog::Recovered { after, .. } => assert_eq!(after, 4),
            other => panic!("expected recovery, got {other:?}"),
        }
    }

    /// A successful tick with row faults remains degraded, and its operator
    /// detail is bounded before entering the tracker.
    #[test]
    fn row_fault_incident_is_bounded_and_attributable() {
        let heartbeat = std::time::Duration::from_mins(1);
        let mut tracker = ScheduleHostIncidentTracker::new(heartbeat);
        let start = meerkat_core::time_compat::Instant::now();
        let mut report = meerkat_schedule::ScheduleTickReport::default();
        for index in 0..8 {
            report
                .occurrence_row_faults
                .push(meerkat_schedule::ScheduleStoreRowFault {
                    schedule_id: Some("sched-1".to_string()),
                    occurrence_id: Some(format!("occ-{index}")),
                    kind: meerkat_schedule::ScheduleStoreRowFaultKind::Deserialization,
                    detail: "poisoned row".repeat(200),
                });
        }
        let incident = incident_from_tick_report(&report).expect("row faults are unhealthy");

        match tracker.observe(Some(incident), start) {
            ScheduleHostHealthLog::Incident { class, detail } => {
                assert_eq!(class, ScheduleHostIncidentClass::DriverRowFaults);
                assert!(detail.contains("occ-0"), "{detail}");
                assert!(detail.contains("additional fault(s) omitted"), "{detail}");
                assert!(!detail.contains("occ-7"), "{detail}");
                assert!(
                    detail.len() < 2_500,
                    "bounded detail grew to {}",
                    detail.len()
                );
            }
            other => panic!("expected incident, got {other:?}"),
        }
    }

    /// Rotating durable pages remain one row-fault incident class rather than
    /// producing one ERROR per page.
    #[test]
    fn rotating_row_fault_pages_do_not_flood_incidents() {
        let heartbeat = std::time::Duration::from_mins(1);
        let mut tracker = ScheduleHostIncidentTracker::new(heartbeat);
        let start = meerkat_core::time_compat::Instant::now();

        for page in 0..4 {
            let action = tracker.observe(
                Some(ScheduleHostIncident::new(
                    ScheduleHostIncidentClass::DriverRowFaults,
                    format!("fault page {page}"),
                )),
                start + std::time::Duration::from_millis(250 * page),
            );
            if page == 0 {
                assert!(matches!(action, ScheduleHostHealthLog::Incident { .. }));
            } else {
                assert!(matches!(action, ScheduleHostHealthLog::Quiet));
            }
        }
    }

    /// 2026-07-29 incident: a failing tick retried at the fixed 4Hz interval
    /// forever (query spam priced in currency on remote stores). The backoff
    /// must escalate immediately on every failing tick, cap, and snap back
    /// to the base interval on the first progressing tick.
    #[test]
    fn tick_backoff_escalates_on_failing_ticks_and_resets_on_progress() {
        let base = Duration::from_millis(250);
        let cap = Duration::from_secs(30);
        let mut backoff = TickBackoff::new(base, cap, 8);
        let failure: Result<meerkat_schedule::ScheduleTickReport, _> = Err(
            meerkat_schedule::ScheduleDomainError::Internal("store unavailable".to_string()),
        );

        // Each failing tick doubles: 500ms, 1s, 2s, ...
        assert_eq!(backoff.observe(&failure), Duration::from_millis(500));
        assert_eq!(backoff.observe(&failure), Duration::from_secs(1));
        assert_eq!(backoff.observe(&failure), Duration::from_secs(2));
        // ... until the cap holds.
        for _ in 0..16 {
            assert!(backoff.observe(&failure) <= cap);
        }
        assert_eq!(backoff.observe(&failure), cap);

        // A progressing tick resets to the base interval at once.
        let mut claimed_one = meerkat_schedule::ScheduleTickReport::default();
        claimed_one.claimed_occurrences = 1;
        let progressing: Result<_, meerkat_schedule::ScheduleDomainError> = Ok(claimed_one);
        assert_eq!(backoff.observe(&progressing), base);
        // And the next failure starts escalating from the base again.
        assert_eq!(backoff.observe(&failure), Duration::from_millis(500));
    }

    /// Idle (successful but zero-progress) ticks keep the fast cadence
    /// through the grace run — freshly created work must be picked up
    /// promptly — then escalate, and any progressing tick resets both the
    /// interval and the grace counter.
    #[test]
    fn tick_backoff_tolerates_idle_grace_then_escalates_and_resets() {
        let base = Duration::from_millis(250);
        let cap = Duration::from_secs(30);
        let grace = 3;
        let mut backoff = TickBackoff::new(base, cap, grace);
        let idle: Result<_, meerkat_schedule::ScheduleDomainError> =
            Ok(meerkat_schedule::ScheduleTickReport::default());
        let mut planned_one = meerkat_schedule::ScheduleTickReport::default();
        planned_one.planned_occurrences = 1;
        let progressing: Result<_, meerkat_schedule::ScheduleDomainError> = Ok(planned_one);

        // Grace run: the base interval holds for `grace` idle ticks.
        for _ in 0..grace {
            assert_eq!(backoff.observe(&idle), base);
        }
        // Past the grace run, idle ticks escalate.
        assert_eq!(backoff.observe(&idle), Duration::from_millis(500));
        assert_eq!(backoff.observe(&idle), Duration::from_secs(1));

        // Progress resets the interval AND re-arms the grace run.
        assert_eq!(backoff.observe(&progressing), base);
        for _ in 0..grace {
            assert_eq!(backoff.observe(&idle), base);
        }
        assert_eq!(backoff.observe(&idle), Duration::from_millis(500));
    }

    /// Ask 16 regression, loop-level: the spawned schedule host loop must
    /// FEED tick outcomes into the health tracker and log them. Reverting
    /// the loop body to `let _ = driver.tick_once().await;` (the exact
    /// silent-discard shape the field incident hit) fails this test.
    #[tokio::test]
    async fn spawn_schedule_host_logs_failing_ticks() {
        use uuid::Uuid;

        struct FailingScheduleStore {
            wake_mode: meerkat_schedule::ScheduleStoreWakeMode,
            durable_wake_attempts: Arc<AtomicUsize>,
            list_schedules_attempts: Arc<AtomicUsize>,
        }

        #[async_trait]
        impl ScheduleStore for FailingScheduleStore {
            fn kind(&self) -> meerkat_schedule::ScheduleStoreKind {
                meerkat_schedule::ScheduleStoreKind::Custom
            }

            fn wake_mode(&self) -> meerkat_schedule::ScheduleStoreWakeMode {
                self.wake_mode
            }

            async fn wait_for_durable_wake(
                &self,
            ) -> Result<(), meerkat_schedule::ScheduleStoreError> {
                self.durable_wake_attempts
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic durable wake outage".to_string(),
                ))
            }

            async fn acquire_executor_lease(
                &self,
                request: meerkat_schedule::AcquireScheduleExecutorLeaseRequest,
            ) -> Result<
                meerkat_schedule::AcquireScheduleExecutorLeaseOutcome,
                meerkat_schedule::ScheduleStoreError,
            > {
                let now = chrono::Utc::now();
                Ok(
                    meerkat_schedule::AcquireScheduleExecutorLeaseOutcome::Acquired(
                        meerkat_schedule::ScheduleExecutorLease::from_store_commit(
                            request.owner_id,
                            uuid::Uuid::now_v7(),
                            1,
                            now,
                            now + request.lease_duration,
                        ),
                    ),
                )
            }

            async fn get_store_time_utc(
                &self,
            ) -> Result<chrono::DateTime<chrono::Utc>, meerkat_schedule::ScheduleStoreError>
            {
                Ok(chrono::Utc::now())
            }

            async fn next_action_time_utc(
                &self,
            ) -> Result<
                meerkat_schedule::ScheduleStoreActionTime,
                meerkat_schedule::ScheduleStoreError,
            > {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn read_due_refill_candidates(
                &self,
                _limit: usize,
            ) -> Result<meerkat_schedule::ScheduleRefillBatch, meerkat_schedule::ScheduleStoreError>
            {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn commit_schedule_write(
                &self,
                _write: meerkat_schedule::AuthorizedScheduleWrite,
            ) -> Result<
                meerkat_schedule::ScheduleTransitionCommit,
                meerkat_schedule::ScheduleStoreError,
            > {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn get_schedule(
                &self,
                _schedule_id: &meerkat_schedule::ScheduleId,
            ) -> Result<Option<meerkat_schedule::Schedule>, meerkat_schedule::ScheduleStoreError>
            {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn list_schedules(
                &self,
                _filter: meerkat_schedule::ScheduleFilter,
            ) -> Result<Vec<meerkat_schedule::Schedule>, meerkat_schedule::ScheduleStoreError>
            {
                self.list_schedules_attempts
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn commit_occurrence_write(
                &self,
                _write: meerkat_schedule::AuthorizedOccurrenceWrite,
            ) -> Result<
                meerkat_schedule::OccurrenceTransitionCommit,
                meerkat_schedule::ScheduleStoreError,
            > {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn commit_occurrence_writes(
                &self,
                _writes: Vec<meerkat_schedule::AuthorizedOccurrenceWrite>,
            ) -> Result<
                Vec<meerkat_schedule::OccurrenceTransitionCommit>,
                meerkat_schedule::ScheduleStoreError,
            > {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn commit_schedule_mutation(
                &self,
                _schedule: meerkat_schedule::AuthorizedScheduleWrite,
                _occurrences: Vec<meerkat_schedule::AuthorizedOccurrenceWrite>,
            ) -> Result<
                meerkat_schedule::ScheduleMutationCommit,
                meerkat_schedule::ScheduleStoreError,
            > {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn commit_schedule_refill(
                &self,
                _schedule: meerkat_schedule::AuthorizedScheduleWrite,
                _occurrences: Vec<meerkat_schedule::AuthorizedOccurrenceWrite>,
                _next_refill_at_utc: Option<chrono::DateTime<chrono::Utc>>,
            ) -> Result<
                meerkat_schedule::ScheduleMutationCommit,
                meerkat_schedule::ScheduleStoreError,
            > {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn record_refill_deadline_if_current(
                &self,
                _schedule_id: &meerkat_schedule::ScheduleId,
                _expected_revision: meerkat_schedule::ScheduleRevision,
                _expected_refill_at_utc: chrono::DateTime<chrono::Utc>,
                _next_refill_at_utc: Option<chrono::DateTime<chrono::Utc>>,
            ) -> Result<(), meerkat_schedule::ScheduleStoreError> {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn get_occurrence(
                &self,
                _occurrence_id: &meerkat_schedule::OccurrenceId,
            ) -> Result<Option<Occurrence>, meerkat_schedule::ScheduleStoreError> {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn list_occurrences(
                &self,
                _filter: meerkat_schedule::OccurrenceFilter,
            ) -> Result<Vec<Occurrence>, meerkat_schedule::ScheduleStoreError> {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn list_receipts(
                &self,
                _occurrence_id: &meerkat_schedule::OccurrenceId,
            ) -> Result<Vec<meerkat_schedule::DeliveryReceipt>, meerkat_schedule::ScheduleStoreError>
            {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn claim_due_occurrences(
                &self,
                _lease: &meerkat_schedule::ScheduleExecutorLease,
                _request: meerkat_schedule::ClaimDueRequest,
            ) -> Result<meerkat_schedule::ClaimDueResult, meerkat_schedule::ScheduleStoreError>
            {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn renew_occurrence_lease_if_current(
                &self,
                _request: meerkat_schedule::RenewOccurrenceLeaseRequest,
            ) -> Result<
                meerkat_schedule::RenewOccurrenceLeaseResult,
                meerkat_schedule::ScheduleStoreError,
            > {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn transition_occurrence_if_current(
                &self,
                _occurrence_id: &meerkat_schedule::OccurrenceId,
                _expected_attempt: u32,
                _expected_claim_token: Option<Uuid>,
                _transition: meerkat_schedule::OccurrenceLifecycleInput,
            ) -> Result<
                Option<meerkat_schedule::OccurrenceTransitionCommit>,
                meerkat_schedule::ScheduleStoreError,
            > {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }

            async fn transition_occurrence_with_receipt_if_current(
                &self,
                _occurrence_id: &meerkat_schedule::OccurrenceId,
                _expected_attempt: u32,
                _expected_claim_token: Option<Uuid>,
                _transition: meerkat_schedule::OccurrenceLifecycleInput,
                _runtime_outcome: Option<meerkat_schedule::RuntimeDeliveryOutcome>,
            ) -> Result<
                Option<meerkat_schedule::OccurrenceTransitionCommit>,
                meerkat_schedule::ScheduleStoreError,
            > {
                Err(meerkat_schedule::ScheduleStoreError::Internal(
                    "synthetic store outage".to_string(),
                ))
            }
        }

        #[derive(Clone)]
        struct SharedBuf(Arc<Mutex<Vec<u8>>>);

        impl std::io::Write for SharedBuf {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0
                    .lock()
                    .expect("log buffer lock")
                    .extend_from_slice(buf);
                Ok(buf.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let buf = Arc::new(Mutex::new(Vec::new()));
        let writer_buf = SharedBuf(Arc::clone(&buf));
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::ERROR)
            .with_writer(move || writer_buf.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        let local_list_schedules_attempts = Arc::new(AtomicUsize::new(0));
        let store = Arc::new(FailingScheduleStore {
            wake_mode: ScheduleStoreWakeMode::ProcessLocal,
            durable_wake_attempts: Arc::new(AtomicUsize::new(0)),
            list_schedules_attempts: Arc::clone(&local_list_schedules_attempts),
        }) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(PanicOnMaterializeHost {
            materialize_calls: Arc::new(AtomicUsize::new(0)),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = Arc::new(SharedScheduleTargetAdapter::new(
            service.clone(),
            session_host,
            mob_host,
        ));

        let handle = spawn_schedule_host(service, adapter, "tick-health-test");
        // cfg!(test) poll interval is 50ms; give the loop a few ticks.
        tokio::time::sleep(Duration::from_millis(300)).await;
        handle.shutdown().await;
        assert_eq!(
            local_list_schedules_attempts.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "the long-lived worker must never run the catalog-wide compatibility migration"
        );

        // A custom push store whose wait primitive fails terminates only the
        // worker. The supervisor reports the stable incident class, backs
        // off, and starts another worker while its public handle stays live.
        let durable_wake_attempts = Arc::new(AtomicUsize::new(0));
        let push_list_schedules_attempts = Arc::new(AtomicUsize::new(0));
        let store = Arc::new(FailingScheduleStore {
            wake_mode: ScheduleStoreWakeMode::Push,
            durable_wake_attempts: Arc::clone(&durable_wake_attempts),
            list_schedules_attempts: Arc::clone(&push_list_schedules_attempts),
        }) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(PanicOnMaterializeHost {
            materialize_calls: Arc::new(AtomicUsize::new(0)),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = Arc::new(SharedScheduleTargetAdapter::new(
            service.clone(),
            session_host,
            mob_host,
        ));
        let handle = spawn_schedule_host(service, adapter, "push-wake-supervision-test");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(handle.is_running(), "supervisor must survive worker exits");
        handle.shutdown().await;
        assert!(
            durable_wake_attempts.load(std::sync::atomic::Ordering::Relaxed) >= 2,
            "bounded supervision must retry a failed custom push wait"
        );
        assert_eq!(
            push_list_schedules_attempts.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "worker restarts must not repeat catalog-wide compatibility migration"
        );

        let logs = String::from_utf8(buf.lock().expect("log buffer lock").clone())
            .expect("captured logs should be utf8");
        assert!(
            logs.contains("schedule host entered an unhealthy state"),
            "the host loop must log failing tick outcomes, got: {logs}"
        );
        assert!(
            logs.contains("synthetic store outage"),
            "the incident log must carry the tick failure detail, got: {logs}"
        );
        assert!(
            logs.contains("durable_wake_failed"),
            "worker push-wait termination must be visible, got: {logs}"
        );
    }

    /// The store holds the firing lease under the host driver's own executor
    /// owner id and the driver holds no witness for it, as after an acquire
    /// whose reply was lost. The host loop must log that as an incident of
    /// its own class instead of idling as a healthy standby, and the ticks
    /// stay successful.
    #[tokio::test]
    async fn schedule_host_worker_logs_a_lockout_behind_its_own_executor_lease() {
        #[derive(Clone)]
        struct SharedBuf(Arc<Mutex<Vec<u8>>>);

        impl std::io::Write for SharedBuf {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0
                    .lock()
                    .expect("log buffer lock")
                    .extend_from_slice(buf);
                Ok(buf.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let buf = Arc::new(Mutex::new(Vec::new()));
        let writer_buf = SharedBuf(Arc::clone(&buf));
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::ERROR)
            .with_writer(move || writer_buf.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(Arc::clone(&store));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(PanicOnMaterializeHost {
            materialize_calls: Arc::new(AtomicUsize::new(0)),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = Arc::new(SharedScheduleTargetAdapter::new(
            service.clone(),
            session_host,
            mob_host,
        ));
        let lease_duration = ChronoDuration::seconds(SCHEDULE_HOST_LEASE_SECONDS);
        let driver = Arc::new(ScheduleDriver::new(
            service.clone(),
            service.store(),
            adapter.clone(),
            adapter,
            "lockout-host",
            ScheduleDriverConfig {
                claim_limit: 32,
                lease_duration,
            },
        ));

        // Learn the driver's executor owner id from the store, have the
        // driver give its witness up, and commit an acquisition under that id
        // whose reply the driver never sees.
        let report = driver.tick_once().await.expect("the first tick acquires");
        assert!(report.executor_authorized);
        let own_executor_id = store
            .observe_executor_lease()
            .await
            .expect("the executor lease view reads")
            .active
            .expect("the driver holds the lease")
            .owner_id;
        driver
            .release_executor_lease()
            .await
            .expect("the driver releases");
        let orphaned = store
            .acquire_executor_lease(meerkat_schedule::AcquireScheduleExecutorLeaseRequest {
                owner_id: own_executor_id.clone(),
                lease_duration,
            })
            .await
            .expect("the store commits the acquisition");
        assert!(matches!(
            orphaned,
            meerkat_schedule::AcquireScheduleExecutorLeaseOutcome::Acquired(_)
        ));
        drop(orphaned);

        // A locked-out tick succeeds and carries no row fault: it must not
        // feed the failure backoff, so a standby's tick pacing stays as it is.
        let report = driver
            .tick_once()
            .await
            .expect("a locked-out tick is not an error");
        assert!(!report.executor_authorized);
        assert!(
            incident_from_tick_report(&report).is_none(),
            "a lockout is not a row-fault incident"
        );

        let shutdown = ScheduleHostWorkerShutdown::default();
        let worker = tokio::spawn(run_schedule_host_worker(
            service,
            Arc::clone(&driver),
            ScheduleHostTiming {
                wake_mode: ScheduleStoreWakeMode::ProcessLocal,
                base_interval: Duration::from_millis(20),
                backoff_cap: Duration::from_millis(100),
                stable_window: Duration::from_millis(200),
            },
            shutdown.subscribe(),
        ));
        tokio::time::sleep(Duration::from_millis(300)).await;
        shutdown.signal();
        let exit = worker.await.expect("the worker task joins");
        assert!(exit.is_ok(), "the worker stops cleanly: {exit:?}");

        let logs = String::from_utf8(buf.lock().expect("log buffer lock").clone())
            .expect("captured logs should be utf8");
        assert!(
            logs.contains("executor_lease_self_lockout"),
            "the host must log the lockout behind its own lease as an incident, got: {logs}"
        );
        assert!(
            logs.contains(&own_executor_id),
            "the incident names the driver's own executor owner id, got: {logs}"
        );
        assert!(
            !logs.contains("driver_tick_failed"),
            "a locked-out tick is not a failed tick, got: {logs}"
        );
        assert_eq!(
            logs.matches("schedule host entered an unhealthy state")
                .count(),
            1,
            "one incident, rate limited while it persists, got: {logs}"
        );
    }

    /// Who the store says holds the firing lease when a driver asks for it.
    #[derive(Clone, Copy)]
    enum BusyLeaseHolder {
        /// Another executor: the asking driver is a plain standby.
        AnotherExecutor,
        /// The asking driver's own executor owner id: it is locked out.
        TheAskingDriver,
    }

    /// A store whose firing lease is always held, with work due now. Every
    /// tick of a driver on it is unauthorized, so only the executor lease
    /// and the next action time are ever read; it counts the lease requests,
    /// one per tick.
    struct BusyExecutorLeaseStore {
        holder: BusyLeaseHolder,
        lease_requests: AtomicUsize,
    }

    fn unread_by_an_unauthorized_tick() -> meerkat_schedule::ScheduleStoreError {
        meerkat_schedule::ScheduleStoreError::Internal(
            "an unauthorized tick must not reach this store call".to_string(),
        )
    }

    #[async_trait]
    impl ScheduleStore for BusyExecutorLeaseStore {
        fn kind(&self) -> meerkat_schedule::ScheduleStoreKind {
            meerkat_schedule::ScheduleStoreKind::Custom
        }

        fn wake_mode(&self) -> ScheduleStoreWakeMode {
            ScheduleStoreWakeMode::ProcessLocal
        }

        async fn wait_for_durable_wake(&self) -> Result<(), meerkat_schedule::ScheduleStoreError> {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn acquire_executor_lease(
            &self,
            request: meerkat_schedule::AcquireScheduleExecutorLeaseRequest,
        ) -> Result<
            meerkat_schedule::AcquireScheduleExecutorLeaseOutcome,
            meerkat_schedule::ScheduleStoreError,
        > {
            self.lease_requests.fetch_add(1, Ordering::SeqCst);
            let current_owner_id = match self.holder {
                BusyLeaseHolder::AnotherExecutor => "another-executor:1".to_string(),
                BusyLeaseHolder::TheAskingDriver => request.owner_id,
            };
            Ok(
                meerkat_schedule::AcquireScheduleExecutorLeaseOutcome::Busy {
                    current_owner_id,
                    expires_at_utc: chrono::Utc::now() + request.lease_duration,
                },
            )
        }

        async fn get_store_time_utc(
            &self,
        ) -> Result<chrono::DateTime<chrono::Utc>, meerkat_schedule::ScheduleStoreError> {
            Ok(chrono::Utc::now())
        }

        async fn next_action_time_utc(
            &self,
        ) -> Result<meerkat_schedule::ScheduleStoreActionTime, meerkat_schedule::ScheduleStoreError>
        {
            // Work is due now, so the host's wait is its backoff delay.
            let now = chrono::Utc::now();
            Ok(meerkat_schedule::ScheduleStoreActionTime {
                store_now_utc: now,
                next_action_at_utc: Some(now),
            })
        }

        async fn read_due_refill_candidates(
            &self,
            _limit: usize,
        ) -> Result<meerkat_schedule::ScheduleRefillBatch, meerkat_schedule::ScheduleStoreError>
        {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn commit_schedule_write(
            &self,
            _write: meerkat_schedule::AuthorizedScheduleWrite,
        ) -> Result<meerkat_schedule::ScheduleTransitionCommit, meerkat_schedule::ScheduleStoreError>
        {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn get_schedule(
            &self,
            _schedule_id: &meerkat_schedule::ScheduleId,
        ) -> Result<Option<meerkat_schedule::Schedule>, meerkat_schedule::ScheduleStoreError>
        {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn list_schedules(
            &self,
            _filter: meerkat_schedule::ScheduleFilter,
        ) -> Result<Vec<meerkat_schedule::Schedule>, meerkat_schedule::ScheduleStoreError> {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn commit_occurrence_write(
            &self,
            _write: meerkat_schedule::AuthorizedOccurrenceWrite,
        ) -> Result<
            meerkat_schedule::OccurrenceTransitionCommit,
            meerkat_schedule::ScheduleStoreError,
        > {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn commit_schedule_mutation(
            &self,
            _schedule: meerkat_schedule::AuthorizedScheduleWrite,
            _occurrences: Vec<meerkat_schedule::AuthorizedOccurrenceWrite>,
        ) -> Result<meerkat_schedule::ScheduleMutationCommit, meerkat_schedule::ScheduleStoreError>
        {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn commit_schedule_refill(
            &self,
            _schedule: meerkat_schedule::AuthorizedScheduleWrite,
            _occurrences: Vec<meerkat_schedule::AuthorizedOccurrenceWrite>,
            _next_refill_at_utc: Option<chrono::DateTime<chrono::Utc>>,
        ) -> Result<meerkat_schedule::ScheduleMutationCommit, meerkat_schedule::ScheduleStoreError>
        {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn record_refill_deadline_if_current(
            &self,
            _schedule_id: &meerkat_schedule::ScheduleId,
            _expected_revision: meerkat_schedule::ScheduleRevision,
            _expected_refill_at_utc: chrono::DateTime<chrono::Utc>,
            _next_refill_at_utc: Option<chrono::DateTime<chrono::Utc>>,
        ) -> Result<(), meerkat_schedule::ScheduleStoreError> {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn get_occurrence(
            &self,
            _occurrence_id: &meerkat_schedule::OccurrenceId,
        ) -> Result<Option<Occurrence>, meerkat_schedule::ScheduleStoreError> {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn list_occurrences(
            &self,
            _filter: meerkat_schedule::OccurrenceFilter,
        ) -> Result<Vec<Occurrence>, meerkat_schedule::ScheduleStoreError> {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn list_receipts(
            &self,
            _occurrence_id: &meerkat_schedule::OccurrenceId,
        ) -> Result<Vec<meerkat_schedule::DeliveryReceipt>, meerkat_schedule::ScheduleStoreError>
        {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn claim_due_occurrences(
            &self,
            _lease: &meerkat_schedule::ScheduleExecutorLease,
            _request: meerkat_schedule::ClaimDueRequest,
        ) -> Result<meerkat_schedule::ClaimDueResult, meerkat_schedule::ScheduleStoreError>
        {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn renew_occurrence_lease_if_current(
            &self,
            _request: meerkat_schedule::RenewOccurrenceLeaseRequest,
        ) -> Result<
            meerkat_schedule::RenewOccurrenceLeaseResult,
            meerkat_schedule::ScheduleStoreError,
        > {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn transition_occurrence_if_current(
            &self,
            _occurrence_id: &meerkat_schedule::OccurrenceId,
            _expected_attempt: u32,
            _expected_claim_token: Option<uuid::Uuid>,
            _transition: meerkat_schedule::OccurrenceLifecycleInput,
        ) -> Result<
            Option<meerkat_schedule::OccurrenceTransitionCommit>,
            meerkat_schedule::ScheduleStoreError,
        > {
            Err(unread_by_an_unauthorized_tick())
        }

        async fn transition_occurrence_with_receipt_if_current(
            &self,
            _occurrence_id: &meerkat_schedule::OccurrenceId,
            _expected_attempt: u32,
            _expected_claim_token: Option<uuid::Uuid>,
            _transition: meerkat_schedule::OccurrenceLifecycleInput,
            _runtime_outcome: Option<meerkat_schedule::RuntimeDeliveryOutcome>,
        ) -> Result<
            Option<meerkat_schedule::OccurrenceTransitionCommit>,
            meerkat_schedule::ScheduleStoreError,
        > {
            Err(unread_by_an_unauthorized_tick())
        }
    }

    /// How many ticks the host worker runs in `window` of paused time for a
    /// driver that never gets the firing lease.
    async fn unauthorized_ticks_in(holder: BusyLeaseHolder, window: Duration) -> usize {
        let counting = Arc::new(BusyExecutorLeaseStore {
            holder,
            lease_requests: AtomicUsize::new(0),
        });
        let store: Arc<dyn ScheduleStore> = counting.clone();
        let service = ScheduleService::new(Arc::clone(&store));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(PanicOnMaterializeHost {
            materialize_calls: Arc::new(AtomicUsize::new(0)),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = Arc::new(SharedScheduleTargetAdapter::new(
            service.clone(),
            session_host,
            mob_host,
        ));
        let driver = Arc::new(ScheduleDriver::new(
            service.clone(),
            store,
            adapter.clone(),
            adapter,
            "paced-host",
            ScheduleDriverConfig {
                claim_limit: 32,
                lease_duration: ChronoDuration::seconds(SCHEDULE_HOST_LEASE_SECONDS),
            },
        ));
        let shutdown = ScheduleHostWorkerShutdown::default();
        let worker = tokio::spawn(run_schedule_host_worker(
            service,
            driver,
            ScheduleHostTiming {
                wake_mode: ScheduleStoreWakeMode::ProcessLocal,
                base_interval: Duration::from_millis(50),
                backoff_cap: Duration::from_millis(400),
                stable_window: Duration::from_millis(200),
            },
            shutdown.subscribe(),
        ));
        tokio::time::sleep(window).await;
        shutdown.signal();
        let exit = worker.await.expect("the worker task joins");
        assert!(exit.is_ok(), "the worker stops cleanly: {exit:?}");
        counting.lease_requests.load(Ordering::SeqCst)
    }

    /// A lockout is reported, and changes nothing about when the host ticks:
    /// with work due and the lease held, the worker loop runs a locked-out
    /// driver on the standby's cadence (the base interval through the idle
    /// grace run, then the doubling backoff), not on a failing tick's
    /// (doubling from the first tick).
    #[tokio::test(start_paused = true)]
    async fn schedule_host_worker_paces_a_locked_out_driver_like_a_plain_standby() {
        let window = Duration::from_secs(1);
        let standby = unauthorized_ticks_in(BusyLeaseHolder::AnotherExecutor, window).await;
        let locked_out = unauthorized_ticks_in(BusyLeaseHolder::TheAskingDriver, window).await;
        // Base 50 ms for the first nine ticks (the grace run of eight), then
        // 100 ms and 200 ms: ticks at 50..=450, 550 and 750 ms.
        assert_eq!(standby, 11, "the standby's cadence in one second");
        assert_eq!(
            locked_out, standby,
            "a locked-out driver is paced exactly like a standby"
        );
    }

    use async_trait::async_trait;
    use meerkat_schedule::ScheduleStore;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    fn sample_occurrence() -> Occurrence {
        let schedule = meerkat_schedule::Schedule::new(meerkat_schedule::CreateScheduleRequest {
            name: Some("schedule-host-test".to_string()),
            description: None,
            trigger: meerkat_schedule::TriggerSpec::Interval(
                meerkat_schedule::IntervalTriggerSpec {
                    start_at_utc: chrono::Utc::now(),
                    every_seconds: 60,
                    end_at_utc: None,
                },
            ),
            target: TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: SessionId::new(),
                action: ScheduledSessionAction::Prompt {
                    prompt: ContentInput::Text("hello".to_string()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }),
            misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
            overlap_policy: meerkat_schedule::OverlapPolicy::SkipIfRunning,
            missing_target_policy: meerkat_schedule::MissingTargetPolicy::Skip,
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("sample schedule creation should pass generated authority");
        let mut occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat_schedule::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("sample occurrence planning should pass generated authority");
        occurrence.attempt_count = 1;
        occurrence
    }

    #[tokio::test]
    async fn durable_terminal_dedup_replays_completed_instead_of_failing_authority() {
        let occurrence = sample_occurrence();
        let accepted = AcceptedScheduledInput::with_runtime_terminal(
            Some("existing-input".to_string()),
            CompletionOutcome::CompletedWithoutResult,
        )
        .with_admission_outcome(ScheduleAdmissionOutcome::Deduplicated);

        let dispatch = build_dispatch_from_accepted(&occurrence, accepted, None);
        assert_eq!(
            dispatch.receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
        );
        let terminal = dispatch
            .completion
            .await
            .expect("durable terminal witness should be replayable");

        assert_eq!(terminal.phase, OccurrencePhase::AwaitingCompletion);
        assert_eq!(
            terminal.runtime_completion_outcome,
            Some(meerkat_schedule::RuntimeCompletionOutcome::Completed)
        );
        assert_eq!(terminal.delivery_failure_reason, None);
    }

    #[tokio::test]
    async fn durable_terminal_replay_preserves_rich_failure_metadata() {
        let occurrence = sample_occurrence();
        let accepted = AcceptedScheduledInput::with_runtime_terminal(
            Some("existing-input".to_string()),
            CompletionOutcome::CompletedWithFinalizationFailure {
                error: meerkat_core::TurnErrorMetadata::runtime_apply_failure(
                    "checkpoint commit failed",
                ),
            },
        )
        .with_admission_outcome(ScheduleAdmissionOutcome::Deduplicated);

        let terminal = build_dispatch_from_accepted(&occurrence, accepted, None)
            .completion
            .await
            .expect("exact durable completion receipt should be replayable");

        assert_eq!(
            terminal.runtime_completion_outcome,
            Some(meerkat_schedule::RuntimeCompletionOutcome::FinalizationFailed)
        );
        let detail = terminal.detail.expect("rich failure metadata");
        assert!(detail.contains("runtime_apply_failure"));
        assert!(detail.contains("checkpoint commit failed"));
    }

    #[test]
    fn v0810_predecessor_keys_survive_more_than_one_reclaim() {
        let mut occurrence = sample_occurrence();
        assert_eq!(
            schedule_v0810_predecessor_delivery_keys(&occurrence).collect::<Vec<_>>(),
            Vec::<String>::new(),
            "a first 0.8.11 attempt cannot have a 0.8.10 predecessor"
        );

        occurrence.attempt_count = 3;
        assert_eq!(
            schedule_v0810_predecessor_delivery_keys(&occurrence).collect::<Vec<_>>(),
            vec![
                format!(
                    "schedule:{}:occurrence:{}:attempt:2",
                    occurrence.schedule_id, occurrence.occurrence_id
                ),
                format!(
                    "schedule:{}:occurrence:{}:attempt:1",
                    occurrence.schedule_id, occurrence.occurrence_id
                ),
            ],
            "attempt 3 must still discover an attempt-1 binding after attempt 2 also crashed"
        );
    }

    #[test]
    fn mob_member_identity_rejects_pre_v0810_schema() {
        let v1 = r#"mob_member:{"schema":"meerkat.schedule.mob_member_identity.v1","mob_id":"ops","member":"watcher"}"#;
        let v2 = r#"mob_member:{"schema":"meerkat.schedule.mob_member_identity.v2","mob_id":"ops","member":"watcher"}"#;

        assert!(parse_mob_member_schedule_identity(v1).is_none());
        assert_eq!(
            parse_mob_member_schedule_identity(v2),
            Some(MobMemberScheduleIdentity {
                mob_id: "ops".to_string(),
                member: "watcher".to_string(),
            })
        );
    }

    #[test]
    fn store_action_delay_uses_store_clock_and_overdue_work_preserves_backoff() {
        let store_now_utc = chrono::Utc::now();
        let future_action = meerkat_schedule::ScheduleStoreActionTime {
            store_now_utc,
            next_action_at_utc: Some(store_now_utc + ChronoDuration::seconds(3)),
        };
        assert_eq!(
            duration_until_store_action(future_action),
            Some(Duration::from_secs(3))
        );
        assert_eq!(
            idle_delay_for_store_action(
                future_action,
                ScheduleStoreWakeMode::BoundedPoll {
                    max_interval: Duration::from_secs(5)
                },
                Duration::from_secs(10),
                Duration::from_millis(250),
            ),
            Some(Duration::from_secs(3))
        );

        let overdue_action = meerkat_schedule::ScheduleStoreActionTime {
            store_now_utc,
            next_action_at_utc: Some(store_now_utc - ChronoDuration::milliseconds(1)),
        };
        assert_eq!(
            duration_until_store_action(overdue_action),
            Some(Duration::ZERO)
        );
        assert_eq!(
            idle_delay_for_store_action(
                overdue_action,
                ScheduleStoreWakeMode::Push,
                Duration::from_secs(5),
                Duration::from_millis(250),
            ),
            Some(Duration::from_secs(5))
        );

        let no_action = meerkat_schedule::ScheduleStoreActionTime {
            store_now_utc,
            next_action_at_utc: None,
        };
        assert_eq!(
            idle_delay_for_store_action(
                no_action,
                ScheduleStoreWakeMode::ProcessLocal,
                Duration::from_secs(5),
                Duration::from_millis(250),
            ),
            None
        );
        assert_eq!(
            idle_delay_for_store_action(
                no_action,
                ScheduleStoreWakeMode::BoundedPoll {
                    max_interval: Duration::from_secs(5)
                },
                Duration::from_secs(10),
                Duration::from_millis(250),
            ),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            idle_delay_for_store_action(
                no_action,
                ScheduleStoreWakeMode::BoundedPoll {
                    max_interval: Duration::from_millis(100)
                },
                Duration::from_secs(10),
                Duration::from_millis(250),
            ),
            Some(Duration::from_millis(100)),
            "a non-zero store convergence bound must not be widened to the host base cadence"
        );
        assert_eq!(
            idle_delay_for_store_action(
                no_action,
                ScheduleStoreWakeMode::BoundedPoll {
                    max_interval: Duration::ZERO
                },
                Duration::from_secs(10),
                Duration::from_millis(250),
            ),
            Some(Duration::from_millis(250)),
            "zero cannot authorize a hot poll loop"
        );
    }

    #[tokio::test]
    async fn noop_mob_host_reports_clear_feature_required_failure() {
        let host = NoopScheduleMobHost::new(
            "scheduled mob targets require the mob feature on the CLI host",
        );
        let binding = MobTargetBinding::Member {
            mob_id: "ops".to_string(),
            member_id: "deploy-monitor".to_string(),
            action: meerkat_schedule::ScheduledMobAction::Send {
                content: ContentInput::Text("Check deploy state.".to_string()),
                render_metadata: None,
            },
        };

        let probe = host
            .probe_mob_target(&binding)
            .await
            .expect("probe should succeed");
        let TargetProbeOutcome::Missing { detail } = probe else {
            panic!("expected no-op mob host to report missing, got {probe:?}");
        };
        assert_eq!(
            detail.as_deref(),
            Some("scheduled mob targets require the mob feature on the CLI host")
        );

        let occurrence = sample_occurrence();
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let dispatch = host
            .deliver_mob_target(&occurrence, &identity, &binding)
            .await
            .expect("delivery dispatch");
        let terminal = dispatch.completion.await.expect("delivery terminal");

        assert_eq!(terminal.phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            terminal.detail.as_deref(),
            Some("scheduled mob targets require the mob feature on the CLI host")
        );
        assert_eq!(
            terminal.delivery_failure_reason,
            Some(DeliveryFailureReason::MobRejected)
        );
    }

    #[tokio::test]
    async fn accepted_schedule_dispatch_waits_for_runtime_completion_failure() {
        let terminal = delivery_terminal_from_completion_outcome(
            CompletionOutcome::CallbackPending {
                tool_use_id: "call-1".to_string(),
                tool_name: "external_approval".to_string(),
                args: serde_json::json!({"ticket": "INC-1"}),
                dedupe_key: None,
            },
            None,
        )
        .expect("a callback pending outcome is a runtime completion");

        assert_eq!(terminal.phase, OccurrencePhase::AwaitingCompletion);
        assert_eq!(
            terminal.runtime_completion_outcome,
            Some(meerkat_schedule::RuntimeCompletionOutcome::CallbackPending)
        );
        assert!(
            terminal
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("external_approval")
        );
        assert!(terminal.runtime_outcome.is_some());
    }

    /// An occurrence whose input ends with an unknown outcome ends its
    /// delivery terminally: the host answers that it holds no authority over
    /// the outcome, the occurrence records `DeliveryFailed`, and later ticks
    /// never fire, reclaim or redeliver it, since its run may have acted.
    #[tokio::test]
    async fn an_occurrence_whose_input_ends_outcome_unknown_is_never_fired_again() {
        struct ReadyTarget;
        #[async_trait]
        impl ScheduleTargetProbe for ReadyTarget {
            async fn probe_target(
                &self,
                _occurrence: &Occurrence,
            ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
                Ok(TargetProbeOutcome::Ready)
            }
        }
        struct OutcomeUnknownTarget {
            deliveries: AtomicUsize,
        }
        #[async_trait]
        impl ScheduleTargetDelivery for OutcomeUnknownTarget {
            async fn deliver_occurrence(
                &self,
                occurrence: &Occurrence,
                identity: &ScheduleDeliveryIdentity,
            ) -> Result<DeliveryDispatch, ScheduleDomainError> {
                self.deliveries.fetch_add(1, Ordering::SeqCst);
                Ok(build_dispatch_from_accepted(
                    occurrence,
                    AcceptedScheduledInput::with_runtime_terminal(
                        Some(identity.correlation_id.clone()),
                        CompletionOutcome::OutcomeUnknown {
                            run_id: meerkat_core::lifecycle::RunId::new(),
                        },
                    ),
                    None,
                ))
            }
        }

        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(Arc::clone(&store));
        let schedule = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("outcome-unknown-occurrence".to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() - ChronoDuration::seconds(1),
                },
                target: materialize_on_demand_target(),
                misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                overlap_policy: meerkat_schedule::OverlapPolicy::SkipIfRunning,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::Skip,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("the schedule plans its occurrence");
        let target = Arc::new(OutcomeUnknownTarget {
            deliveries: AtomicUsize::new(0),
        });
        let driver = ScheduleDriver::new(
            service.clone(),
            Arc::clone(&store),
            Arc::new(ReadyTarget),
            Arc::clone(&target) as Arc<dyn ScheduleTargetDelivery>,
            "outcome-unknown-driver",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: ChronoDuration::seconds(30),
            },
        );

        driver
            .tick_once()
            .await
            .expect("the first tick fires the occurrence");
        let mut failed = None;
        for _ in 0..200 {
            let occurrences = service
                .list_occurrences(&schedule.schedule_id)
                .await
                .expect("the occurrences list");
            if let Some(occurrence) = occurrences
                .into_iter()
                .find(|occurrence| occurrence.phase == OccurrencePhase::DeliveryFailed)
            {
                failed = Some(occurrence);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let failed = failed.expect("the occurrence ends delivery_failed");
        assert_eq!(
            failed.failure_class,
            Some(meerkat_schedule::OccurrenceFailureClass::InternalError)
        );
        assert!(
            failed
                .failure_detail
                .as_deref()
                .is_some_and(|detail| detail.contains("outcome unknown")),
            "the recorded state says the outcome is unknown: {:?}",
            failed.failure_detail
        );

        for _ in 0..3 {
            driver.tick_once().await.expect("a later tick");
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(
            target.deliveries.load(Ordering::SeqCst),
            1,
            "the occurrence is never fired, reclaimed or redelivered again"
        );
        let after = service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("the occurrences list")
            .into_iter()
            .find(|occurrence| occurrence.occurrence_id == failed.occurrence_id)
            .expect("the occurrence is listed");
        assert_eq!(after.phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(after.attempt_count, failed.attempt_count);
    }

    #[tokio::test]
    async fn accepted_schedule_dispatch_without_runtime_authority_reports_typed_completion_failure()
    {
        let occurrence = sample_occurrence();
        let dispatch = build_dispatch_from_accepted(
            &occurrence,
            AcceptedScheduledInput::with_authority_unavailable(
                Some("corr-1".to_string()),
                "runtime completion authority unavailable for terminal input",
            ),
            None,
        );

        let error = dispatch.completion.await.expect_err("completion failure");
        match error {
            ScheduleDomainError::DeliveryCompletionFailed { reason, detail } => {
                assert_eq!(
                    reason,
                    DeliveryCompletionFailureReason::RuntimeCompletionAuthorityUnavailable
                );
                assert_eq!(
                    detail,
                    "runtime completion authority unavailable for terminal input"
                );
            }
            other => panic!("unexpected completion error: {other}"),
        }
    }

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// A session host that must never be asked to materialize. Any
    /// `materialize_session` call records a hit and returns an error so the
    /// Layer B reuse guard regression is caught as a test failure rather than
    /// a silent duplicate session.
    struct PanicOnMaterializeHost {
        materialize_calls: Arc<AtomicUsize>,
    }

    struct BlockingProbeHost {
        entered: tokio::sync::Notify,
        probe_calls: Arc<AtomicUsize>,
        delivery_calls: Arc<AtomicUsize>,
        probe_future_dropped: Arc<AtomicBool>,
    }

    struct ProbeFutureDrop(Arc<AtomicBool>);

    impl Drop for ProbeFutureDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    struct IdentityResolvingHost {
        current_session_id: Arc<Mutex<SessionId>>,
        delivered_session_id: Arc<Mutex<Option<SessionId>>>,
        legacy_session_id: Option<SessionId>,
    }

    struct RecordingMaterializeHost {
        materialized_config_prompt: Arc<Mutex<Option<String>>>,
        dispatched_turn_prompt: Arc<Mutex<Option<String>>>,
    }

    #[async_trait]
    impl SurfaceScheduleSessionHost for PanicOnMaterializeHost {
        async fn probe_session_target(
            &self,
            _binding: &SessionTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            Ok(TargetProbeOutcome::Ready)
        }

        async fn materialize_session(
            &self,
            _occurrence: &Occurrence,
            _create: &SessionMaterializationSpec,
        ) -> Result<SessionId, ScheduleDomainError> {
            self.materialize_calls.fetch_add(1, Ordering::SeqCst);
            Err(ScheduleDomainError::Internal(
                "Layer B reuse guard must reuse the bound session, never materialize".to_string(),
            ))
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

    #[async_trait]
    impl SurfaceScheduleSessionHost for BlockingProbeHost {
        async fn probe_session_target(
            &self,
            _binding: &SessionTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            self.probe_calls.fetch_add(1, Ordering::AcqRel);
            let _drop = ProbeFutureDrop(Arc::clone(&self.probe_future_dropped));
            self.entered.notify_one();
            std::future::pending().await
        }

        async fn materialize_session(
            &self,
            _occurrence: &Occurrence,
            _create: &SessionMaterializationSpec,
        ) -> Result<SessionId, ScheduleDomainError> {
            panic!("blocked probe must prevent materialization")
        }

        async fn deliver_prompt(
            &self,
            _session_id: &SessionId,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            _dispatch: ScheduledPromptDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.delivery_calls.fetch_add(1, Ordering::AcqRel);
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
            self.delivery_calls.fetch_add(1, Ordering::AcqRel);
            Ok(immediate_completed_dispatch(
                occurrence,
                Some(identity.correlation_id.clone()),
            ))
        }
    }

    #[tokio::test]
    async fn dropping_real_schedule_host_stops_tick_releases_lease_and_prevents_delivery() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(Arc::clone(&store));
        let schedule = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("abort-safe-real-host".to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() - ChronoDuration::seconds(1),
                },
                target: TargetBinding::session(SessionTargetBinding::ExactSession {
                    session_id: SessionId::new(),
                    action: ScheduledSessionAction::Prompt {
                        prompt: ContentInput::Text("must not outlive shutdown".to_string()),
                        system_prompt: None,
                        render_metadata: None,
                        skill_refs: Vec::new(),
                        additional_instructions: Vec::new(),
                    },
                }),
                misfire_policy: meerkat_schedule::MisfirePolicy::CatchUpWithin {
                    window_seconds: 60,
                },
                overlap_policy: meerkat_schedule::OverlapPolicy::SkipIfRunning,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::Skip,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("schedule create should plan the due occurrence");

        let probe_calls = Arc::new(AtomicUsize::new(0));
        let delivery_calls = Arc::new(AtomicUsize::new(0));
        let probe_future_dropped = Arc::new(AtomicBool::new(false));
        let blocking_host = Arc::new(BlockingProbeHost {
            entered: tokio::sync::Notify::new(),
            probe_calls: Arc::clone(&probe_calls),
            delivery_calls: Arc::clone(&delivery_calls),
            probe_future_dropped: Arc::clone(&probe_future_dropped),
        });
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = blocking_host.clone();
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = Arc::new(SharedScheduleTargetAdapter::new(
            service.clone(),
            session_host,
            mob_host,
        ));
        let handle = spawn_schedule_host(service.clone(), adapter, "abort-safe-owner");

        tokio::time::timeout(Duration::from_secs(1), blocking_host.entered.notified())
            .await
            .expect("real driver should block inside target probe");
        assert_eq!(probe_calls.load(Ordering::Acquire), 1);
        assert_eq!(delivery_calls.load(Ordering::Acquire), 0);

        let shutdown = handle.shutdown();
        drop(shutdown);

        tokio::time::timeout(Duration::from_secs(1), async {
            while !probe_future_dropped.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("dropping shutdown must stop the real blocked tick");

        let replacement_lease = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let request = meerkat_schedule::AcquireScheduleExecutorLeaseRequest {
                    owner_id: "replacement-owner".to_string(),
                    lease_duration: ChronoDuration::seconds(60),
                };
                match store
                    .acquire_executor_lease(request)
                    .await
                    .expect("replacement lease acquisition should remain readable")
                {
                    meerkat_schedule::AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => {
                        break lease;
                    }
                    meerkat_schedule::AcquireScheduleExecutorLeaseOutcome::Busy { .. } => {
                        tokio::task::yield_now().await;
                    }
                }
            }
        })
        .await
        .expect("Drop must let the supervisor release its executor lease");
        assert_eq!(replacement_lease.owner_id(), "replacement-owner");
        store
            .release_executor_lease(replacement_lease)
            .await
            .expect("replacement lease should remain releasable");

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(probe_calls.load(Ordering::Acquire), 1);
        assert_eq!(delivery_calls.load(Ordering::Acquire), 0);
        let occurrences = service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("occurrence should remain inspectable");
        assert_eq!(occurrences.len(), 1);
        assert_eq!(occurrences[0].attempt_count, 1);
    }

    #[async_trait]
    impl SurfaceScheduleSessionHost for IdentityResolvingHost {
        async fn probe_session_target(
            &self,
            _binding: &SessionTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            Ok(TargetProbeOutcome::Ready)
        }

        async fn probe_identity_target(
            &self,
            binding: &IdentityTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            assert_eq!(binding.identity(), "domain:security");
            Ok(TargetProbeOutcome::Ready)
        }

        async fn resolve_identity_target(
            &self,
            binding: &IdentityTargetBinding,
        ) -> Result<Option<SessionId>, ScheduleDomainError> {
            assert_eq!(binding.identity(), "domain:security");
            Ok(Some(
                self.current_session_id
                    .lock()
                    .expect("current session lock")
                    .clone(),
            ))
        }

        async fn recover_session_target_identity(
            &self,
            binding: &SessionTargetBinding,
        ) -> Result<Option<IdentityTargetBinding>, ScheduleDomainError> {
            let Some(legacy_session_id) = &self.legacy_session_id else {
                return Ok(None);
            };
            if binding.resolved_session_id() != Some(legacy_session_id) {
                return Ok(None);
            }
            Ok(Some(IdentityTargetBinding::resumable(
                "domain:security",
                binding.action().clone(),
            )))
        }

        async fn materialize_session(
            &self,
            _occurrence: &Occurrence,
            _create: &SessionMaterializationSpec,
        ) -> Result<SessionId, ScheduleDomainError> {
            panic!("identity targets must resolve existing materialized sessions")
        }

        async fn deliver_prompt(
            &self,
            session_id: &SessionId,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            dispatch: ScheduledPromptDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            assert_eq!(dispatch.materialized_session_id, None);
            *self
                .delivered_session_id
                .lock()
                .expect("delivered session lock") = Some(session_id.clone());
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

    #[async_trait]
    impl SurfaceScheduleSessionHost for RecordingMaterializeHost {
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
            *self
                .materialized_config_prompt
                .lock()
                .expect("materialized prompt lock") = create.system_prompt.clone();
            Ok(occurrence.materialized_session_id())
        }

        async fn deliver_prompt(
            &self,
            _session_id: &SessionId,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            dispatch: ScheduledPromptDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            *self
                .dispatched_turn_prompt
                .lock()
                .expect("dispatch prompt lock") = dispatch.system_prompt;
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

    fn materialize_on_demand_target() -> TargetBinding {
        TargetBinding::session(SessionTargetBinding::materialize_on_demand(
            SessionMaterializationSpec {
                model: "claude-sonnet-4-6".to_string(),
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
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::Text("scheduled prompt".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        ))
    }

    fn identity_create_request(identity: &str) -> meerkat_schedule::CreateScheduleRequest {
        meerkat_schedule::CreateScheduleRequest {
            name: Some("identity-target".to_string()),
            description: None,
            trigger: meerkat_schedule::TriggerSpec::Once {
                due_at_utc: chrono::Utc::now() + ChronoDuration::days(1),
            },
            target: TargetBinding::identity(IdentityTargetBinding::resumable(
                identity,
                ScheduledSessionAction::Prompt {
                    prompt: ContentInput::Text("check in".to_string()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            )),
            misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
            overlap_policy: meerkat_schedule::OverlapPolicy::SkipIfRunning,
            missing_target_policy: meerkat_schedule::MissingTargetPolicy::MarkMisfired,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        }
    }

    /// A redelivery never materializes a session: an on-demand target that
    /// was never bound, and whose own deterministic session does not exist,
    /// holds no earlier admission. The redelivery probes that session
    /// read-only. An admitted redelivery ends delivery_failed with nothing
    /// admitted, and an unproven late one answers that the target never
    /// admitted it.
    #[tokio::test]
    async fn redelivery_of_an_unbound_on_demand_target_materializes_nothing() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let materialize_calls = Arc::new(AtomicUsize::new(0));
        let probes = Arc::new(AtomicUsize::new(0));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(OwnSessionHost {
            runtime: Arc::new(MeerkatMachine::ephemeral()),
            present: None,
            probes: Arc::clone(&probes),
            materialize_calls: Arc::clone(&materialize_calls),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> =
            Arc::new(NoopScheduleMobHost::new("mob targets unused here"));
        let adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, mob_host);
        let schedule = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("redelivery-unbound".to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() - ChronoDuration::seconds(1),
                },
                target: materialize_on_demand_target(),
                misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                overlap_policy: meerkat_schedule::OverlapPolicy::AllowConcurrent,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::Skip,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("schedule create should plan one occurrence");
        let occurrence = service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list occurrences")
            .into_iter()
            .next()
            .expect("one planned occurrence");
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);

        let admitted = adapter
            .deliver_existing_occurrence(&occurrence, &identity, ExistingDelivery::Admitted)
            .await
            .expect("the admitted redelivery answers");
        let ExistingDeliveryAnswer::Dispatch(dispatch) = admitted else {
            panic!("an admitted redelivery answers with a dispatch: {admitted:?}");
        };
        assert_eq!(
            dispatch.receipt.stage,
            DeliveryReceiptStage::DispatchStarted
        );
        let terminal = dispatch.completion.await.expect("the failure terminal");
        assert_eq!(terminal.phase, OccurrencePhase::DeliveryFailed);
        assert!(
            terminal
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("no longer known")),
            "{:?}",
            terminal.detail
        );

        let unproven = adapter
            .deliver_existing_occurrence(&occurrence, &identity, ExistingDelivery::UnprovenLate)
            .await
            .expect("the unproven redelivery answers");
        assert!(matches!(
            unproven,
            ExistingDeliveryAnswer::NotAdmittedPastDeadline
        ));
        assert_eq!(
            materialize_calls.load(Ordering::SeqCst),
            0,
            "a redelivery materializes nothing"
        );
        assert_eq!(
            probes.load(Ordering::SeqCst),
            2,
            "each redelivery probes the occurrence's own session"
        );
    }

    /// A session host whose sessions are the runtime's: it holds exactly the
    /// session `present` (every other exact session probes missing), decides
    /// a redelivery's existing-only admission, admits through
    /// [`accept_scheduled_runtime_input`], and never
    /// materializes.
    struct OwnSessionHost {
        runtime: Arc<MeerkatMachine>,
        present: Option<SessionId>,
        probes: Arc<AtomicUsize>,
        materialize_calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl SurfaceScheduleSessionHost for OwnSessionHost {
        async fn resolve_identity_target(
            &self,
            _binding: &IdentityTargetBinding,
        ) -> Result<Option<SessionId>, ScheduleDomainError> {
            Ok(self.present.clone())
        }

        async fn recover_resident_admission(
            &self,
            session_id: &SessionId,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            recover_resident_runtime_admission(&self.runtime, session_id, occurrence, identity)
                .await
        }

        fn decides_existing_admission(&self) -> bool {
            true
        }

        async fn probe_session_target(
            &self,
            binding: &SessionTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            self.probes.fetch_add(1, Ordering::SeqCst);
            match binding.resolved_session_id() {
                Some(session_id) if self.present.as_ref() != Some(session_id) => {
                    Ok(TargetProbeOutcome::Missing {
                        detail: Some(format!("session not found: {session_id}")),
                    })
                }
                _ => Ok(TargetProbeOutcome::Ready),
            }
        }

        async fn materialize_session(
            &self,
            _occurrence: &Occurrence,
            _create: &SessionMaterializationSpec,
        ) -> Result<SessionId, ScheduleDomainError> {
            self.materialize_calls.fetch_add(1, Ordering::SeqCst);
            Err(ScheduleDomainError::Internal(
                "this host never materializes".to_string(),
            ))
        }

        async fn deliver_prompt(
            &self,
            session_id: &SessionId,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            dispatch: ScheduledPromptDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            let mut prompt =
                meerkat_runtime::PromptInput::from_content_input(dispatch.prompt, None);
            prompt.header.idempotency_key = Some(meerkat_runtime::IdempotencyKey::new(
                identity.idempotency_key.clone(),
            ));
            prompt.header.source = meerkat_runtime::InputOrigin::System;
            prompt.header.correlation_id = Some(schedule_runtime_correlation_id(identity)?);
            accept_scheduled_runtime_input(
                &self.runtime,
                session_id,
                occurrence,
                identity,
                meerkat_runtime::Input::Prompt(prompt),
                dispatch.materialized_session_id,
                ScheduleAdmissionFence::Unfenced,
                |input| self.runtime.accept_input_with_completion(session_id, input),
            )
            .await
        }

        async fn deliver_event(
            &self,
            _session_id: &SessionId,
            _occurrence: &Occurrence,
            _identity: &ScheduleDeliveryIdentity,
            _dispatch: ScheduledEventDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            Err(ScheduleDomainError::Internal(
                "this host delivers prompts only".to_string(),
            ))
        }
    }

    /// The planned occurrences of a new schedule whose target is an unbound
    /// on-demand session, earliest first.
    async fn unbound_on_demand_occurrences(
        service: &ScheduleService,
        name: &str,
        occurrences: u32,
    ) -> Vec<Occurrence> {
        let schedule = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some(name.to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Interval(
                    meerkat_schedule::IntervalTriggerSpec {
                        start_at_utc: chrono::Utc::now(),
                        every_seconds: 60,
                        end_at_utc: None,
                    },
                ),
                target: materialize_on_demand_target(),
                misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                overlap_policy: meerkat_schedule::OverlapPolicy::AllowConcurrent,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::Skip,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(occurrences),
            })
            .await
            .expect("schedule create should plan its occurrences");
        let mut planned = service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list occurrences");
        planned.sort_by_key(|occurrence| occurrence.due_at_utc);
        assert_eq!(planned.len(), occurrences as usize);
        planned
    }

    /// The prompt an on-demand target's occurrence dispatches, as its first
    /// attempt does before any bind reaches the occurrence.
    fn unbound_prompt_dispatch() -> ScheduledPromptDispatch {
        ScheduledPromptDispatch {
            prompt: ContentInput::Text("scheduled prompt".to_string()),
            transient_turn_context: None,
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
            materialized_session_id: None,
        }
    }

    /// Direct adapter tests run each planned fire at its due time. Commit
    /// the generated claim and dispatch receipt before calling the adapter.
    async fn start_materializing_dispatch(
        service: &ScheduleService,
        planned: &Occurrence,
    ) -> Occurrence {
        use meerkat_schedule::{AdmissionEvidence, OccurrenceLifecycleInput};

        let store = service.store();
        let at_utc = planned.due_at_utc;
        let claim = store
            .transition_occurrence_if_current(
                &planned.occurrence_id,
                planned.attempt_count,
                None,
                OccurrenceLifecycleInput::Claim {
                    owner_id: "materializing-test".into(),
                    at_utc,
                    lease_expires_at_utc: at_utc + ChronoDuration::minutes(5),
                    claim_token: uuid::Uuid::now_v7(),
                    admission_evidence: AdmissionEvidence::None,
                },
            )
            .await
            .expect("claim the planned fire")
            .expect("the pending occurrence is current");
        let claimed = claim.successor();
        let identity = ScheduleDeliveryIdentity::for_occurrence(claimed);
        let started = store
            .transition_occurrence_with_receipt_if_current(
                &claimed.occurrence_id,
                claimed.attempt_count,
                claimed.claim_token(),
                OccurrenceLifecycleInput::DispatchStarted {
                    correlation_id: Some(identity.correlation_id),
                    at_utc,
                },
                None,
            )
            .await
            .expect("record the dispatch intent")
            .expect("the claim is current");
        assert_eq!(started.successor().phase, OccurrencePhase::Dispatching);
        started.successor().clone()
    }

    #[tokio::test]
    async fn build_release_defers_a_new_occurrence_but_recovers_an_admitted_one() {
        let service = ScheduleService::new(
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>
        );
        let occurrences = unbound_on_demand_occurrences(&service, "pending-build", 2).await;
        let session = occurrences[0].materialized_session_id();
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        runtime.register_session(session.clone()).await.unwrap();
        let host = OwnSessionHost {
            runtime: Arc::clone(&runtime),
            present: Some(session.clone()),
            probes: Arc::new(AtomicUsize::new(0)),
            materialize_calls: Arc::new(AtomicUsize::new(0)),
        };
        let first = ScheduleDeliveryIdentity::for_occurrence(&occurrences[0]);
        let next = ScheduleDeliveryIdentity::for_occurrence(&occurrences[1]);
        let deliver =
            || host.deliver_prompt(&session, &occurrences[0], &first, unbound_prompt_dispatch());
        assert_eq!(
            deliver().await.unwrap().receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionAccepted)
        );
        let registration = runtime
            .current_session_registration_witness(&session)
            .await
            .unwrap();
        runtime
            .try_hold_build_release_ingress(&registration)
            .await
            .unwrap()
            .commit();
        assert!(matches!(
            host.deliver_prompt(&session, &occurrences[1], &next, unbound_prompt_dispatch())
                .await,
            Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
        ));
        assert!(
            runtime
                .input_state_by_idempotency_key(&session, &next.idempotency_key)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            deliver().await.unwrap().receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
        );
    }

    /// Constructed state. No sequence at this base leaves an occurrence that
    /// is unbound at its redelivery holding an admission in its own
    /// deterministic session: the ordinary delivery binds what it
    /// materialized before it admits, a failed bind admits nothing, a bind
    /// skipped because the schedule moved to another revision or went away
    /// supersedes the occurrence or fails its reclaim, and the reclaim copies
    /// the schedule's binding onto the occurrence before it redelivers. The
    /// redelivery still looks there, read-only, as a defensive step: a late
    /// one finds the earlier admission instead of misfiring a delivery that
    /// ran, admits nothing new, and reports the session as materialized so
    /// the driver binds and records it. Before, it answered not admitted
    /// without a read.
    #[tokio::test]
    async fn a_late_redelivery_finds_an_earlier_admission_in_the_occurrences_own_session() {
        let service = ScheduleService::new(
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>
        );
        let occurrence = unbound_on_demand_occurrences(&service, "redelivery-own-session", 1)
            .await
            .remove(0);
        let session_id = occurrence.materialized_session_id();
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        runtime
            .register_session(session_id.clone())
            .await
            .expect("register the occurrence's own session");
        let probes = Arc::new(AtomicUsize::new(0));
        let materialize_calls = Arc::new(AtomicUsize::new(0));
        let host = Arc::new(OwnSessionHost {
            runtime: Arc::clone(&runtime),
            present: Some(session_id.clone()),
            probes: Arc::clone(&probes),
            materialize_calls: Arc::clone(&materialize_calls),
        });
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let earlier = host
            .deliver_prompt(
                &session_id,
                &occurrence,
                &identity,
                unbound_prompt_dispatch(),
            )
            .await
            .expect("the earlier attempt admits into the occurrence's own session");
        assert_eq!(
            earlier.receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionAccepted)
        );
        let mob_host: Arc<dyn SurfaceScheduleMobHost> =
            Arc::new(NoopScheduleMobHost::new("mob targets unused here"));
        let adapter = SharedScheduleTargetAdapter::new(service, host, mob_host);

        let answer = adapter
            .deliver_existing_occurrence(&occurrence, &identity, ExistingDelivery::UnprovenLate)
            .await
            .expect("the unproven late redelivery answers");
        let ExistingDeliveryAnswer::Dispatch(dispatch) = answer else {
            panic!("the redelivery finds the earlier admission: {answer:?}");
        };
        assert_eq!(
            dispatch.receipt.stage,
            DeliveryReceiptStage::DispatchAccepted
        );
        assert_eq!(
            dispatch.receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
        );
        assert_eq!(dispatch.materialized_session_id, Some(session_id.clone()));
        assert_eq!(
            dispatch.receipt.materialized_session_id,
            Some(session_id.clone())
        );
        assert_eq!(
            admitted_input_count(&runtime, &session_id).await,
            1,
            "the redelivery admits nothing new"
        );
        assert_eq!(probes.load(Ordering::SeqCst), 1);
        assert_eq!(materialize_calls.load(Ordering::SeqCst), 0);
    }

    /// The occurrence's own session exists but holds no admission of it: an
    /// admitted redelivery ends delivery_failed and an unproven late one
    /// answers not admitted, nothing is admitted, and neither reports the
    /// session, so the driver binds nothing.
    #[tokio::test]
    async fn a_redelivery_into_its_own_session_without_the_admission_binds_nothing() {
        let service = ScheduleService::new(
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>
        );
        let occurrence = unbound_on_demand_occurrences(&service, "redelivery-own-empty", 1)
            .await
            .remove(0);
        let session_id = occurrence.materialized_session_id();
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        runtime
            .register_session(session_id.clone())
            .await
            .expect("register the occurrence's own session");
        let host = Arc::new(OwnSessionHost {
            runtime: Arc::clone(&runtime),
            present: Some(session_id.clone()),
            probes: Arc::new(AtomicUsize::new(0)),
            materialize_calls: Arc::new(AtomicUsize::new(0)),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> =
            Arc::new(NoopScheduleMobHost::new("mob targets unused here"));
        let adapter = SharedScheduleTargetAdapter::new(service, host, mob_host);
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);

        let admitted = adapter
            .deliver_existing_occurrence(&occurrence, &identity, ExistingDelivery::Admitted)
            .await
            .expect("the admitted redelivery answers");
        let ExistingDeliveryAnswer::Dispatch(dispatch) = admitted else {
            panic!("an admitted redelivery answers with a dispatch: {admitted:?}");
        };
        assert_eq!(dispatch.materialized_session_id, None);
        assert_eq!(dispatch.receipt.materialized_session_id, None);
        let terminal = dispatch.completion.await.expect("the failure terminal");
        assert_eq!(terminal.phase, OccurrencePhase::DeliveryFailed);

        let unproven = adapter
            .deliver_existing_occurrence(&occurrence, &identity, ExistingDelivery::UnprovenLate)
            .await
            .expect("the unproven redelivery answers");
        assert!(
            matches!(unproven, ExistingDeliveryAnswer::NotAdmittedPastDeadline),
            "{unproven:?}"
        );
        assert_eq!(admitted_input_count(&runtime, &session_id).await, 0);
    }

    /// The binding a redelivery's found admission leads to is the ordinary
    /// one: the driver binds the reported session for the schedule and its
    /// pending occurrences (the same bind as an ordinary dispatch), so a
    /// later ordinary occurrence delivers into it and materializes nothing;
    /// and that bind never overwrites a binding another occurrence committed
    /// first.
    #[tokio::test]
    async fn a_found_admission_binds_its_session_for_later_occurrences_and_never_rebinds() {
        let service = ScheduleService::new(
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>
        );
        let planned = unbound_on_demand_occurrences(&service, "redelivery-binds", 3).await;
        assert!(matches!(
            service
                .bind_materialized_session_for_occurrence(
                    &planned[0],
                    &planned[0].materialized_session_id(),
                )
                .await,
            Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
        ));
        let first = &start_materializing_dispatch(&service, &planned[0]).await;
        let competitor = start_materializing_dispatch(&service, &planned[1]).await;
        let later = &planned[2];
        let session_id = first.materialized_session_id();
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        runtime
            .register_session(session_id.clone())
            .await
            .expect("register the first occurrence's own session");
        let materialize_calls = Arc::new(AtomicUsize::new(0));
        let host = Arc::new(OwnSessionHost {
            runtime: Arc::clone(&runtime),
            present: Some(session_id.clone()),
            probes: Arc::new(AtomicUsize::new(0)),
            materialize_calls: Arc::clone(&materialize_calls),
        });
        let first_identity = ScheduleDeliveryIdentity::for_occurrence(first);
        host.deliver_prompt(
            &session_id,
            first,
            &first_identity,
            unbound_prompt_dispatch(),
        )
        .await
        .expect("the earlier attempt admits");
        let mob_host: Arc<dyn SurfaceScheduleMobHost> =
            Arc::new(NoopScheduleMobHost::new("mob targets unused here"));
        let adapter = SharedScheduleTargetAdapter::new(
            service.clone(),
            Arc::clone(&host) as Arc<dyn SurfaceScheduleSessionHost>,
            mob_host,
        );
        let answer = adapter
            .deliver_existing_occurrence(first, &first_identity, ExistingDelivery::UnprovenLate)
            .await
            .expect("the redelivery answers");
        let ExistingDeliveryAnswer::Dispatch(dispatch) = answer else {
            panic!("the redelivery finds the earlier admission: {answer:?}");
        };
        let reported = dispatch
            .materialized_session_id
            .clone()
            .expect("the found admission reports its session");
        // The competing fire already holds a different, unbound dispatch.
        // Only the first binder may publish a session for later fires.
        service
            .bind_materialized_session_for_occurrence(first, &reported)
            .await
            .expect("the first dispatch binds its session");
        assert!(matches!(
            service
                .bind_materialized_session_for_occurrence(
                    &competitor,
                    &competitor.materialized_session_id(),
                )
                .await,
            Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
        ));

        let rejected = service
            .store()
            .get_occurrence(&competitor.occurrence_id)
            .await
            .expect("read the losing dispatch")
            .expect("the competing fire remains");
        assert_eq!(rejected, competitor, "the loser published no binding");
        let later = service
            .list_occurrences(&later.schedule_id)
            .await
            .expect("list occurrences")
            .into_iter()
            .find(|occurrence| occurrence.occurrence_id == later.occurrence_id)
            .expect("the later occurrence is still planned");
        assert_eq!(later.phase, OccurrencePhase::Pending);
        assert_eq!(
            bound_target_session_id(&later.target_snapshot).as_ref(),
            Some(&session_id)
        );
        let later = start_materializing_dispatch(&service, &later).await;
        let later_dispatch = adapter
            .deliver_occurrence(&later, &ScheduleDeliveryIdentity::for_occurrence(&later))
            .await
            .expect("the later occurrence delivers");
        assert_eq!(
            later_dispatch.materialized_session_id,
            Some(session_id.clone())
        );
        assert_eq!(admitted_input_count(&runtime, &session_id).await, 2);
        assert_eq!(materialize_calls.load(Ordering::SeqCst), 0);

        assert!(
            service
                .bind_materialized_session_for_occurrence(first, &SessionId::new())
                .await
                .is_err(),
            "the winning dispatch cannot rebind itself either"
        );
        let schedule = service.get(&first.schedule_id).await.expect("the schedule");
        let TargetBinding::Session(binding) = &schedule.target else {
            panic!("a session target");
        };
        assert_eq!(
            binding.resolved_session_id(),
            Some(&session_id),
            "a bind never overwrites the committed binding"
        );
    }

    /// A session host that admits a scheduled prompt through its own runtime
    /// call instead of [`accept_schedule_runtime_input_with_reconciliation`],
    /// so it never reads a redelivery's scope.
    struct OwnAdmissionHost {
        runtime: Arc<MeerkatMachine>,
        deliveries: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl SurfaceScheduleSessionHost for OwnAdmissionHost {
        async fn probe_session_target(
            &self,
            _binding: &SessionTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            Ok(TargetProbeOutcome::Ready)
        }

        async fn materialize_session(
            &self,
            _occurrence: &Occurrence,
            _create: &SessionMaterializationSpec,
        ) -> Result<SessionId, ScheduleDomainError> {
            Err(ScheduleDomainError::Internal(
                "this host targets an exact session".to_string(),
            ))
        }

        async fn deliver_prompt(
            &self,
            session_id: &SessionId,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            dispatch: ScheduledPromptDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.deliveries.fetch_add(1, Ordering::SeqCst);
            let mut prompt =
                meerkat_runtime::PromptInput::from_content_input(dispatch.prompt, None);
            prompt.header.idempotency_key = Some(meerkat_runtime::IdempotencyKey::new(
                identity.idempotency_key.clone(),
            ));
            prompt.header.correlation_id = Some(schedule_runtime_correlation_id(identity)?);
            let (outcome, handle) = self
                .runtime
                .accept_input_with_completion(session_id, meerkat_runtime::Input::Prompt(prompt))
                .await
                .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
            runtime_delivery_dispatch_from_admission(
                &self.runtime,
                session_id,
                occurrence,
                identity,
                outcome,
                handle,
                dispatch.materialized_session_id,
            )
            .await
        }

        async fn deliver_event(
            &self,
            _session_id: &SessionId,
            _occurrence: &Occurrence,
            _identity: &ScheduleDeliveryIdentity,
            _dispatch: ScheduledEventDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            Err(ScheduleDomainError::Internal(
                "this host delivers prompts only".to_string(),
            ))
        }
    }

    /// Delete after the session is bound and the adapter holds a real
    /// admission, before the driver records its admission receipt.
    #[tokio::test]
    async fn delete_after_first_materialized_admission_keeps_the_runtime_reply() {
        struct DeleteAfterAdmission {
            service: ScheduleService,
            host: OwnAdmissionHost,
            swept: std::sync::OnceLock<(Occurrence, Vec<DeliveryReceipt>)>,
        }

        #[async_trait]
        impl SurfaceScheduleSessionHost for DeleteAfterAdmission {
            async fn probe_session_target(
                &self,
                binding: &SessionTargetBinding,
            ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
                self.host.probe_session_target(binding).await
            }

            async fn materialize_session(
                &self,
                occurrence: &Occurrence,
                _create: &SessionMaterializationSpec,
            ) -> Result<SessionId, ScheduleDomainError> {
                let id = occurrence.materialized_session_id();
                self.host
                    .runtime
                    .register_session(id.clone())
                    .await
                    .unwrap();
                Ok(id)
            }

            async fn deliver_prompt(
                &self,
                session_id: &SessionId,
                occurrence: &Occurrence,
                identity: &ScheduleDeliveryIdentity,
                dispatch: ScheduledPromptDispatch,
            ) -> Result<DeliveryDispatch, ScheduleDomainError> {
                let accepted = self
                    .host
                    .deliver_prompt(session_id, occurrence, identity, dispatch)
                    .await?;
                assert_eq!(
                    accepted.receipt.stage,
                    DeliveryReceiptStage::DispatchAccepted
                );
                assert_eq!(
                    accepted.receipt.runtime_outcome,
                    Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionAccepted)
                );
                assert_eq!(accepted.materialized_session_id.as_ref(), Some(session_id));

                // The dispatch and schedule already share the binding before
                // the driver receives the admission reply.
                let schedule = self.service.get(&occurrence.schedule_id).await?;
                assert_eq!(
                    bound_target_session_id(&schedule.target).as_ref(),
                    Some(session_id)
                );
                let store = self.service.store();
                let current = store
                    .get_occurrence(&occurrence.occurrence_id)
                    .await?
                    .unwrap();
                assert_eq!(current.phase, OccurrencePhase::Dispatching);
                assert_eq!(current.attempt_count, 1);
                assert_eq!(
                    bound_target_session_id(&current.target_snapshot).as_ref(),
                    Some(session_id)
                );
                let deleted = self.service.delete(&occurrence.schedule_id).await?;
                assert!(
                    deleted
                        .superseded_ack_ids
                        .contains(&occurrence.occurrence_id)
                );
                self.swept
                    .set((
                        store
                            .get_occurrence(&occurrence.occurrence_id)
                            .await?
                            .unwrap(),
                        store.list_receipts(&occurrence.occurrence_id).await?,
                    ))
                    .expect("only one admission");
                Ok(accepted)
            }

            async fn deliver_event(
                &self,
                session_id: &SessionId,
                occurrence: &Occurrence,
                identity: &ScheduleDeliveryIdentity,
                dispatch: ScheduledEventDispatch,
            ) -> Result<DeliveryDispatch, ScheduleDomainError> {
                self.host
                    .deliver_event(session_id, occurrence, identity, dispatch)
                    .await
            }
        }

        let store: Arc<dyn ScheduleStore> = Arc::new(meerkat_schedule::MemoryScheduleStore::new());
        let service = ScheduleService::new(store.clone());
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        let host = Arc::new(DeleteAfterAdmission {
            service: service.clone(),
            host: OwnAdmissionHost {
                runtime: runtime.clone(),
                deliveries: Arc::new(AtomicUsize::new(0)),
            },
            swept: std::sync::OnceLock::new(),
        });
        let adapter = Arc::new(SharedScheduleTargetAdapter::new(
            service.clone(),
            host.clone(),
            Arc::new(NoopScheduleMobHost::new("no mob targets")),
        ));
        let first = unbound_on_demand_occurrences(&service, "delete-after-materialize", 1)
            .await
            .remove(0);
        let driver = host_runnable_driver(service.clone(), store.clone(), adapter);
        let tick = driver.tick_once().await.unwrap();
        let (after_delete, swept) = host
            .swept
            .get()
            .expect("delete committed inside the admission");
        assert_eq!(
            swept.iter().map(|r| r.stage).collect::<Vec<_>>(),
            [
                DeliveryReceiptStage::DispatchStarted,
                DeliveryReceiptStage::Superseded
            ]
        );
        assert_eq!(tick.claimed_occurrences, 1);
        assert_eq!(tick.fault_count(), 0, "{tick:?}");
        assert_eq!(tick.terminalized_occurrences, 0);

        // End the exact queued input after the handoff. Its completion
        // records a late result without appending a new terminal receipt.
        let session = first.materialized_session_id();
        let identity = ScheduleDeliveryIdentity::for_occurrence(&first);
        let input = runtime
            .input_state_by_idempotency_key(&session, &identity.idempotency_key)
            .await
            .unwrap()
            .expect("the original prompt was admitted");
        assert!(
            runtime
                .cancel_input_if_present(&session, &input.state.input_id, "cancel queued prompt")
                .await
                .unwrap()
        );
        let late = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let row = store
                    .get_occurrence(&first.occurrence_id)
                    .await
                    .unwrap()
                    .unwrap();
                let wire = serde_json::to_value(&row).unwrap();
                if let Some(resolution) =
                    wire["machine_state"]["late_completion_resolution"].as_str()
                {
                    // Cancelling a queued input before it owns a run
                    // publishes RuntimeTerminated to its completion handle.
                    assert_eq!(resolution, "runtime_transport_error");
                    assert!(
                        wire["machine_state"]["late_completion_detail"]
                            .as_str()
                            .is_some_and(|detail| detail.contains("cancel queued prompt")),
                        "{wire}"
                    );
                    break row;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the runtime reply reached the superseded occurrence");
        let deleted = service.get(&first.schedule_id).await.unwrap();
        assert_eq!(deleted.phase, meerkat_schedule::SchedulePhase::Deleted);
        assert_eq!(late.phase, OccurrencePhase::Superseded);
        assert_eq!(late.superseded_by_revision, Some(deleted.revision));
        assert_eq!(late.attempt_count, 1);
        // The sweep appends its own terminal receipt. It does not replace
        // the last dispatch receipt in the occurrence's checkpoint.
        assert_eq!(late.last_receipt, after_delete.last_receipt);
        assert_eq!(
            late.delivery_receipt_from_authority(None).unwrap(),
            *swept.last().unwrap()
        );
        assert_eq!(driver.tick_once().await.unwrap().claimed_occurrences, 0);
        assert_eq!(host.host.deliveries.load(Ordering::SeqCst), 1);
        assert_eq!(
            &store.list_receipts(&first.occurrence_id).await.unwrap(),
            swept
        );
    }

    /// A planned occurrence (ordinal `ordinal`) whose target is the exact
    /// session `session_id`, as its first attempt.
    fn exact_session_occurrence(session_id: &SessionId, ordinal: u64) -> Occurrence {
        let schedule = meerkat_schedule::Schedule::new(meerkat_schedule::CreateScheduleRequest {
            name: Some("existing-admission".to_string()),
            description: None,
            trigger: meerkat_schedule::TriggerSpec::Interval(
                meerkat_schedule::IntervalTriggerSpec {
                    start_at_utc: chrono::Utc::now(),
                    every_seconds: 60,
                    end_at_utc: None,
                },
            ),
            target: TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: session_id.clone(),
                action: ScheduledSessionAction::Prompt {
                    prompt: ContentInput::Text("scheduled prompt".to_string()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }),
            misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
            overlap_policy: meerkat_schedule::OverlapPolicy::SkipIfRunning,
            missing_target_policy: meerkat_schedule::MissingTargetPolicy::MarkMisfired,
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule creation should pass generated authority");
        let mut occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat_schedule::OccurrenceOrdinal(ordinal),
            chrono::Utc::now(),
        )
        .expect("occurrence planning should pass generated authority");
        occurrence.attempt_count = 1;
        occurrence
    }

    async fn admitted_input_count(runtime: &MeerkatMachine, session_id: &SessionId) -> usize {
        runtime
            .meerkat_machine_spine_snapshot(session_id)
            .await
            .expect("the session is registered")
            .inputs
            .admission_order
            .len()
    }

    /// A session host that keeps the trait's default does not decide an
    /// existing-only admission, so the adapter never asks it to redeliver an
    /// unproven late occurrence: the answer is not admitted, and nothing
    /// reaches the runtime. An admitted redelivery goes through its ordinary
    /// delivery, like the other defaults. Before the capability, the adapter
    /// asked every host, and one that admits through its own runtime call
    /// admitted the late delivery fresh.
    #[tokio::test]
    async fn a_host_that_does_not_decide_existing_admission_never_redelivers_late() {
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        runtime
            .register_session(session_id.clone())
            .await
            .expect("register the target session");
        let deliveries = Arc::new(AtomicUsize::new(0));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(OwnAdmissionHost {
            runtime: Arc::clone(&runtime),
            deliveries: Arc::clone(&deliveries),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> =
            Arc::new(NoopScheduleMobHost::new("mob targets unused here"));
        let service = ScheduleService::new(
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>
        );
        let adapter = SharedScheduleTargetAdapter::new(service, session_host, mob_host);

        let late = exact_session_occurrence(&session_id, 0);
        let answer = adapter
            .deliver_existing_occurrence(
                &late,
                &ScheduleDeliveryIdentity::for_occurrence(&late),
                ExistingDelivery::UnprovenLate,
            )
            .await
            .expect("the unproven late redelivery answers");
        assert!(
            matches!(answer, ExistingDeliveryAnswer::NotAdmittedPastDeadline),
            "an unproven late redelivery is never asked of this host: {answer:?}"
        );
        assert_eq!(
            deliveries.load(Ordering::SeqCst),
            0,
            "the host is not asked"
        );
        assert_eq!(
            admitted_input_count(&runtime, &session_id).await,
            0,
            "nothing reaches the runtime"
        );

        let admitted = exact_session_occurrence(&session_id, 1);
        let answer = adapter
            .deliver_existing_occurrence(
                &admitted,
                &ScheduleDeliveryIdentity::for_occurrence(&admitted),
                ExistingDelivery::Admitted,
            )
            .await
            .expect("the admitted redelivery answers");
        let ExistingDeliveryAnswer::Dispatch(dispatch) = answer else {
            panic!("an admitted redelivery answers with a dispatch: {answer:?}");
        };
        assert_eq!(
            dispatch.receipt.stage,
            DeliveryReceiptStage::DispatchAccepted
        );
        assert_eq!(
            deliveries.load(Ordering::SeqCst),
            1,
            "an admitted redelivery goes through the host's ordinary delivery"
        );
    }

    /// [`OwnAdmissionHost`] declaring that it decides existing-only admission
    /// while it still admits through its own runtime call.
    struct DeclaringOwnAdmissionHost(OwnAdmissionHost);

    #[async_trait]
    impl SurfaceScheduleSessionHost for DeclaringOwnAdmissionHost {
        fn decides_existing_admission(&self) -> bool {
            true
        }

        async fn probe_session_target(
            &self,
            binding: &SessionTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            self.0.probe_session_target(binding).await
        }

        async fn materialize_session(
            &self,
            occurrence: &Occurrence,
            create: &SessionMaterializationSpec,
        ) -> Result<SessionId, ScheduleDomainError> {
            self.0.materialize_session(occurrence, create).await
        }

        async fn deliver_prompt(
            &self,
            session_id: &SessionId,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            dispatch: ScheduledPromptDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.0
                .deliver_prompt(session_id, occurrence, identity, dispatch)
                .await
        }

        async fn deliver_event(
            &self,
            session_id: &SessionId,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            dispatch: ScheduledEventDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.0
                .deliver_event(session_id, occurrence, identity, dispatch)
                .await
        }
    }

    /// A host that declares it decides existing-only admission but admits
    /// through its own runtime call never reads the redelivery scope: the
    /// adapter reports the incident, and a debug build stops on it, so a
    /// host that stops consulting the scope fails its rows instead of
    /// passing silently.
    #[cfg(debug_assertions)]
    #[tokio::test]
    #[should_panic(expected = "redelivery admitted without consulting the redelivery scope")]
    async fn a_declaring_host_that_bypasses_the_redelivery_scope_is_an_incident() {
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        runtime
            .register_session(session_id.clone())
            .await
            .expect("register the target session");
        let session_host: Arc<dyn SurfaceScheduleSessionHost> =
            Arc::new(DeclaringOwnAdmissionHost(OwnAdmissionHost {
                runtime: Arc::clone(&runtime),
                deliveries: Arc::new(AtomicUsize::new(0)),
            }));
        let mob_host: Arc<dyn SurfaceScheduleMobHost> =
            Arc::new(NoopScheduleMobHost::new("mob targets unused here"));
        let service = ScheduleService::new(
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>
        );
        let adapter = SharedScheduleTargetAdapter::new(service, session_host, mob_host);
        let late = exact_session_occurrence(&session_id, 0);
        let _answer = adapter
            .deliver_existing_occurrence(
                &late,
                &ScheduleDeliveryIdentity::for_occurrence(&late),
                ExistingDelivery::UnprovenLate,
            )
            .await;
    }

    /// A service with a probe attached, and the adapter that owns the probe:
    /// the service holds it weakly, so it judges only while the caller keeps
    /// the adapter.
    fn probe_attached_service() -> (ScheduleService, SharedScheduleTargetAdapter) {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(PanicOnMaterializeHost {
            materialize_calls: Arc::new(AtomicUsize::new(0)),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, mob_host);
        (service, adapter)
    }

    /// GAP 2 regression: an identity target no host on the surface
    /// recognizes could previously be created and then misfire
    /// `target_missing` on every occurrence forever. Constructing the
    /// delivery adapter attaches a create-time deliverability probe.
    #[tokio::test]
    async fn create_refuses_identity_target_no_surface_host_recognizes() {
        let (service, _adapter) = probe_attached_service();
        let error = service
            .create(identity_create_request("domain:security"))
            .await
            .expect_err("a bare identity no host recognizes must fail at create");
        assert!(
            matches!(
                &error,
                meerkat_schedule::ScheduleDomainError::InvalidSchedule(reason)
                    if reason.contains("not deliverable")
                        // The refusal must carry the exact detail the fire
                        // path would have reported on every misfire.
                        && reason.contains(
                            "scheduled identity targets are not supported by this session host"
                        )
            ),
            "expected a create-time deliverability refusal carrying the fire-path detail, found {error:?}"
        );
    }

    /// The agent-facing `current_session` shortcut keeps resolving with the
    /// create-time probe attached: for a mob member the resolver rewrites it
    /// to the member's identity form, which the mob host recognizes.
    #[tokio::test]
    async fn current_session_shortcut_still_resolves_with_probe_attached() {
        use meerkat_core::AgentToolDispatcher;

        struct MemberRecognizingMobHost;

        #[async_trait]
        impl SurfaceScheduleMobHost for MemberRecognizingMobHost {
            async fn probe_mob_target(
                &self,
                _binding: &MobTargetBinding,
            ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
                Ok(TargetProbeOutcome::Missing { detail: None })
            }

            async fn deliver_mob_target(
                &self,
                _occurrence: &Occurrence,
                _identity: &ScheduleDeliveryIdentity,
                _binding: &MobTargetBinding,
            ) -> Result<DeliveryDispatch, ScheduleDomainError> {
                Err(ScheduleDomainError::Internal(
                    "delivery is out of scope for this test".to_string(),
                ))
            }

            async fn probe_identity_target(
                &self,
                binding: &IdentityTargetBinding,
            ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
                Ok(parse_mob_member_schedule_identity(binding.identity())
                    .map(|_| TargetProbeOutcome::Ready))
            }
        }

        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(PanicOnMaterializeHost {
            materialize_calls: Arc::new(AtomicUsize::new(0)),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(MemberRecognizingMobHost);
        let _adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, mob_host);

        let binding = meerkat_core::MobMemberBinding {
            mob_id: "ops".to_string(),
            role: "watcher".to_string(),
            member: "watcher".to_string(),
        };
        let dispatcher = meerkat_schedule::CurrentSessionScheduleToolDispatcher::new_with_resolver(
            Arc::new(meerkat_schedule::ScheduleToolDispatcher::new(
                service.clone(),
            )),
            SessionId::new(),
            Arc::new(MobMemberCurrentSessionScheduleResolver::new(
                binding.clone(),
            )),
        );

        let request = serde_json::json!({
            "name": "self-followup",
            "trigger": {
                "type": "once",
                "due_at_utc": (chrono::Utc::now() + ChronoDuration::days(1)).to_rfc3339(),
            },
            "target": {
                "target_kind": "session",
                "type": "current_session",
                "action": { "type": "prompt", "prompt": "check in" }
            },
            "misfire_policy": { "type": "skip" },
            "overlap_policy": "skip_if_running",
            "missing_target_policy": "mark_misfired",
            "planning_horizon_occurrences": 1,
            // The stored target is read out of the answer of an agent's
            // write, which answers a receipt otherwise.
            "answer": "full"
        });
        let raw = serde_json::value::RawValue::from_string(request.to_string())
            .expect("encode tool arguments");
        let outcome = dispatcher
            .dispatch(meerkat_core::ToolCallView {
                id: "sched-current-session-probe",
                name: "meerkat_schedule_create",
                args: raw.as_ref(),
            })
            .await
            .expect("current_session must keep resolving with the probe attached");
        let created: serde_json::Value =
            serde_json::from_str(&outcome.result.text_content()).expect("decode created schedule");
        assert_eq!(created["target"]["target_kind"].as_str(), Some("identity"));
        assert_eq!(
            created["target"]["identity"].as_str(),
            Some(mob_member_schedule_identity(&binding).as_str()),
            "the shortcut must persist the member's identity form"
        );
    }

    /// A mob member's own `current_session` schedule targets the member's
    /// identity form, which the scheduling docs show for member `agent-a` of
    /// mob `team`: `meerkat_schedule_list` lists the schedule by that whole
    /// identity, and not by the member's id, its role or its mob id.
    #[tokio::test]
    async fn a_members_own_schedule_is_listed_by_its_identity_form() {
        use meerkat_core::AgentToolDispatcher;

        async fn call(
            dispatcher: &dyn AgentToolDispatcher,
            name: &'static str,
            args: serde_json::Value,
        ) -> serde_json::Value {
            let raw = serde_json::value::RawValue::from_string(args.to_string())
                .expect("encode tool arguments");
            let outcome = dispatcher
                .dispatch(meerkat_core::ToolCallView {
                    id: "member-own-schedule",
                    name,
                    args: raw.as_ref(),
                })
                .await
                .expect("the tool call is answered");
            serde_json::from_str(&outcome.result.text_content()).expect("decode the reply")
        }

        fn listed(reply: &serde_json::Value) -> Vec<serde_json::Value> {
            reply["schedules"]
                .as_array()
                .map(|rows| rows.iter().map(|row| row["schedule_id"].clone()).collect())
                .unwrap_or_default()
        }

        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let binding = meerkat_core::MobMemberBinding {
            mob_id: "team".to_string(),
            role: "worker".to_string(),
            member: "agent-a".to_string(),
        };
        let identity = mob_member_schedule_identity(&binding);
        assert_eq!(
            identity,
            r#"mob_member:{"schema":"meerkat.schedule.mob_member_identity.v2","mob_id":"team","member":"agent-a"}"#,
            "the identity form the docs show"
        );
        let dispatcher = meerkat_schedule::CurrentSessionScheduleToolDispatcher::new_with_resolver(
            Arc::new(meerkat_schedule::ScheduleToolDispatcher::new(
                service.clone(),
            )),
            SessionId::new(),
            Arc::new(MobMemberCurrentSessionScheduleResolver::new(binding)),
        );

        let created = call(
            &dispatcher,
            "meerkat_schedule_create",
            serde_json::json!({
                "name": "self-followup",
                "trigger": {
                    "type": "once",
                    "due_at_utc": (chrono::Utc::now() + ChronoDuration::days(1)).to_rfc3339(),
                },
                "target": {
                    "target_kind": "session",
                    "type": "current_session",
                    "action": { "type": "prompt", "prompt": "check in" }
                },
                "misfire_policy": { "type": "skip" },
                "overlap_policy": "skip_if_running",
                "missing_target_policy": "mark_misfired",
                "planning_horizon_occurrences": 1
            }),
        )
        .await;
        let by_identity = call(
            &dispatcher,
            "meerkat_schedule_list",
            serde_json::json!({ "target_id": identity }),
        )
        .await;
        assert_eq!(
            listed(&by_identity),
            vec![created["schedule_id"].clone()],
            "{by_identity}"
        );
        for part in ["agent-a", "worker", "team"] {
            let reply = call(
                &dispatcher,
                "meerkat_schedule_list",
                serde_json::json!({ "target_id": part }),
            )
            .await;
            assert!(listed(&reply).is_empty(), "{part}: {reply}");
        }
    }

    /// The recognized-but-currently-absent member class stays creatable:
    /// absence at fire time is governed by `missing_target_policy`, and the
    /// member may exist by the first occurrence.
    #[tokio::test]
    async fn create_accepts_recognized_identity_target_with_currently_missing_member() {
        struct RecognizingMobHost;

        #[async_trait]
        impl SurfaceScheduleMobHost for RecognizingMobHost {
            async fn probe_mob_target(
                &self,
                _binding: &MobTargetBinding,
            ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
                Ok(TargetProbeOutcome::Missing { detail: None })
            }

            async fn deliver_mob_target(
                &self,
                _occurrence: &Occurrence,
                _identity: &ScheduleDeliveryIdentity,
                _binding: &MobTargetBinding,
            ) -> Result<DeliveryDispatch, ScheduleDomainError> {
                Err(ScheduleDomainError::Internal(
                    "delivery is out of scope for this test".to_string(),
                ))
            }

            async fn probe_identity_target(
                &self,
                _binding: &IdentityTargetBinding,
            ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
                Ok(Some(TargetProbeOutcome::Missing {
                    detail: Some("mob member not found: watcher".to_string()),
                }))
            }
        }

        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(PanicOnMaterializeHost {
            materialize_calls: Arc::new(AtomicUsize::new(0)),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(RecognizingMobHost);
        let _adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, mob_host);

        service
            .create(identity_create_request(
                r#"mob_member:{"schema":"meerkat.schedule.mob_member_identity.v2","mob_id":"ops","member":"watcher"}"#,
            ))
            .await
            .expect("a recognized identity form must keep creating even while the member is absent");
    }

    #[tokio::test]
    async fn create_keeps_accepting_session_targets_with_probe_attached() {
        let (service, _adapter) = probe_attached_service();
        service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("session-target".to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() + ChronoDuration::days(1),
                },
                target: materialize_on_demand_target(),
                misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                overlap_policy: meerkat_schedule::OverlapPolicy::SkipIfRunning,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("session targets are never probed at create");
    }

    #[tokio::test]
    async fn resolve_session_reuses_authoritative_bound_id_without_materializing_on_stale_snapshot()
    {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("layer-b-reuse".to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() - ChronoDuration::seconds(1),
                },
                target: materialize_on_demand_target(),
                misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                overlap_policy: meerkat_schedule::OverlapPolicy::AllowConcurrent,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::Skip,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("schedule create should plan one occurrence");

        let occurrence = service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list occurrences")
            .into_iter()
            .next()
            .expect("schedule should have planned one occurrence");

        // Keep the actual unbound dispatch snapshot while the bind commits.
        let stale = start_materializing_dispatch(&service, &occurrence).await;
        let bound_id = stale.materialized_session_id();
        service
            .bind_materialized_session_for_occurrence(&stale, &bound_id)
            .await
            .expect("bind should commit the materialized session id");

        let TargetBinding::Session(binding) = &stale.target_snapshot else {
            panic!("expected a session target binding");
        };
        assert!(
            binding.resolved_session_id().is_none(),
            "stale snapshot must start unbound to exercise the reuse guard"
        );

        let materialize_calls = Arc::new(AtomicUsize::new(0));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(PanicOnMaterializeHost {
            materialize_calls: Arc::clone(&materialize_calls),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, mob_host);

        let TargetBinding::Session(stale_binding) = &stale.target_snapshot else {
            panic!("expected a session target binding");
        };
        let delivery_identity = ScheduleDeliveryIdentity::for_occurrence(&stale);
        let SessionResolution::Resolved(resolved) = adapter
            .resolve_session(&stale, &delivery_identity, stale_binding)
            .await
            .expect("reuse guard should resolve without a delivery failure")
        else {
            panic!("expected the bound session");
        };

        assert_eq!(resolved.session_id, bound_id);
        assert_eq!(resolved.materialized_session_id, Some(bound_id));
        assert_eq!(
            materialize_calls.load(Ordering::SeqCst),
            0,
            "Layer B guard must reuse the bound id, never call materialize_session"
        );

        service.delete(&stale.schedule_id).await.unwrap();
        assert!(matches!(
            adapter
                .resolve_session(&stale, &delivery_identity, stale_binding)
                .await,
            Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
        ));
        assert_eq!(materialize_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn materialized_prompt_system_is_dispatched_at_turn_boundary_only() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let mut target = materialize_on_demand_target();
        let TargetBinding::Session(binding) = &mut target else {
            panic!("expected materialized session target");
        };
        let SessionTargetBinding::MaterializeOnDemandSession { create, action, .. } =
            binding.as_mut()
        else {
            panic!("expected materialized session target");
        };
        create.system_prompt = Some("materialization config".to_string());
        let ScheduledSessionAction::Prompt { system_prompt, .. } = action else {
            panic!("expected prompt action");
        };
        *system_prompt = Some("ordinary scheduled system".to_string());

        let schedule = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("scheduled-system-boundary".to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() - ChronoDuration::seconds(1),
                },
                target,
                misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                overlap_policy: meerkat_schedule::OverlapPolicy::AllowConcurrent,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::Skip,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("schedule create");
        let occurrence = service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list occurrences")
            .into_iter()
            .next()
            .expect("planned occurrence");
        let occurrence = start_materializing_dispatch(&service, &occurrence).await;
        let materialized_config_prompt = Arc::new(Mutex::new(None));
        let dispatched_turn_prompt = Arc::new(Mutex::new(None));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> =
            Arc::new(RecordingMaterializeHost {
                materialized_config_prompt: Arc::clone(&materialized_config_prompt),
                dispatched_turn_prompt: Arc::clone(&dispatched_turn_prompt),
            });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = SharedScheduleTargetAdapter::new(service, session_host, mob_host);
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);

        let dispatch = adapter
            .deliver_occurrence(&occurrence, &identity)
            .await
            .expect("delivery dispatch");
        dispatch.completion.await.expect("delivery completion");

        assert_eq!(
            materialized_config_prompt
                .lock()
                .expect("materialized prompt lock")
                .as_deref(),
            Some("materialization config")
        );
        assert_eq!(
            dispatched_turn_prompt
                .lock()
                .expect("dispatch prompt lock")
                .as_deref(),
            Some("ordinary scheduled system")
        );
    }

    /// What one scheduled prompt delivery hands the session host: the
    /// authored prompt and the host's request-only context for the turn.
    struct RecordingWakeHost {
        deliveries: Arc<Mutex<Vec<(String, Option<String>)>>>,
        /// The sessions the adapter asked this host to make live, in order.
        made_live: Arc<Mutex<Vec<SessionId>>>,
        /// Whether this host refuses to make a session live.
        refuses_to_make_live: bool,
    }

    #[async_trait]
    impl SurfaceScheduleSessionHost for RecordingWakeHost {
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
            Ok(occurrence.materialized_session_id())
        }

        async fn deliver_prompt(
            &self,
            _session_id: &SessionId,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            dispatch: ScheduledPromptDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            let prompt = match dispatch.prompt {
                ContentInput::Text(text) => text,
                ContentInput::Blocks(_) => panic!("the scheduled prompt of this row is text"),
            };
            self.deliveries.lock().expect("deliveries lock").push((
                prompt,
                dispatch
                    .transient_turn_context
                    .map(|context| context.as_str().to_string()),
            ));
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

        async fn make_wake_target_live(
            &self,
            session_id: &SessionId,
        ) -> Result<(), ScheduleDomainError> {
            self.made_live
                .lock()
                .expect("made live lock")
                .push(session_id.clone());
            if self.refuses_to_make_live {
                return Err(ScheduleDomainError::Internal(
                    "this host makes no session live".to_string(),
                ));
            }
            Ok(())
        }
    }

    /// A fired occurrence tells the turn which trigger woke it: the schedule,
    /// the revision the occurrence was planned under, its ordinal and its due
    /// time. The host says it, from the occurrence's own typed fields, in the
    /// turn's request-only context; the authored prompt stays as written, so
    /// an agent never has to put an id into its own schedule text to tell two
    /// wakes apart.
    #[tokio::test]
    async fn a_fired_occurrence_tells_the_turn_its_schedule_revision_ordinal_and_due_time() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let created = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("wake-names-its-trigger".to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Interval(
                    meerkat_schedule::IntervalTriggerSpec {
                        start_at_utc: chrono::Utc::now(),
                        every_seconds: 60,
                        end_at_utc: None,
                    },
                ),
                target: materialize_on_demand_target(),
                misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                overlap_policy: meerkat_schedule::OverlapPolicy::AllowConcurrent,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::Skip,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(2),
            })
            .await
            .expect("schedule create");
        // A redefinition, so the occurrences that fire belong to a later
        // revision than the first and the row cannot pass on a constant.
        let redefined = service
            .update(
                &created.schedule_id,
                UpdateScheduleRequest {
                    expected_revision: Some(created.revision),
                    trigger: Some(meerkat_schedule::TriggerSpec::Interval(
                        meerkat_schedule::IntervalTriggerSpec {
                            start_at_utc: chrono::Utc::now(),
                            every_seconds: 120,
                            end_at_utc: None,
                        },
                    )),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("schedule update");
        assert_ne!(
            redefined.revision, created.revision,
            "the redefinition is a new revision"
        );
        let mut current: Vec<Occurrence> = service
            .list_occurrences(&created.schedule_id)
            .await
            .expect("list occurrences")
            .into_iter()
            .filter(|occurrence| occurrence.schedule_revision == redefined.revision)
            .collect();
        current.sort_by_key(|occurrence| occurrence.due_at_utc);
        assert_eq!(
            current.len(),
            2,
            "the redefinition planned its own two occurrences"
        );
        let occurrence = start_materializing_dispatch(&service, &current[1]).await;

        let deliveries = Arc::new(Mutex::new(Vec::new()));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(RecordingWakeHost {
            deliveries: Arc::clone(&deliveries),
            made_live: Arc::default(),
            refuses_to_make_live: false,
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = SharedScheduleTargetAdapter::new(service, session_host, mob_host);
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let dispatch = adapter
            .deliver_occurrence(&occurrence, &identity)
            .await
            .expect("delivery dispatch");
        dispatch.completion.await.expect("delivery completion");

        let deliveries = deliveries.lock().expect("deliveries lock").clone();
        assert_eq!(deliveries.len(), 1, "one occurrence is one delivery");
        let (prompt, turn_context) = &deliveries[0];
        assert_eq!(
            prompt, "scheduled prompt",
            "the authored prompt is delivered as written"
        );
        let turn_context = turn_context
            .as_deref()
            .expect("a fired occurrence carries the host's wake facts in the turn's context");
        // The wake facts are one JSON object after a short label, written from
        // the occurrence's typed fields in the form the schedule tools print
        // them, so an agent can match a wake against what it reads there.
        let facts_start = turn_context
            .find('{')
            .expect("the wake context holds its facts as one JSON object");
        let facts: serde_json::Value = serde_json::from_str(&turn_context[facts_start..])
            .expect("the wake facts are one JSON object to the end of the context");
        assert_eq!(
            facts,
            serde_json::json!({
                "schedule_id": occurrence.schedule_id,
                "schedule_revision": occurrence.schedule_revision,
                "occurrence_id": occurrence.occurrence_id,
                "occurrence_ordinal": occurrence.occurrence_ordinal,
                "due_at_utc": occurrence.due_at_utc,
            }),
            "the wake names its schedule, revision, occurrence, ordinal and due time: \
             {turn_context}"
        );
    }

    /// The label that opens the line of one reference a wake read, in the
    /// turn's request-only context.
    const READ_AT_WAKE_LABEL: &str = "Read at wake: ";

    /// The wake reader of these rows: it answers each work item from a map
    /// the row changes, as missing when the map holds none, and records
    /// every read it was asked for.
    struct MapWakeReader {
        items: Arc<Mutex<BTreeMap<String, String>>>,
        reads: Arc<Mutex<Vec<(SessionId, String)>>>,
    }

    #[async_trait]
    impl meerkat_schedule::ScheduleWakeReader for MapWakeReader {
        async fn read_work_item(
            &self,
            target: &SessionId,
            id: &str,
        ) -> meerkat_schedule::ScheduleWakeRead {
            self.reads
                .lock()
                .expect("reads lock")
                .push((target.clone(), id.to_string()));
            match self.items.lock().expect("items lock").get(id) {
                Some(text) => meerkat_schedule::ScheduleWakeRead::Current { text: text.clone() },
                None => meerkat_schedule::ScheduleWakeRead::Missing,
            }
        }
    }

    /// What a row of the wake reads holds: the schedule service, the map
    /// its reader answers from, the reads the reader was asked for and the
    /// deliveries the session host took.
    struct WakeReadRow {
        service: ScheduleService,
        items: Arc<Mutex<BTreeMap<String, String>>>,
        reads: Arc<Mutex<Vec<(SessionId, String)>>>,
        deliveries: Arc<Mutex<Vec<(String, Option<String>)>>>,
        made_live: Arc<Mutex<Vec<SessionId>>>,
        adapter: SharedScheduleTargetAdapter,
    }

    impl WakeReadRow {
        fn new() -> Self {
            Self::composed(true)
        }

        /// The row over a host that attached no wake reader.
        fn without_a_reader() -> Self {
            Self::composed(false)
        }

        /// The row over a session host that refuses to make a session
        /// live, with a reader.
        fn refusing_to_make_live() -> Self {
            Self::composed_with(
                Arc::new(NoopScheduleMobHost::new(
                    "mob targets unsupported in this test",
                )),
                true,
                true,
            )
        }

        fn composed(with_a_reader: bool) -> Self {
            Self::composed_over(
                Arc::new(NoopScheduleMobHost::new(
                    "mob targets unsupported in this test",
                )),
                with_a_reader,
            )
        }

        /// The row over `mob_host`, with a reader.
        fn over_mob_host(mob_host: Arc<dyn SurfaceScheduleMobHost>) -> Self {
            Self::composed_over(mob_host, true)
        }

        fn composed_over(mob_host: Arc<dyn SurfaceScheduleMobHost>, with_a_reader: bool) -> Self {
            Self::composed_with(mob_host, with_a_reader, false)
        }

        fn composed_with(
            mob_host: Arc<dyn SurfaceScheduleMobHost>,
            with_a_reader: bool,
            refuses_to_make_live: bool,
        ) -> Self {
            let store =
                Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
            let service = ScheduleService::new(store);
            let items = Arc::new(Mutex::new(BTreeMap::new()));
            let reads = Arc::new(Mutex::new(Vec::new()));
            let deliveries = Arc::new(Mutex::new(Vec::new()));
            let made_live = Arc::new(Mutex::new(Vec::new()));
            let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(RecordingWakeHost {
                deliveries: Arc::clone(&deliveries),
                made_live: Arc::clone(&made_live),
                refuses_to_make_live,
            });
            let adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, mob_host);
            let adapter = if with_a_reader {
                adapter.with_wake_reader(Arc::new(MapWakeReader {
                    items: Arc::clone(&items),
                    reads: Arc::clone(&reads),
                }))
            } else {
                adapter
            };
            Self {
                service,
                items,
                reads,
                deliveries,
                made_live,
                adapter,
            }
        }

        /// The sessions the adapter asked the session host to make live.
        fn made_live(&self) -> Vec<SessionId> {
            self.made_live.lock().expect("made live lock").clone()
        }

        fn set_item(&self, id: &str, text: &str) {
            self.items
                .lock()
                .expect("items lock")
                .insert(id.to_string(), text.to_string());
        }

        /// Create a schedule whose wakes read `references`, with its two
        /// first occurrences planned by the create.
        async fn create(
            &self,
            references: Vec<meerkat_schedule::ScheduleWakeReference>,
        ) -> meerkat_schedule::Schedule {
            self.service
                .create_with_options(
                    meerkat_schedule::CreateScheduleRequest {
                        name: Some("wake-reads-the-current-item".to_string()),
                        description: None,
                        trigger: meerkat_schedule::TriggerSpec::Interval(
                            meerkat_schedule::IntervalTriggerSpec {
                                start_at_utc: chrono::Utc::now(),
                                every_seconds: 60,
                                end_at_utc: None,
                            },
                        ),
                        target: materialize_on_demand_target(),
                        misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                        overlap_policy: meerkat_schedule::OverlapPolicy::AllowConcurrent,
                        missing_target_policy: meerkat_schedule::MissingTargetPolicy::Skip,
                        labels: BTreeMap::new(),
                        planning_horizon_days: Some(1),
                        planning_horizon_occurrences: Some(2),
                    },
                    &meerkat_schedule::ScheduleDefinitionOptions::default()
                        .with_read_at_wake(references),
                )
                .await
                .expect("schedule create")
        }

        /// The occurrence of `schedule` that is due first, as the store
        /// holds it now.
        async fn first_occurrence(&self, schedule: &meerkat_schedule::Schedule) -> Occurrence {
            let mut occurrences = self
                .service
                .list_occurrences(&schedule.schedule_id)
                .await
                .expect("list occurrences");
            occurrences.sort_by_key(|occurrence| occurrence.due_at_utc);
            occurrences
                .into_iter()
                .next()
                .expect("the create planned an occurrence")
        }

        /// Deliver `occurrence` and answer the one delivery the session
        /// host took: the authored prompt and the turn's request-only
        /// context.
        async fn deliver(&self, occurrence: &Occurrence) -> (String, String) {
            let dispatching;
            let occurrence = if matches!(&occurrence.target_snapshot, TargetBinding::Session(_)) {
                dispatching = start_materializing_dispatch(&self.service, occurrence).await;
                &dispatching
            } else {
                occurrence
            };
            let identity = ScheduleDeliveryIdentity::for_occurrence(occurrence);
            let dispatch = self
                .adapter
                .deliver_occurrence(occurrence, &identity)
                .await
                .expect("delivery dispatch");
            dispatch.completion.await.expect("delivery completion");
            let mut deliveries = self.deliveries.lock().expect("deliveries lock").clone();
            assert_eq!(deliveries.len(), 1, "one occurrence is one delivery");
            let (prompt, turn_context) = deliveries.remove(0);
            (
                prompt,
                turn_context.expect("a fired occurrence carries the host's context for the turn"),
            )
        }

        fn reads(&self) -> Vec<(SessionId, String)> {
            self.reads.lock().expect("reads lock").clone()
        }
    }

    /// A mob host of the wake rows. It owns every identity and every mob
    /// target. `carries` says whether it takes the wake (the provided
    /// method) or only makes the released deliveries; `member_session` is
    /// the session of the member its delivery resolves, where it can name
    /// one; `resolves_only` leaves the delivery to the session host after
    /// naming that session.
    struct WakeRowMobHost {
        carries: bool,
        resolves_only: bool,
        member_session: Option<SessionId>,
        /// What the wake answered each time this host asked it.
        carried: Arc<Mutex<Vec<String>>>,
        /// Whether the wake said it reads a work item on this host, each
        /// time this host asked before it asked for the context.
        asked: Arc<Mutex<Vec<bool>>>,
        /// The released deliveries this host was asked for, by kind.
        released: Arc<Mutex<Vec<&'static str>>>,
    }

    impl WakeRowMobHost {
        fn new(carries: bool, member_session: Option<SessionId>) -> Arc<Self> {
            Arc::new(Self {
                carries,
                resolves_only: false,
                member_session,
                carried: Arc::new(Mutex::new(Vec::new())),
                asked: Arc::new(Mutex::new(Vec::new())),
                released: Arc::new(Mutex::new(Vec::new())),
            })
        }

        /// A host like the mob crate's member host: it names the member's
        /// session and leaves the delivery to the session host.
        fn resolving_only(member_session: SessionId) -> Arc<Self> {
            Arc::new(Self {
                carries: false,
                resolves_only: true,
                member_session: Some(member_session),
                carried: Arc::new(Mutex::new(Vec::new())),
                asked: Arc::new(Mutex::new(Vec::new())),
                released: Arc::new(Mutex::new(Vec::new())),
            })
        }

        fn carried(&self) -> Vec<String> {
            self.carried.lock().expect("carried lock").clone()
        }

        fn asked(&self) -> Vec<bool> {
            self.asked.lock().expect("asked lock").clone()
        }

        fn released(&self) -> Vec<&'static str> {
            self.released.lock().expect("released lock").clone()
        }
    }

    /// The same host without the provided method: what a mob host written
    /// against the released trait is.
    struct ReleasedOnlyMobHost(Arc<WakeRowMobHost>);

    #[async_trait]
    impl SurfaceScheduleMobHost for ReleasedOnlyMobHost {
        async fn probe_mob_target(
            &self,
            binding: &MobTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            self.0.probe_mob_target(binding).await
        }

        async fn deliver_mob_target(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            binding: &MobTargetBinding,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.0
                .deliver_mob_target(occurrence, identity, binding)
                .await
        }

        async fn deliver_identity_target(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            binding: &IdentityTargetBinding,
        ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
            self.0
                .deliver_identity_target(occurrence, identity, binding)
                .await
        }
    }

    #[async_trait]
    impl SurfaceScheduleMobHost for WakeRowMobHost {
        async fn probe_mob_target(
            &self,
            _binding: &MobTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            Ok(TargetProbeOutcome::Ready)
        }

        async fn deliver_mob_target(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            _binding: &MobTargetBinding,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.released.lock().expect("released lock").push("mob");
            Ok(immediate_completed_dispatch(
                occurrence,
                Some(identity.correlation_id.clone()),
            ))
        }

        async fn resolve_identity_target(
            &self,
            _binding: &IdentityTargetBinding,
        ) -> Result<Option<SessionId>, ScheduleDomainError> {
            Ok(self.member_session.clone())
        }

        async fn deliver_identity_target(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            _binding: &IdentityTargetBinding,
        ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
            if self.resolves_only {
                return Ok(None);
            }
            self.released
                .lock()
                .expect("released lock")
                .push("identity");
            Ok(Some(immediate_completed_dispatch(
                occurrence,
                Some(identity.correlation_id.clone()),
            )))
        }

        async fn deliver_owned_occurrence_with_wake(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
            wake: &ScheduledWake<'_>,
        ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
            if !self.carries {
                // The trait's own default, spelled here because this one
                // fixture stands for both kinds of host.
                return match &occurrence.target_snapshot {
                    TargetBinding::Mob(binding) => self
                        .deliver_mob_target(occurrence, identity, binding)
                        .await
                        .map(Some),
                    TargetBinding::Identity(binding) => {
                        self.deliver_identity_target(occurrence, identity, binding)
                            .await
                    }
                    _ => Ok(None),
                };
            }
            let reads_a_work_item = wake.reads_a_work_item().await;
            self.asked
                .lock()
                .expect("asked lock")
                .push(reads_a_work_item);
            let context = wake.turn_context(self.member_session.as_ref()).await?;
            self.carried
                .lock()
                .expect("carried lock")
                .push(context.as_str().to_string());
            Ok(Some(immediate_completed_dispatch(
                occurrence,
                Some(identity.correlation_id.clone()),
            )))
        }
    }

    /// `occurrence` as one that names a mob member by its stable identity.
    fn for_a_member_identity(mut occurrence: Occurrence) -> Occurrence {
        occurrence.target_snapshot = TargetBinding::identity(IdentityTargetBinding::resumable(
            "mob_member:ops:reviewer",
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::Text("scheduled prompt".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        ));
        occurrence
    }

    /// `occurrence` as one that names a mob member by a mob target.
    fn for_a_mob_member(mut occurrence: Occurrence) -> Occurrence {
        occurrence.target_snapshot = TargetBinding::Mob(Box::new(MobTargetBinding::Member {
            mob_id: "ops".to_string(),
            member_id: "reviewer".to_string(),
            action: meerkat_schedule::ScheduledMobAction::Send {
                content: ContentInput::Text("scheduled prompt".to_string()),
                render_metadata: None,
            },
        }));
        occurrence
    }

    /// Deliver `occurrence` through the row's adapter to its end.
    async fn deliver_to_its_end(row: &WakeReadRow, occurrence: &Occurrence) {
        let identity = ScheduleDeliveryIdentity::for_occurrence(occurrence);
        let dispatch = row
            .adapter
            .deliver_occurrence(occurrence, &identity)
            .await
            .expect("delivery dispatch");
        dispatch.completion.await.expect("delivery completion");
    }

    /// A mob host that delivers a member's wake itself carries what the one
    /// writer composed: for a member named by its identity and for one
    /// named by a mob target, the host is handed the wake, and the context
    /// the wake answers is the wake's own line and the schedule's work
    /// item as it is now, read as the session of the member the host
    /// resolved and never as another. The session host delivers nothing.
    #[tokio::test]
    async fn a_mob_host_that_delivers_a_member_itself_carries_the_wake_the_one_writer_composed() {
        for name_the_member in [for_a_member_identity, for_a_mob_member] {
            let member_session = SessionId::new();
            let mob_host = WakeRowMobHost::new(true, Some(member_session.clone()));
            let row = WakeReadRow::over_mob_host(mob_host.clone());
            row.set_item("item-1", "status: as the member reads it at the wake");
            let schedule = row
                .create(vec![meerkat_schedule::ScheduleWakeReference::work_item(
                    "item-1",
                )])
                .await;
            let occurrence = name_the_member(row.first_occurrence(&schedule).await);

            deliver_to_its_end(&row, &occurrence).await;

            let carried = mob_host.carried();
            assert_eq!(
                carried.len(),
                1,
                "the mob host is handed the wake once: released {:?}",
                mob_host.released()
            );
            let turn_context = &carried[0];
            let wake_line = turn_context.lines().next().expect("the wake's own line");
            let facts_start = wake_line
                .find('{')
                .expect("the wake's line holds its facts as one JSON object");
            let wake_facts: serde_json::Value = serde_json::from_str(&wake_line[facts_start..])
                .expect("the wake facts are one JSON object to the end of the first line");
            assert_eq!(
                wake_facts["occurrence_id"],
                serde_json::json!(occurrence.occurrence_id),
                "{turn_context}"
            );
            let sections = read_at_wake_sections(turn_context);
            assert_eq!(sections.len(), 1, "{turn_context}");
            assert_eq!(sections[0].0["outcome"], "current", "{turn_context}");
            assert_eq!(sections[0].1, "status: as the member reads it at the wake");
            assert_eq!(
                row.reads(),
                vec![(member_session, "item-1".to_string())],
                "the item is read once, as the member the delivery resolves"
            );
            assert!(
                mob_host.released().is_empty(),
                "the released delivery is not made beside it"
            );
            assert!(
                row.deliveries.lock().expect("deliveries lock").is_empty(),
                "the session host delivers nothing"
            );
        }
    }

    /// A wake answers its mob host whether it reads a work item on this
    /// host: yes where its schedule refers to one and the host has a
    /// reader, no for a schedule that names only a file or nothing, and no
    /// on a host without a reader. The context it then answers is the one
    /// the same schedule read composes.
    #[tokio::test]
    async fn a_wake_answers_whether_it_reads_a_work_item_on_this_host() {
        let work_item = || meerkat_schedule::ScheduleWakeReference::work_item("item-1");
        let file = || meerkat_schedule::ScheduleWakeReference::file("notes/today.md");
        for (with_a_reader, references, reads) in [
            (true, vec![work_item()], true),
            (true, vec![file(), work_item()], true),
            (true, vec![file()], false),
            (true, Vec::new(), false),
            (false, vec![work_item()], false),
        ] {
            let mob_host = WakeRowMobHost::new(true, Some(SessionId::new()));
            let row = WakeReadRow::composed_over(mob_host.clone(), with_a_reader);
            row.set_item("item-1", "status: as it is at the wake");
            let schedule = row.create(references.clone()).await;
            let occurrence = for_a_mob_member(row.first_occurrence(&schedule).await);

            deliver_to_its_end(&row, &occurrence).await;

            assert_eq!(
                mob_host.asked(),
                vec![reads],
                "a reader attached: {with_a_reader}; references: {references:?}"
            );
            let carried = mob_host.carried();
            assert_eq!(carried.len(), 1, "the host is handed the wake once");
            assert_eq!(
                read_at_wake_sections(&carried[0]).len(),
                references.len(),
                "one section for each reference: {}",
                carried[0]
            );
        }
    }

    /// A mob host that cannot name the member's session still carries the
    /// wake's own line; nothing is read for it, and each work item answers
    /// as unavailable.
    #[tokio::test]
    async fn a_wake_with_no_session_to_read_as_names_its_items_and_reads_none() {
        let mob_host = WakeRowMobHost::new(true, None);
        let row = WakeReadRow::over_mob_host(mob_host.clone());
        row.set_item("item-1", "status: nobody may read this for the wake");
        let schedule = row
            .create(vec![meerkat_schedule::ScheduleWakeReference::work_item(
                "item-1",
            )])
            .await;
        let occurrence = for_a_member_identity(row.first_occurrence(&schedule).await);

        deliver_to_its_end(&row, &occurrence).await;

        let carried = mob_host.carried();
        assert_eq!(carried.len(), 1, "the mob host is handed the wake once");
        let sections = read_at_wake_sections(&carried[0]);
        assert_eq!(sections.len(), 1, "{}", carried[0]);
        assert_eq!(sections[0].0["id"], "item-1", "{}", carried[0]);
        assert_eq!(sections[0].0["outcome"], "unavailable", "{}", carried[0]);
        assert!(
            !carried[0].contains("nobody may read this"),
            "nothing of the item reaches the turn: {}",
            carried[0]
        );
        assert!(row.reads().is_empty(), "the reader is not asked");
    }

    /// A mob host written against the released trait gets the released
    /// delivery, for an identity and for a mob target: the wake's context
    /// is not carried and nothing is read for it.
    #[tokio::test]
    async fn a_mob_host_without_the_wake_method_gets_the_released_delivery() {
        for (name_the_member, kind) in [
            (
                for_a_member_identity as fn(Occurrence) -> Occurrence,
                "identity",
            ),
            (for_a_mob_member, "mob"),
        ] {
            let inner = WakeRowMobHost::new(false, Some(SessionId::new()));
            let row = WakeReadRow::over_mob_host(Arc::new(ReleasedOnlyMobHost(inner.clone())));
            row.set_item("item-1", "status: not read");
            let schedule = row
                .create(vec![meerkat_schedule::ScheduleWakeReference::work_item(
                    "item-1",
                )])
                .await;
            let occurrence = name_the_member(row.first_occurrence(&schedule).await);

            deliver_to_its_end(&row, &occurrence).await;

            assert_eq!(
                inner.released(),
                vec![kind],
                "the released delivery is made"
            );
            assert!(inner.carried().is_empty());
            assert!(
                row.reads().is_empty(),
                "nothing is read for a wake nobody carries"
            );
        }
    }

    /// A mob host that names the member's session and leaves the delivery
    /// to the session host (the mob crate's member host) gets the wake
    /// from the one writer already: the session delivery carries the
    /// wake's line and the schedule's work item, read as the member's
    /// session.
    #[tokio::test]
    async fn a_member_left_to_the_session_delivery_gets_the_wake_read_as_its_own_session() {
        let member_session = SessionId::new();
        let mob_host = WakeRowMobHost::resolving_only(member_session.clone());
        let row = WakeReadRow::over_mob_host(mob_host.clone());
        row.set_item("item-1", "status: as the member reads it at the wake");
        let schedule = row
            .create(vec![meerkat_schedule::ScheduleWakeReference::work_item(
                "item-1",
            )])
            .await;
        let occurrence = for_a_member_identity(row.first_occurrence(&schedule).await);

        let (prompt, turn_context) = row.deliver(&occurrence).await;

        assert_eq!(prompt, "scheduled prompt");
        let sections = read_at_wake_sections(&turn_context);
        assert_eq!(sections.len(), 1, "{turn_context}");
        assert_eq!(sections[0].0["outcome"], "current", "{turn_context}");
        assert_eq!(sections[0].1, "status: as the member reads it at the wake");
        assert_eq!(
            row.reads(),
            vec![(member_session, "item-1".to_string())],
            "the item is read once, as the member's session"
        );
        assert!(mob_host.carried().is_empty() && mob_host.released().is_empty());
    }

    /// The sections a wake wrote after its own line: for each reference the
    /// typed facts of its header line and the text that follows it up to
    /// the next header.
    fn read_at_wake_sections(turn_context: &str) -> Vec<(serde_json::Value, String)> {
        let mut sections: Vec<(serde_json::Value, Vec<&str>)> = Vec::new();
        for line in turn_context.lines().skip(1) {
            match line.strip_prefix(READ_AT_WAKE_LABEL) {
                Some(facts) => sections.push((
                    serde_json::from_str(facts)
                        .expect("a reference's header holds its facts as one JSON object"),
                    Vec::new(),
                )),
                None => {
                    if let Some((_, body)) = sections.last_mut() {
                        body.push(line);
                    }
                }
            }
        }
        sections
            .into_iter()
            .map(|(facts, body)| (facts, body.join("\n")))
            .collect()
    }

    /// A wake reads the work item its schedule refers to as the item is
    /// when the wake is delivered, not as it was when the occurrence was
    /// planned: the turn's request-only context holds the changed text
    /// after the wake's own line, the reader was asked once and as the
    /// session the wake is delivered to, and the authored prompt stays as
    /// written.
    #[tokio::test]
    async fn a_wake_reads_the_work_item_as_it_is_when_the_wake_is_delivered() {
        let row = WakeReadRow::new();
        row.set_item(
            "item-1",
            "status: as it was when the occurrence was planned",
        );
        let schedule = row
            .create(vec![meerkat_schedule::ScheduleWakeReference::work_item(
                "item-1",
            )])
            .await;
        assert_eq!(
            schedule.read_at_wake(),
            [meerkat_schedule::ScheduleWakeReference::work_item("item-1")],
            "the schedule holds the reference it was created with"
        );
        let occurrence = row.first_occurrence(&schedule).await;
        assert!(
            row.reads().is_empty(),
            "nothing is read when an occurrence is planned"
        );
        // The item changes between the planning and the wake.
        row.set_item("item-1", "status: changed after the occurrence was planned");

        let (prompt, turn_context) = row.deliver(&occurrence).await;

        assert_eq!(
            prompt, "scheduled prompt",
            "the authored prompt is delivered as written"
        );
        let wake_line = turn_context.lines().next().expect("the wake's own line");
        let facts_start = wake_line
            .find('{')
            .expect("the wake's line holds its facts as one JSON object");
        let wake_facts: serde_json::Value = serde_json::from_str(&wake_line[facts_start..])
            .expect("the wake facts are one JSON object to the end of the first line");
        assert_eq!(
            wake_facts["occurrence_id"],
            serde_json::json!(occurrence.occurrence_id),
            "the first line is still the wake's own facts: {turn_context}"
        );
        let sections = read_at_wake_sections(&turn_context);
        assert_eq!(
            sections.len(),
            1,
            "the wake wrote one section for its one reference: {turn_context}"
        );
        let (facts, body) = &sections[0];
        assert_eq!(facts["kind"], "work_item", "{turn_context}");
        assert_eq!(facts["id"], "item-1", "{turn_context}");
        assert_eq!(facts["outcome"], "current", "{turn_context}");
        assert_eq!(
            body, "status: changed after the occurrence was planned",
            "the turn reads the item as it is at the wake: {turn_context}"
        );
        assert!(
            !turn_context.contains("as it was when the occurrence was planned"),
            "nothing of the item as it was at planning reaches the turn: {turn_context}"
        );
        assert_eq!(
            row.reads(),
            vec![(occurrence.materialized_session_id(), "item-1".to_string())],
            "the item was read once, as the session the wake is delivered to"
        );
    }

    /// Before the adapter reads a work item for the session its own
    /// delivery is about to be made to, it asks the session host to make
    /// that session live, once for the wake and before the read: the stock
    /// reader reads as the target, by the tools its live session holds. A
    /// wake that names no work item, and a wake on a host that attached no
    /// reader, asks for nothing.
    #[tokio::test]
    async fn the_target_of_a_wake_is_made_live_before_its_work_items_are_read() {
        let row = WakeReadRow::new();
        row.set_item("item-1", "the first item");
        row.set_item("item-2", "the second item");
        let schedule = row
            .create(vec![
                meerkat_schedule::ScheduleWakeReference::work_item("item-1"),
                meerkat_schedule::ScheduleWakeReference::work_item("item-2"),
            ])
            .await;
        let occurrence = row.first_occurrence(&schedule).await;
        let (_prompt, turn_context) = row.deliver(&occurrence).await;
        let target = occurrence.materialized_session_id();
        assert_eq!(
            row.made_live(),
            vec![target.clone()],
            "the delivery's target is made live once for the wake: {turn_context}"
        );
        assert_eq!(
            row.reads(),
            vec![
                (target.clone(), "item-1".to_string()),
                (target, "item-2".to_string())
            ],
            "both items are read as that session"
        );

        let files_only = WakeReadRow::new();
        let schedule = files_only
            .create(vec![meerkat_schedule::ScheduleWakeReference::file(
                "notes/today.md",
            )])
            .await;
        let occurrence = files_only.first_occurrence(&schedule).await;
        files_only.deliver(&occurrence).await;
        assert!(
            files_only.made_live().is_empty(),
            "a wake that names no work item asks for nothing"
        );

        let no_reader = WakeReadRow::without_a_reader();
        let schedule = no_reader
            .create(vec![meerkat_schedule::ScheduleWakeReference::work_item(
                "item-1",
            )])
            .await;
        let occurrence = no_reader.first_occurrence(&schedule).await;
        no_reader.deliver(&occurrence).await;
        assert!(
            no_reader.made_live().is_empty(),
            "a host with no reader reads nothing, so it asks for nothing"
        );
    }

    /// A session host's refusal to make the target live fails no wake: the
    /// delivery is made, the wake's own line is written, and the item
    /// answers as the reader answers it for that target.
    #[tokio::test]
    async fn a_refusal_to_make_the_target_live_fails_no_wake() {
        let row = WakeReadRow::refusing_to_make_live();
        row.set_item("item-1", "the item as the reader answers it");
        let schedule = row
            .create(vec![meerkat_schedule::ScheduleWakeReference::work_item(
                "item-1",
            )])
            .await;
        let occurrence = row.first_occurrence(&schedule).await;

        let (prompt, turn_context) = row.deliver(&occurrence).await;

        assert_eq!(prompt, "scheduled prompt", "the wake is delivered");
        assert_eq!(
            row.made_live(),
            vec![occurrence.materialized_session_id()],
            "the host was asked and refused"
        );
        let sections = read_at_wake_sections(&turn_context);
        assert_eq!(sections.len(), 1, "{turn_context}");
        assert_eq!(sections[0].0["id"], "item-1", "{turn_context}");
        assert_eq!(
            row.reads(),
            vec![(occurrence.materialized_session_id(), "item-1".to_string())],
            "the reader is still asked, and answers as it does for that target"
        );
    }

    /// The references a wake reads are the schedule's as it is when the
    /// wake is delivered. A change of them is no redefinition (the revision
    /// stays and the occurrence planned before it stands), and that
    /// occurrence's wake reads the new list, not the one the schedule held
    /// when the occurrence was planned.
    #[tokio::test]
    async fn a_wake_reads_the_references_the_schedule_holds_when_it_is_delivered() {
        let row = WakeReadRow::new();
        row.set_item("item-1", "the item the schedule first referred to");
        row.set_item("item-2", "the item the schedule refers to now");
        let schedule = row
            .create(vec![meerkat_schedule::ScheduleWakeReference::work_item(
                "item-1",
            )])
            .await;
        let occurrence = row.first_occurrence(&schedule).await;

        let updated = row
            .service
            .update_with_options(
                &schedule.schedule_id,
                UpdateScheduleRequest::default(),
                &meerkat_schedule::ScheduleDefinitionOptions::default().with_read_at_wake(vec![
                    meerkat_schedule::ScheduleWakeReference::work_item("item-2"),
                ]),
            )
            .await
            .expect("schedule update");
        assert_eq!(
            updated.revision, schedule.revision,
            "a change of the references is no redefinition"
        );
        assert_eq!(
            updated.read_at_wake(),
            [meerkat_schedule::ScheduleWakeReference::work_item("item-2")],
            "the named list replaced the schedule's references"
        );
        let standing = row.first_occurrence(&updated).await;
        assert_eq!(
            (standing.occurrence_id.clone(), standing.phase),
            (occurrence.occurrence_id.clone(), occurrence.phase),
            "the occurrence planned before the change stands as it was"
        );
        // An update that names no list keeps the one the schedule has.
        let renamed = row
            .service
            .update(
                &schedule.schedule_id,
                UpdateScheduleRequest {
                    name: Some("renamed".to_string()),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("schedule rename");
        assert_eq!(
            renamed.read_at_wake(),
            updated.read_at_wake(),
            "an update that names no list keeps the schedule's references"
        );

        let (_, turn_context) = row.deliver(&occurrence).await;

        let sections = read_at_wake_sections(&turn_context);
        assert_eq!(
            sections.len(),
            1,
            "the wake wrote one section, for the one reference the schedule holds now: \
             {turn_context}"
        );
        let (facts, body) = &sections[0];
        assert_eq!(facts["id"], "item-2", "{turn_context}");
        assert_eq!(facts["outcome"], "current", "{turn_context}");
        assert_eq!(
            body, "the item the schedule refers to now",
            "{turn_context}"
        );
        assert_eq!(
            row.reads(),
            vec![(occurrence.materialized_session_id(), "item-2".to_string())],
            "only the reference the schedule holds at the wake was read"
        );
    }

    /// One item that cannot be read costs only itself: the wake fires, the
    /// missing item says so in its own section and holds no text, and the
    /// other item is whole. The references are answered in the order the
    /// schedule holds them.
    #[tokio::test]
    async fn a_missing_item_among_two_leaves_the_other_whole_and_the_wake_fires() {
        let row = WakeReadRow::new();
        row.set_item("item-kept", "the item that is still there");
        let schedule = row
            .create(vec![
                meerkat_schedule::ScheduleWakeReference::work_item("item-gone"),
                meerkat_schedule::ScheduleWakeReference::work_item("item-kept"),
            ])
            .await;
        let occurrence = row.first_occurrence(&schedule).await;

        let (prompt, turn_context) = row.deliver(&occurrence).await;

        assert_eq!(
            prompt, "scheduled prompt",
            "the wake fires with the authored prompt as written"
        );
        let sections = read_at_wake_sections(&turn_context);
        assert_eq!(
            sections
                .iter()
                .map(|(facts, body)| (
                    facts["id"].as_str().unwrap_or_default().to_string(),
                    facts["outcome"].as_str().unwrap_or_default().to_string(),
                    body.clone(),
                ))
                .collect::<Vec<_>>(),
            vec![
                (
                    "item-gone".to_string(),
                    "missing".to_string(),
                    String::new()
                ),
                (
                    "item-kept".to_string(),
                    "current".to_string(),
                    "the item that is still there".to_string()
                ),
            ],
            "each reference has its own section, in the schedule's order: {turn_context}"
        );
    }

    /// A file reference names a file; it does not carry it. The wake hands
    /// the path to the turn as it was given, and the host reads nothing: a
    /// path that does not exist, one that leaves any root and an ordinary
    /// one are delivered alike, each in its own section with no text, and
    /// no reader is asked. The woken agent opens the file with its own
    /// tools, where its own root and policy apply.
    #[tokio::test]
    async fn a_file_reference_reaches_the_wake_as_it_was_given_and_the_host_reads_nothing() {
        let row = WakeReadRow::new();
        let paths = [
            "notes/today.md",
            "/no/such/directory/anywhere/report.txt",
            "../../outside/the/root/../secrets.env",
            "name with spaces and \"quotes\".md",
        ];
        let schedule = row
            .create(
                paths
                    .iter()
                    .map(|path| meerkat_schedule::ScheduleWakeReference::file(*path))
                    .collect(),
            )
            .await;
        let occurrence = row.first_occurrence(&schedule).await;

        let (prompt, turn_context) = row.deliver(&occurrence).await;

        assert_eq!(
            prompt, "scheduled prompt",
            "the wake fires with the authored prompt as written"
        );
        let sections = read_at_wake_sections(&turn_context);
        assert_eq!(
            sections,
            paths
                .iter()
                .map(|path| (
                    serde_json::json!({"kind": "file", "path": path, "outcome": "named"}),
                    String::new()
                ))
                .collect::<Vec<_>>(),
            "each path reaches the turn as it was given, named and not read: {turn_context}"
        );
        assert!(row.reads().is_empty(), "no reader was asked for a file");
    }

    /// A host that attached no wake reader cannot tell what a work item
    /// holds: the item answers as unavailable in its own section, never as
    /// missing, and the wake fires with the authored prompt as written.
    #[tokio::test]
    async fn a_work_item_on_a_host_without_a_reader_is_unavailable_and_the_wake_fires() {
        let row = WakeReadRow::without_a_reader();
        row.set_item("item-1", "an item no reader of this host can answer");
        let schedule = row
            .create(vec![meerkat_schedule::ScheduleWakeReference::work_item(
                "item-1",
            )])
            .await;
        let occurrence = row.first_occurrence(&schedule).await;

        let (prompt, turn_context) = row.deliver(&occurrence).await;

        assert_eq!(prompt, "scheduled prompt");
        let sections = read_at_wake_sections(&turn_context);
        assert_eq!(sections.len(), 1, "{turn_context}");
        let (facts, body) = &sections[0];
        assert_eq!(facts["id"], "item-1", "{turn_context}");
        assert_eq!(facts["outcome"], "unavailable", "{turn_context}");
        assert_eq!(body, "", "{turn_context}");
        assert!(row.reads().is_empty(), "no reader was asked");
    }

    /// When the schedule cannot be read at the wake, the host does not know
    /// which references it holds. The wake still fires, with the authored
    /// prompt as written, and its context says after the wake's own line
    /// that the references are not known; no reader is asked for anything.
    #[tokio::test]
    async fn a_wake_whose_schedule_cannot_be_read_fires_and_says_its_references_are_not_known() {
        // A store that refuses every schedule read.
        let store: Arc<dyn ScheduleStore> = Arc::new(BusyExecutorLeaseStore {
            holder: BusyLeaseHolder::AnotherExecutor,
            lease_requests: AtomicUsize::new(0),
        });
        let service = ScheduleService::new(store);
        let reads = Arc::new(Mutex::new(Vec::new()));
        let deliveries = Arc::new(Mutex::new(Vec::new()));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(RecordingWakeHost {
            deliveries: Arc::clone(&deliveries),
            made_live: Arc::default(),
            refuses_to_make_live: false,
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = SharedScheduleTargetAdapter::new(service, session_host, mob_host)
            .with_wake_reader(Arc::new(MapWakeReader {
                items: Arc::new(Mutex::new(BTreeMap::new())),
                reads: Arc::clone(&reads),
            }));
        let session_id = SessionId::new();
        let occurrence = exact_session_occurrence(&session_id, 0);
        let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);

        let dispatch = adapter
            .deliver_occurrence(&occurrence, &identity)
            .await
            .expect("delivery dispatch");
        dispatch.completion.await.expect("delivery completion");

        let deliveries = deliveries.lock().expect("deliveries lock").clone();
        assert_eq!(deliveries.len(), 1, "the wake fires");
        let (prompt, turn_context) = &deliveries[0];
        assert_eq!(prompt, "scheduled prompt");
        let turn_context = turn_context
            .as_deref()
            .expect("the wake carries the host's context for the turn");
        let lines: Vec<&str> = turn_context.lines().collect();
        assert_eq!(
            lines.len(),
            2,
            "the wake's own line and one line for its references: {turn_context}"
        );
        let facts: serde_json::Value = serde_json::from_str(
            lines[1]
                .strip_prefix(READ_AT_WAKE_LABEL)
                .expect("the second line opens with the label of a wake read"),
        )
        .expect("the line holds its facts as one JSON object");
        assert_eq!(facts["references"], "unavailable", "{turn_context}");
        assert_eq!(facts.get("kind"), None, "the line names no reference");
        assert!(
            reads.lock().expect("reads lock").is_empty(),
            "no reader was asked"
        );
    }

    /// A session host that takes the host's own wakes and records each: the
    /// session, the key it was admitted under, the prompt and the turn's
    /// request-only context. With `not_delivered_here` it records the wake
    /// it was asked for and answers that this host does not deliver it.
    /// It records each session whose standing it was asked for, and with
    /// `ended` it states that every such session is durably gone, with
    /// `never_delivered_here_standing` that this host never delivers a wake
    /// to it. With `delivery_fails` it records the wake it was asked for and
    /// answers that the session cannot be readied now.
    #[derive(Default)]
    struct RecordingFallbackHost {
        wakes: Mutex<Vec<(SessionId, String, String, Option<String>)>>,
        not_delivered_here: bool,
        standing_asks: Mutex<Vec<SessionId>>,
        ended: bool,
        never_delivered_here_standing: bool,
        delivery_fails: bool,
    }

    impl RecordingFallbackHost {
        fn wakes(&self) -> Vec<(SessionId, String, String, Option<String>)> {
            self.wakes.lock().expect("wakes lock").clone()
        }

        fn standing_asks(&self) -> Vec<SessionId> {
            self.standing_asks.lock().expect("standing lock").clone()
        }
    }

    #[async_trait]
    impl SurfaceScheduleSessionHost for RecordingFallbackHost {
        async fn probe_session_target(
            &self,
            _binding: &SessionTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            Ok(TargetProbeOutcome::Ready)
        }

        async fn wake_session_standing(
            &self,
            session_id: &SessionId,
        ) -> Result<WakeSessionStanding, ScheduleDomainError> {
            self.standing_asks
                .lock()
                .expect("standing lock")
                .push(session_id.clone());
            Ok(if self.ended {
                WakeSessionStanding::Ended {
                    detail: "the session's archive is committed".to_string(),
                }
            } else if self.never_delivered_here_standing {
                WakeSessionStanding::NeverDeliveredHere {
                    detail: "this host never makes the session live".to_string(),
                }
            } else {
                WakeSessionStanding::Unclassified
            })
        }

        async fn materialize_session(
            &self,
            occurrence: &Occurrence,
            _create: &SessionMaterializationSpec,
        ) -> Result<SessionId, ScheduleDomainError> {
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

        async fn deliver_wake_prompt(
            &self,
            session_id: &SessionId,
            identity: &ScheduleDeliveryIdentity,
            dispatch: ScheduledPromptDispatch,
        ) -> Result<WakePromptDelivery, ScheduleDomainError> {
            let prompt = match dispatch.prompt {
                ContentInput::Text(text) => text,
                ContentInput::Blocks(_) => panic!("the host's wake of this row is text"),
            };
            self.wakes.lock().expect("wakes lock").push((
                session_id.clone(),
                identity.idempotency_key.clone(),
                prompt,
                dispatch
                    .transient_turn_context
                    .map(|context| context.as_str().to_string()),
            ));
            if self.not_delivered_here {
                return Ok(WakePromptDelivery::never_delivered_here(
                    "this host does not deliver to the session",
                ));
            }
            if self.delivery_fails {
                return Err(ScheduleDomainError::DeliveryRepairDeferred {
                    detail: "the session cannot be readied now".to_string(),
                });
            }
            Ok(WakePromptDelivery::admitted(
                ScheduleAdmissionOutcome::Accepted,
            ))
        }
    }

    /// The arguments of a schedule tool call for a watch: an hourly
    /// schedule whose first due time is an hour away and whose expiry is a
    /// moment away, so it expires with nothing fired.
    fn watch_arguments(name: &str) -> serde_json::Value {
        let now_utc = chrono::Utc::now();
        let mut arguments = serde_json::to_value(meerkat_schedule::CreateScheduleRequest {
            name: Some(name.to_string()),
            description: None,
            trigger: meerkat_schedule::TriggerSpec::Interval(
                meerkat_schedule::IntervalTriggerSpec {
                    start_at_utc: now_utc + ChronoDuration::seconds(3600),
                    every_seconds: 3600,
                    end_at_utc: None,
                },
            ),
            target: materialize_on_demand_target(),
            misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
            overlap_policy: meerkat_schedule::OverlapPolicy::AllowConcurrent,
            missing_target_policy: meerkat_schedule::MissingTargetPolicy::Skip,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        })
        .expect("the request encodes");
        arguments["expires_at_utc"] = serde_json::json!(now_utc + ChronoDuration::milliseconds(60));
        arguments
    }

    /// The watch's id from the reply of the tool that created it.
    fn created_schedule_id(reply: &serde_json::Value) -> meerkat_schedule::ScheduleId {
        meerkat_schedule::ScheduleId::parse(
            reply["schedule_id"]
                .as_str()
                .expect("the reply holds the schedule's id"),
        )
        .expect("a schedule id")
    }

    /// A watch that expires naming no successor wakes the session the host
    /// configured, once: the wake is the host's own, with the expired
    /// schedule's typed facts in the turn's request-only context, and
    /// later visits wake nobody again.
    #[tokio::test]
    async fn an_expired_watch_wakes_the_session_the_host_configured_once() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let sessions = Arc::new(RecordingFallbackHost::default());
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let fallback = SessionId::new();
        let _adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, mob_host)
            .with_expiry_fallback(fallback.clone());
        let created = meerkat_schedule::handle_schedule_tools_call(
            &service,
            "meerkat_schedule_create",
            &watch_arguments("watch"),
        )
        .await
        .expect("the watch is created");
        let schedule_id = created_schedule_id(&created);

        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        for _visit in 0..4 {
            service
                .refill_horizon(&schedule_id)
                .await
                .expect("a refill visit");
        }

        let expired = service.get(&schedule_id).await.expect("read the watch");
        let end = expired.ended().expect("the watch ended");
        let wakes = sessions.wakes();
        assert_eq!(
            wakes.len(),
            1,
            "the host's session is woken once: {wakes:?}"
        );
        let (session, key, prompt, context) = &wakes[0];
        assert_eq!(
            session, &fallback,
            "the wake goes to the configured session"
        );
        assert!(
            key.contains(&schedule_id.to_string()),
            "the wake is admitted under a key of the schedule: {key}"
        );
        assert!(!prompt.is_empty(), "the wake has its own prompt");
        let context = context
            .as_deref()
            .expect("the wake carries the expiry's facts in the turn's context");
        let facts_start = context
            .find('{')
            .expect("the context holds the facts as one JSON object");
        let facts: serde_json::Value = serde_json::from_str(&context[facts_start..])
            .expect("the facts are one JSON object to the end of the context");
        assert_eq!(
            facts,
            serde_json::json!({
                "schedule_id": schedule_id,
                "schedule_revision": expired.revision,
                "name": "watch",
                "expires_at_utc": expired.expires_at_utc(),
                "expired_at_utc": end.at_utc,
            }),
            "the wake names the schedule, its revision, its expiry and its end: {context}"
        );
        assert!(expired.expiry_told(), "the telling is recorded");
    }

    /// A session host that answers that it does not deliver the host's wake
    /// to the configured session admitted nothing: the expiry is recorded
    /// and the telling is not.
    #[tokio::test]
    async fn an_expiry_wake_the_host_does_not_deliver_here_is_not_recorded_as_told() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let sessions = Arc::new(RecordingFallbackHost {
            not_delivered_here: true,
            ..RecordingFallbackHost::default()
        });
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let _adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, mob_host)
            .with_expiry_fallback(SessionId::new());
        let created = meerkat_schedule::handle_schedule_tools_call(
            &service,
            "meerkat_schedule_create",
            &watch_arguments("watch nobody takes"),
        )
        .await
        .expect("the watch is created");
        let schedule_id = created_schedule_id(&created);

        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        for _visit in 0..4 {
            service
                .refill_horizon(&schedule_id)
                .await
                .expect("a refill visit");
        }

        let expired = service.get(&schedule_id).await.expect("read the watch");
        assert!(expired.ended().is_some(), "the watch ended");
        assert!(
            !sessions.wakes().is_empty(),
            "the host's session host was asked for the wake"
        );
        assert!(
            !expired.expiry_told(),
            "a wake no host admitted is not a telling"
        );
    }

    /// The session an expiry wakes is the host's own configuration. No
    /// argument of a create or an update names it: arguments that try to
    /// are no members of the schedule tools and leave no trace, and the
    /// expiry wakes the configured session and nobody else.
    #[tokio::test]
    async fn the_session_an_expiry_wakes_cannot_be_named_by_a_create_or_an_update() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let sessions = Arc::new(RecordingFallbackHost::default());
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let fallback = SessionId::new();
        let other = SessionId::new();
        let _adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, mob_host)
            .with_expiry_fallback(fallback.clone());
        // Every spelling an author might try, on the create and on an update.
        let naming_another = serde_json::json!({
            "expiry_fallback": { "session_id": other.to_string() },
            "expiry_fallback_session": other.to_string(),
            "fallback_target": { "kind": "session", "session_id": other.to_string() },
            "fallback_session_id": other.to_string(),
        });
        let mut arguments = watch_arguments("watch");
        for (name, value) in naming_another.as_object().expect("an object") {
            arguments[name] = value.clone();
        }
        let created = meerkat_schedule::handle_schedule_tools_call(
            &service,
            "meerkat_schedule_create",
            &arguments,
        )
        .await
        .expect("the watch is created");
        let schedule_id = created_schedule_id(&created);
        let mut update = naming_another.clone();
        update["schedule_id"] = serde_json::json!(schedule_id);
        update["description"] = serde_json::json!("updated");
        let updated = meerkat_schedule::handle_schedule_tools_call(
            &service,
            "meerkat_schedule_update",
            &update,
        )
        .await
        .expect("the watch is updated");
        for reply in [&created, &updated] {
            let printed = reply.to_string();
            assert!(
                !printed.contains(&other.to_string()),
                "nothing of the named session is kept: {printed}"
            );
        }

        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        for _visit in 0..4 {
            service
                .refill_horizon(&schedule_id)
                .await
                .expect("a refill visit");
        }

        let woken: Vec<SessionId> = sessions
            .wakes()
            .into_iter()
            .map(|(session, ..)| session)
            .collect();
        assert_eq!(
            woken,
            vec![fallback],
            "the expiry wakes the session the host configured and no other"
        );
    }

    /// The arguments of a schedule tool call for a watch that targets one
    /// stored session: [`watch_arguments`] with that session as its target.
    fn watch_for_session_arguments(name: &str, session_id: &SessionId) -> serde_json::Value {
        let mut arguments = watch_arguments(name);
        arguments["target"] =
            serde_json::to_value(TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: session_id.clone(),
                action: ScheduledSessionAction::Prompt {
                    prompt: ContentInput::Text("the watch's prompt".to_string()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }))
            .expect("the target encodes");
        arguments
    }

    /// Create the watch through the schedule tool, wait past its expiry and
    /// make the refill visits that record the expiry and tell it.
    async fn expire_the_watch(
        service: &ScheduleService,
        arguments: &serde_json::Value,
    ) -> meerkat_schedule::ScheduleId {
        let created = meerkat_schedule::handle_schedule_tools_call(
            service,
            "meerkat_schedule_create",
            arguments,
        )
        .await
        .expect("the watch is created");
        let schedule_id = created_schedule_id(&created);
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        visit(service, &schedule_id).await;
        schedule_id
    }

    /// Four refill visits of one schedule.
    async fn visit(service: &ScheduleService, schedule_id: &meerkat_schedule::ScheduleId) {
        for _visit in 0..4 {
            service
                .refill_horizon(schedule_id)
                .await
                .expect("a refill visit");
        }
    }

    fn no_mobs() -> Arc<dyn SurfaceScheduleMobHost> {
        Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ))
    }

    fn expiry_telling_driver(
        service: &ScheduleService,
        store: &Arc<dyn ScheduleStore>,
        adapter: SharedScheduleTargetAdapter,
    ) -> ScheduleDriver {
        let adapter = Arc::new(adapter);
        ScheduleDriver::new(
            service.clone(),
            Arc::clone(store),
            Arc::clone(&adapter) as Arc<dyn ScheduleTargetProbe>,
            adapter as Arc<dyn ScheduleTargetDelivery>,
            "expiry-telling-driver",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: ChronoDuration::seconds(30),
            },
        )
    }

    /// Only a driver visit can settle the deadline under which the store
    /// offered the schedule; an explicit refill has no such deadline.
    async fn a_visit_is_still_asked_after_the_drivers_ticks(
        service: &ScheduleService,
        store: &Arc<dyn ScheduleStore>,
        adapter: SharedScheduleTargetAdapter,
    ) -> bool {
        let driver = expiry_telling_driver(service, store, adapter);
        for _tick in 0..3 {
            driver.tick_once().await.expect("the tick runs");
        }
        store
            .next_action_time_utc()
            .await
            .expect("the store answers its next action time")
            .next_action_at_utc
            .is_some()
    }

    /// With no host configuration, a watch that expires naming no successor
    /// is told to its own target: the session the schedule targets is woken
    /// once, under a key of the schedule and its revision, with the expired
    /// schedule's typed facts in the turn's request-only context. The wake
    /// says that a schedule targeting this session expired and names nobody
    /// as its maker. Later visits wake nobody again, and the telling is
    /// recorded.
    #[tokio::test]
    async fn an_expired_watch_with_no_host_configuration_wakes_its_target_once() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let sessions = Arc::new(RecordingFallbackHost::default());
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let _adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, no_mobs());
        let target = SessionId::new();
        let schedule_id = expire_the_watch(
            &service,
            &watch_for_session_arguments("watch of a session", &target),
        )
        .await;

        let expired = service.get(&schedule_id).await.expect("read the watch");
        let end = expired.ended().expect("the watch ended");
        let wakes = sessions.wakes();
        assert_eq!(wakes.len(), 1, "the target is woken once: {wakes:?}");
        let (session, key, prompt, context) = &wakes[0];
        assert_eq!(session, &target, "the wake goes to the schedule's target");
        assert_eq!(
            key,
            &format!("schedule-expired:{schedule_id}:{}", expired.revision.0),
            "the wake is admitted under a key of the schedule and its revision"
        );
        assert!(
            prompt.contains("targets this session"),
            "the wake says the schedule targets the session it wakes: {prompt}"
        );
        for word in ["you made", "you created", "your schedule", "made by"] {
            assert!(
                !prompt.to_lowercase().contains(word),
                "the wake names nobody as the schedule's maker: {prompt}"
            );
        }
        let context = context
            .as_deref()
            .expect("the wake carries the expiry's facts in the turn's context");
        let facts_start = context
            .find('{')
            .expect("the context holds the facts as one JSON object");
        let facts: serde_json::Value = serde_json::from_str(&context[facts_start..])
            .expect("the facts are one JSON object to the end of the context");
        assert_eq!(
            facts,
            serde_json::json!({
                "schedule_id": schedule_id,
                "schedule_revision": expired.revision,
                "name": "watch of a session",
                "expires_at_utc": expired.expires_at_utc(),
                "expired_at_utc": end.at_utc,
            }),
            "the wake names the schedule, its revision, its expiry and its end: {context}"
        );
        assert!(expired.expiry_told(), "the telling is recorded");
        assert_eq!(
            sessions.standing_asks().first(),
            Some(&target),
            "the host states no standing of the target and delivers the wake all the same"
        );

        visit(&service, &schedule_id).await;
        assert_eq!(sessions.wakes().len(), 1, "later visits wake nobody again");
    }

    /// The telling to the target is owed across a restart and made once.
    /// A first host's delivery of the wake fails, so the telling stays owed;
    /// a second host over the same store, with no configuration of its own,
    /// wakes the target once and records the telling; a third host over the
    /// same store wakes nobody.
    #[tokio::test]
    async fn the_default_telling_is_owed_across_a_restart_and_made_once() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let target = SessionId::new();

        let schedule_id = {
            let service = ScheduleService::new(Arc::clone(&store));
            let sessions = Arc::new(RecordingFallbackHost {
                delivery_fails: true,
                ..RecordingFallbackHost::default()
            });
            let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
            let adapter =
                SharedScheduleTargetAdapter::new(service.clone(), session_host, no_mobs());
            let schedule_id = expire_the_watch(
                &service,
                &watch_for_session_arguments("watch across a restart", &target),
            )
            .await;
            assert!(
                !sessions.wakes().is_empty(),
                "the first host was asked for the wake of the target"
            );
            let expired = service.get(&schedule_id).await.expect("read the watch");
            assert!(expired.ended().is_some(), "the watch ended");
            assert!(
                !expired.expiry_told(),
                "nothing was admitted: it stays owed"
            );
            assert!(
                a_visit_is_still_asked_after_the_drivers_ticks(&service, &store, adapter).await,
                "a delivery that failed keeps a visit for the telling"
            );
            schedule_id
        };

        {
            let service = ScheduleService::new(Arc::clone(&store));
            let sessions = Arc::new(RecordingFallbackHost::default());
            let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
            let _adapter =
                SharedScheduleTargetAdapter::new(service.clone(), session_host, no_mobs());
            visit(&service, &schedule_id).await;
            let woken: Vec<SessionId> = sessions
                .wakes()
                .into_iter()
                .map(|(session, ..)| session)
                .collect();
            assert_eq!(
                woken,
                vec![target.clone()],
                "the host after the restart wakes the target once"
            );
            let told = service.get(&schedule_id).await.expect("read the watch");
            assert!(told.expiry_told(), "the telling is recorded");
        }

        let service = ScheduleService::new(store);
        let sessions = Arc::new(RecordingFallbackHost::default());
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let _adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, no_mobs());
        visit(&service, &schedule_id).await;
        assert!(
            sessions.wakes().is_empty(),
            "a recorded telling is not made again after another restart"
        );
    }

    /// A target that has ended is not told. The session host states the
    /// target's standing as a typed fact, asked before any wake: for a
    /// session that is durably gone no wake is asked for, the expiry stays
    /// recorded with nobody told, and the schedule asks for no further
    /// visit.
    #[tokio::test]
    async fn an_expired_watch_whose_target_has_ended_tells_nobody() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(Arc::clone(&store));
        let sessions = Arc::new(RecordingFallbackHost {
            ended: true,
            ..RecordingFallbackHost::default()
        });
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, no_mobs());
        let target = SessionId::new();
        let schedule_id = expire_the_watch(
            &service,
            &watch_for_session_arguments("watch of an ended session", &target),
        )
        .await;

        let expired = service.get(&schedule_id).await.expect("read the watch");
        assert!(expired.ended().is_some(), "the watch ended");
        assert_eq!(
            sessions.standing_asks().first(),
            Some(&target),
            "the target's standing is asked before any wake"
        );
        assert!(
            sessions.wakes().is_empty(),
            "no wake is asked for a target that has ended"
        );
        assert!(
            !expired.expiry_told(),
            "the expiry is recorded and nobody was told"
        );
        assert!(
            !a_visit_is_still_asked_after_the_drivers_ticks(&service, &store, adapter).await,
            "the schedule asks for no further visit"
        );
        assert!(
            sessions.wakes().is_empty(),
            "the driver's visits ask no wake either"
        );
    }

    /// A host's own choice wins over the default. Where the host configured
    /// a session for the telling, a watch that targets another session
    /// wakes the configured session and not its target.
    #[tokio::test]
    async fn a_hosts_own_expiry_session_wins_over_the_schedules_target() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let sessions = Arc::new(RecordingFallbackHost::default());
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let configured = SessionId::new();
        let _adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, no_mobs())
            .with_expiry_fallback(configured.clone());
        let target = SessionId::new();
        let schedule_id = expire_the_watch(
            &service,
            &watch_for_session_arguments("watch with a configured host", &target),
        )
        .await;

        let woken: Vec<SessionId> = sessions
            .wakes()
            .into_iter()
            .map(|(session, ..)| session)
            .collect();
        assert_eq!(
            woken,
            vec![configured],
            "the host's configured session is woken, and the target is not"
        );
        let expired = service.get(&schedule_id).await.expect("read the watch");
        assert!(expired.expiry_told(), "the telling is recorded");
    }

    /// A watch whose target names no session to wake (a session that each
    /// occurrence makes for itself) has nobody to tell without host
    /// configuration: its expiry is recorded, nobody is told and nothing
    /// asks again.
    #[tokio::test]
    async fn an_expired_watch_whose_target_names_no_session_tells_nobody() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(Arc::clone(&store));
        let sessions = Arc::new(RecordingFallbackHost::default());
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, no_mobs());
        let schedule_id = expire_the_watch(&service, &watch_arguments("watch of no session")).await;

        let expired = service.get(&schedule_id).await.expect("read the watch");
        assert!(expired.ended().is_some(), "the watch ended");
        assert!(sessions.wakes().is_empty(), "nobody is woken");
        assert!(!expired.expiry_told(), "nobody was told");
        assert!(
            !a_visit_is_still_asked_after_the_drivers_ticks(&service, &store, adapter).await,
            "the schedule asks for no further visit"
        );
        assert!(sessions.wakes().is_empty(), "nobody is woken by a tick");
        assert!(
            sessions.standing_asks().is_empty(),
            "no session's standing is asked: the target names none"
        );
    }

    /// A session host that delivers no wake outside a fired occurrence: it
    /// leaves the trait's own refusal of such a wake in place. It states no
    /// standing of a session either, and counts each time it is asked for
    /// one, which is once for each telling it is asked to take.
    #[derive(Default)]
    struct NoWakeSessionHost {
        standing_asks: Mutex<Vec<SessionId>>,
    }

    #[async_trait]
    impl SurfaceScheduleSessionHost for NoWakeSessionHost {
        async fn probe_session_target(
            &self,
            _binding: &SessionTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            Ok(TargetProbeOutcome::Ready)
        }

        async fn wake_session_standing(
            &self,
            session_id: &SessionId,
        ) -> Result<WakeSessionStanding, ScheduleDomainError> {
            self.standing_asks
                .lock()
                .expect("standing lock")
                .push(session_id.clone());
            Ok(WakeSessionStanding::Unclassified)
        }

        async fn materialize_session(
            &self,
            occurrence: &Occurrence,
            _create: &SessionMaterializationSpec,
        ) -> Result<SessionId, ScheduleDomainError> {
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

    /// A session host that states it delivers no wake outside a fired
    /// occurrence is not asked again and again. The target's standing is
    /// asked and the wake is asked for; the host's answer is the trait's
    /// own refusal, which is a statement and not a failed delivery, so the
    /// expiry stays recorded with nobody told and the schedule asks for no
    /// further visit.
    #[tokio::test]
    async fn an_expired_watch_on_a_host_that_delivers_no_wake_is_not_asked_for_again() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(Arc::clone(&store));
        let sessions = Arc::new(NoWakeSessionHost::default());
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, no_mobs());
        let target = SessionId::new();
        let schedule_id = expire_the_watch(
            &service,
            &watch_for_session_arguments("watch on a host with no wake", &target),
        )
        .await;

        let expired = service.get(&schedule_id).await.expect("read the watch");
        assert!(expired.ended().is_some(), "the watch ended");
        assert_eq!(
            sessions
                .standing_asks
                .lock()
                .expect("standing lock")
                .first(),
            Some(&target),
            "the host was asked to take the telling for the target"
        );
        assert!(
            !expired.expiry_told(),
            "a wake the host does not deliver is no telling"
        );
        assert!(
            !a_visit_is_still_asked_after_the_drivers_ticks(&service, &store, adapter).await,
            "a host that states it delivers no such wake is not asked again: \
             the schedule asks for no further visit"
        );
        let after = service.get(&schedule_id).await.expect("read the watch");
        assert!(!after.expiry_told(), "nobody was told by a tick either");
    }

    /// A session host that states, as the target's typed standing, that it
    /// never delivers a wake to that session is not asked again and again:
    /// no wake is asked for, the expiry stays recorded with nobody told,
    /// and the schedule asks for no further visit.
    #[tokio::test]
    async fn an_expired_watch_whose_target_this_host_never_wakes_is_not_asked_for_again() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(Arc::clone(&store));
        let sessions = Arc::new(RecordingFallbackHost {
            never_delivered_here_standing: true,
            ..RecordingFallbackHost::default()
        });
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, no_mobs());
        let target = SessionId::new();
        let schedule_id = expire_the_watch(
            &service,
            &watch_for_session_arguments("watch of a session never woken here", &target),
        )
        .await;

        let expired = service.get(&schedule_id).await.expect("read the watch");
        assert!(expired.ended().is_some(), "the watch ended");
        assert_eq!(
            sessions.standing_asks().first(),
            Some(&target),
            "the target's standing is asked"
        );
        assert!(
            sessions.wakes().is_empty(),
            "no wake is asked for a session this host states it never wakes"
        );
        assert!(!expired.expiry_told(), "nobody was told");
        assert!(
            !a_visit_is_still_asked_after_the_drivers_ticks(&service, &store, adapter).await,
            "a host that states it never wakes the session is not asked again: \
             the schedule asks for no further visit"
        );
    }

    /// What a [`SwitchingWakeHost`] answers a wake it is asked to deliver.
    #[derive(Clone, Copy)]
    enum WakeAnswer {
        /// Another runtime owner serves the session: this host does not
        /// deliver the wake to it, and nothing is admitted.
        ServedByAnotherOwner,
        /// The session's durable run is withheld from resume: the delivery
        /// is deferred, and nothing is admitted.
        HeldFromResume,
        /// The wake's input is admitted.
        Admits,
    }

    /// A session host whose answer to a wake the row changes while a
    /// telling is owed. It states no standing of a session, and records the
    /// session and the key of every wake it is asked for.
    struct SwitchingWakeHost {
        answer: Mutex<WakeAnswer>,
        asked: Mutex<Vec<(SessionId, String)>>,
    }

    impl SwitchingWakeHost {
        fn answering(answer: WakeAnswer) -> Self {
            Self {
                answer: Mutex::new(answer),
                asked: Mutex::new(Vec::new()),
            }
        }

        /// From now on the host answers a wake with `answer`.
        fn answer(&self, answer: WakeAnswer) {
            *self.answer.lock().expect("answer lock") = answer;
        }

        fn asked(&self) -> Vec<(SessionId, String)> {
            self.asked.lock().expect("asked lock").clone()
        }
    }

    #[async_trait]
    impl SurfaceScheduleSessionHost for SwitchingWakeHost {
        async fn probe_session_target(
            &self,
            _binding: &SessionTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            Ok(TargetProbeOutcome::Ready)
        }

        async fn wake_session_standing(
            &self,
            _session_id: &SessionId,
        ) -> Result<WakeSessionStanding, ScheduleDomainError> {
            Ok(WakeSessionStanding::Unclassified)
        }

        async fn materialize_session(
            &self,
            occurrence: &Occurrence,
            _create: &SessionMaterializationSpec,
        ) -> Result<SessionId, ScheduleDomainError> {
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

        async fn deliver_wake_prompt(
            &self,
            session_id: &SessionId,
            identity: &ScheduleDeliveryIdentity,
            _dispatch: ScheduledPromptDispatch,
        ) -> Result<WakePromptDelivery, ScheduleDomainError> {
            self.asked
                .lock()
                .expect("asked lock")
                .push((session_id.clone(), identity.idempotency_key.clone()));
            let answer = *self.answer.lock().expect("answer lock");
            match answer {
                WakeAnswer::ServedByAnotherOwner => Ok(WakePromptDelivery::never_delivered_here(
                    "another runtime owner serves the session",
                )),
                WakeAnswer::HeldFromResume => Err(ScheduleDomainError::DeliveryRepairDeferred {
                    detail: "the session's durable run is withheld from resume".to_string(),
                }),
                WakeAnswer::Admits => Ok(WakePromptDelivery::admitted(
                    ScheduleAdmissionOutcome::Accepted,
                )),
            }
        }
    }

    /// Whether the store still asks for a visit after a driver over
    /// `adapter` made the visits that are due. The adapter stays the
    /// row's: the telling's host it attached is asked by later visits too.
    async fn a_visit_is_still_asked_after_ticks_over(
        service: &ScheduleService,
        store: &Arc<dyn ScheduleStore>,
        adapter: &Arc<SharedScheduleTargetAdapter>,
    ) -> bool {
        let driver = ScheduleDriver::new(
            service.clone(),
            Arc::clone(store),
            Arc::clone(adapter) as Arc<dyn ScheduleTargetProbe>,
            Arc::clone(adapter) as Arc<dyn ScheduleTargetDelivery>,
            "expiry-telling-driver",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: ChronoDuration::seconds(30),
            },
        );
        for _tick in 0..3 {
            driver.tick_once().await.expect("the tick runs");
        }
        store
            .next_action_time_utc()
            .await
            .expect("the store answers its next action time")
            .next_action_at_utc
            .is_some()
    }

    /// A watch whose telling is owed on a host that was asked for the wake
    /// and admitted nothing: the watch has ended, the host was asked for
    /// the wake of `target`, nobody is told, and the schedule asks for a
    /// further visit, also after a driver's ticks.
    async fn a_watch_whose_telling_stays_owed(
        answer: WakeAnswer,
        name: &str,
    ) -> (
        ScheduleService,
        Arc<SwitchingWakeHost>,
        Arc<SharedScheduleTargetAdapter>,
        SessionId,
        meerkat_schedule::ScheduleId,
    ) {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(Arc::clone(&store));
        let sessions = Arc::new(SwitchingWakeHost::answering(answer));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let adapter = Arc::new(SharedScheduleTargetAdapter::new(
            service.clone(),
            session_host,
            no_mobs(),
        ));
        let target = SessionId::new();
        let schedule_id =
            expire_the_watch(&service, &watch_for_session_arguments(name, &target)).await;

        let expired = service.get(&schedule_id).await.expect("read the watch");
        assert!(expired.ended().is_some(), "the watch ended");
        assert!(
            !sessions.asked().is_empty(),
            "the host was asked for the wake of the target"
        );
        assert!(
            !expired.expiry_told(),
            "nothing was admitted: nobody was told"
        );
        assert!(
            a_visit_is_still_asked_after_ticks_over(&service, &store, &adapter).await,
            "a delivery that admitted nothing leaves the telling owed: \
             the schedule asks for a further visit"
        );
        let after = service.get(&schedule_id).await.expect("read the watch");
        assert!(!after.expiry_told(), "nobody was told by a tick either");
        (service, sessions, adapter, target, schedule_id)
    }

    /// The telling `schedule_id` owes is made once the host's delivery
    /// admits the wake: the target is told, every ask was for the target
    /// under the key of the schedule and its revision, and a later visit
    /// asks for nothing more.
    async fn the_owed_telling_is_made_once_the_delivery_admits(
        service: &ScheduleService,
        sessions: &SwitchingWakeHost,
        target: &SessionId,
        schedule_id: &meerkat_schedule::ScheduleId,
    ) {
        sessions.answer(WakeAnswer::Admits);
        visit(service, schedule_id).await;
        let told = service.get(schedule_id).await.expect("read the watch");
        assert!(
            told.expiry_told(),
            "the telling is made once the delivery admits the wake"
        );
        let asked = sessions.asked();
        let key = format!("schedule-expired:{schedule_id}:{}", told.revision.0);
        assert!(
            asked
                .iter()
                .all(|(session, asked_key)| session == target && asked_key == &key),
            "every ask is for the target, under the key of the schedule and its revision: {asked:?}"
        );
        visit(service, schedule_id).await;
        assert_eq!(
            sessions.asked().len(),
            asked.len(),
            "a recorded telling is not asked for again"
        );
    }

    /// Where the host learns only when asked for the wake that it does not
    /// deliver it to the session (another runtime owner serves the
    /// session), the telling stays owed: the delivery's answer is about
    /// this host now, not a statement that ends the telling, so the
    /// schedule asks for a further visit. Once the other owner lets go of
    /// the session the delivery admits the wake and the target is told.
    #[tokio::test]
    async fn an_expiry_wake_this_host_does_not_deliver_stays_owed_and_is_told_once_it_is_admitted()
    {
        let (service, sessions, _adapter, target, schedule_id) = a_watch_whose_telling_stays_owed(
            WakeAnswer::ServedByAnotherOwner,
            "watch whose wake is not delivered here",
        )
        .await;
        the_owed_telling_is_made_once_the_delivery_admits(
            &service,
            &sessions,
            &target,
            &schedule_id,
        )
        .await;
    }

    /// A target whose durable run is withheld from resume defers the
    /// delivery: the telling stays owed, the schedule asks for a further
    /// visit, and the visit after the hold is lifted tells the target.
    #[tokio::test]
    async fn an_expiry_telling_stays_owed_while_its_target_is_held_from_resume() {
        let (service, sessions, _adapter, target, schedule_id) = a_watch_whose_telling_stays_owed(
            WakeAnswer::HeldFromResume,
            "watch of a session held from resume",
        )
        .await;
        the_owed_telling_is_made_once_the_delivery_admits(
            &service,
            &sessions,
            &target,
            &schedule_id,
        )
        .await;
    }

    /// The default telling is never a way around the schedule mandate gate.
    /// A host that would not fire a schedule starts no turn in its target
    /// for its expiry either: the gate is asked before anything of the
    /// target, the target's standing is not asked, no wake is asked for,
    /// the expiry stays recorded with nobody told, and the schedule asks
    /// for no further visit. A schedule the same host does fire is told to
    /// its target.
    #[tokio::test]
    async fn an_expired_watch_a_host_would_not_fire_wakes_nobody() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let another_agents =
            ScheduleService::new_commissioned(Arc::clone(&store), mandate_agent("agent-b"));
        let host_service =
            ScheduleService::new_commissioned(Arc::clone(&store), mandate_agent("agent-a"));
        let sessions = Arc::new(RecordingFallbackHost::default());
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
        let adapter =
            SharedScheduleTargetAdapter::new(host_service.clone(), session_host, no_mobs())
                .with_session_agent_binding(Arc::new(FixedAgentBinding(mandate_agent("agent-a"))));

        let foreign_target = SessionId::new();
        let foreign = created_schedule_id(
            &meerkat_schedule::handle_schedule_tools_call(
                &another_agents,
                "meerkat_schedule_create",
                &watch_for_session_arguments("watch of another agent", &foreign_target),
            )
            .await
            .expect("the other agent's watch is created"),
        );
        let own_target = SessionId::new();
        let own = created_schedule_id(
            &meerkat_schedule::handle_schedule_tools_call(
                &host_service,
                "meerkat_schedule_create",
                &watch_for_session_arguments("watch of the host's agent", &own_target),
            )
            .await
            .expect("the host's own watch is created"),
        );
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        visit(&host_service, &foreign).await;
        visit(&host_service, &own).await;

        let foreign_watch = host_service.get(&foreign).await.expect("read the watch");
        assert!(
            foreign_watch.ended().is_some(),
            "the other agent's watch ended"
        );
        assert!(
            !foreign_watch.expiry_told(),
            "a schedule this host would not fire is told to nobody by it"
        );
        let woken: Vec<SessionId> = sessions
            .wakes()
            .into_iter()
            .map(|(session, ..)| session)
            .collect();
        assert_eq!(
            woken,
            vec![own_target.clone()],
            "only the target of the schedule this host fires is woken"
        );
        assert_eq!(
            sessions.standing_asks(),
            vec![own_target],
            "the standing of the other schedule's target is not asked"
        );
        let own_watch = host_service.get(&own).await.expect("read the watch");
        assert!(own_watch.expiry_told(), "the host's own watch is told");
        assert!(
            !a_visit_is_still_asked_after_the_drivers_ticks(&host_service, &store, adapter).await,
            "neither schedule asks for a further visit"
        );
        assert_eq!(
            sessions.wakes().len(),
            1,
            "the driver's visits wake nobody for the schedule this host would not fire"
        );
    }

    #[tokio::test]
    async fn identity_target_resolves_current_session_at_delivery_time() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let current_session_id = Arc::new(Mutex::new(SessionId::new()));
        let delivered_session_id = Arc::new(Mutex::new(None));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(IdentityResolvingHost {
            current_session_id: Arc::clone(&current_session_id),
            delivered_session_id: Arc::clone(&delivered_session_id),
            legacy_session_id: None,
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = SharedScheduleTargetAdapter::new(service, session_host, mob_host);

        let mut occurrence = sample_occurrence();
        occurrence.target_snapshot = TargetBinding::identity(IdentityTargetBinding::resumable(
            "domain:security",
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::Text("identity check".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        ));

        let session_after_restart = SessionId::new();
        *current_session_id.lock().expect("current session lock") = session_after_restart.clone();

        let probe = adapter
            .probe_target(&occurrence)
            .await
            .expect("identity probe should resolve through host");
        assert!(matches!(probe, TargetProbeOutcome::Ready));

        let delivery_identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let dispatch = adapter
            .deliver_occurrence(&occurrence, &delivery_identity)
            .await
            .expect("identity delivery should dispatch");
        let terminal = dispatch.completion.await.expect("delivery completion");
        assert_eq!(terminal.phase, OccurrencePhase::Completed);
        assert_eq!(
            delivered_session_id
                .lock()
                .expect("delivered session lock")
                .as_ref(),
            Some(&session_after_restart)
        );
    }

    #[tokio::test]
    async fn migrate_recoverable_session_target_persists_identity_target() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let legacy_session_id = SessionId::new();
        let schedule = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("legacy-owned-session".to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Interval(
                    meerkat_schedule::IntervalTriggerSpec {
                        start_at_utc: chrono::Utc::now(),
                        every_seconds: 60,
                        end_at_utc: None,
                    },
                ),
                target: TargetBinding::session(SessionTargetBinding::ResumableSession {
                    session_id: legacy_session_id.clone(),
                    action: ScheduledSessionAction::Prompt {
                        prompt: ContentInput::Text("legacy identity check".to_string()),
                        system_prompt: None,
                        render_metadata: None,
                        skill_refs: Vec::new(),
                        additional_instructions: Vec::new(),
                    },
                }),
                misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                overlap_policy: meerkat_schedule::OverlapPolicy::SkipIfRunning,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("schedule create should succeed");
        let current_session_id = Arc::new(Mutex::new(SessionId::new()));
        let delivered_session_id = Arc::new(Mutex::new(None));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(IdentityResolvingHost {
            current_session_id,
            delivered_session_id,
            legacy_session_id: Some(legacy_session_id),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, mob_host);

        let migrated = adapter
            .migrate_recoverable_session_targets()
            .await
            .expect("migration should succeed");
        assert_eq!(migrated, 1);

        let updated = store
            .get_schedule(&schedule.schedule_id)
            .await
            .expect("store read")
            .expect("schedule still exists");
        let TargetBinding::Identity(binding) = updated.target else {
            panic!("legacy session target should migrate to identity target");
        };
        assert_eq!(binding.identity(), "domain:security");
    }

    /// A schedule whose resumable session target is missing goes on planning
    /// its occurrences, and an occurrence that fires once the session host's
    /// recovery names the member whose session the target was is delivered
    /// to that member, whatever the earlier occurrences ended as. Under each
    /// missing-target policy: an occurrence fires while the recovery names
    /// nobody and ends as the policy says; the recovery then names a member;
    /// a later occurrence is probed by the member's identity and delivered by
    /// the mob host; and the session host is asked for no delivery at any
    /// time.
    #[tokio::test]
    async fn an_occurrence_after_missing_ones_is_delivered_to_the_member_the_recovery_then_names() {
        struct GoneSessionHost {
            names_member: Arc<std::sync::atomic::AtomicBool>,
            identity: String,
            deliveries: Arc<AtomicUsize>,
        }

        #[async_trait]
        impl SurfaceScheduleSessionHost for GoneSessionHost {
            async fn probe_session_target(
                &self,
                _binding: &SessionTargetBinding,
            ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
                Ok(TargetProbeOutcome::Missing {
                    detail: Some("session not found".to_string()),
                })
            }

            async fn recover_session_target_identity(
                &self,
                binding: &SessionTargetBinding,
            ) -> Result<Option<IdentityTargetBinding>, ScheduleDomainError> {
                if !self.names_member.load(Ordering::SeqCst) {
                    return Ok(None);
                }
                Ok(Some(IdentityTargetBinding::resumable(
                    self.identity.clone(),
                    binding.action().clone(),
                )))
            }

            async fn materialize_session(
                &self,
                _occurrence: &Occurrence,
                _create: &SessionMaterializationSpec,
            ) -> Result<SessionId, ScheduleDomainError> {
                panic!("a resumable session target materializes no session")
            }

            async fn deliver_prompt(
                &self,
                _session_id: &SessionId,
                occurrence: &Occurrence,
                identity: &ScheduleDeliveryIdentity,
                _dispatch: ScheduledPromptDispatch,
            ) -> Result<DeliveryDispatch, ScheduleDomainError> {
                self.deliveries.fetch_add(1, Ordering::SeqCst);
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
                self.deliveries.fetch_add(1, Ordering::SeqCst);
                Ok(immediate_completed_dispatch(
                    occurrence,
                    Some(identity.correlation_id.clone()),
                ))
            }
        }

        struct MemberMobHost {
            probes: Arc<AtomicUsize>,
            delivered_to: Arc<Mutex<Vec<String>>>,
        }

        #[async_trait]
        impl SurfaceScheduleMobHost for MemberMobHost {
            async fn probe_mob_target(
                &self,
                _binding: &MobTargetBinding,
            ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
                panic!("this row schedules no mob target")
            }

            async fn deliver_mob_target(
                &self,
                _occurrence: &Occurrence,
                _identity: &ScheduleDeliveryIdentity,
                _binding: &MobTargetBinding,
            ) -> Result<DeliveryDispatch, ScheduleDomainError> {
                panic!("this row schedules no mob target")
            }

            async fn probe_identity_target(
                &self,
                _binding: &IdentityTargetBinding,
            ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
                self.probes.fetch_add(1, Ordering::SeqCst);
                Ok(Some(TargetProbeOutcome::Ready))
            }

            async fn deliver_identity_target(
                &self,
                occurrence: &Occurrence,
                identity: &ScheduleDeliveryIdentity,
                binding: &IdentityTargetBinding,
            ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
                self.delivered_to
                    .lock()
                    .expect("delivered lock")
                    .push(binding.identity().to_string());
                Ok(Some(immediate_completed_dispatch(
                    occurrence,
                    Some(identity.correlation_id.clone()),
                )))
            }
        }

        let member = mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
            mob_id: "crew".to_string(),
            role: "worker".to_string(),
            member: "scout".to_string(),
        });
        for (policy, ends_as, with_class) in [
            (
                meerkat_schedule::MissingTargetPolicy::Skip,
                OccurrencePhase::Skipped,
                None,
            ),
            (
                meerkat_schedule::MissingTargetPolicy::MarkMisfired,
                OccurrencePhase::Misfired,
                Some(OccurrenceFailureClass::TargetMissing),
            ),
        ] {
            let store =
                Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
            let service = ScheduleService::new(store.clone());
            let schedule = service
                .create(meerkat_schedule::CreateScheduleRequest {
                    name: Some("a-members-session".to_string()),
                    description: None,
                    trigger: meerkat_schedule::TriggerSpec::Interval(
                        meerkat_schedule::IntervalTriggerSpec {
                            start_at_utc: chrono::Utc::now(),
                            every_seconds: 1,
                            end_at_utc: None,
                        },
                    ),
                    target: TargetBinding::session(SessionTargetBinding::ResumableSession {
                        session_id: SessionId::new(),
                        action: ScheduledSessionAction::Prompt {
                            prompt: ContentInput::Text("a scheduled note".to_string()),
                            system_prompt: None,
                            render_metadata: None,
                            skill_refs: Vec::new(),
                            additional_instructions: Vec::new(),
                        },
                    }),
                    // Every occurrence fires, however late a loaded host's
                    // tick is: none ends for lateness in this row.
                    misfire_policy: meerkat_schedule::MisfirePolicy::CatchUpWithin {
                        window_seconds: 600,
                    },
                    overlap_policy: meerkat_schedule::OverlapPolicy::SkipIfRunning,
                    missing_target_policy: policy,
                    labels: BTreeMap::new(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(1),
                })
                .await
                .expect("schedule create should succeed");
            let names_member = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let session_deliveries = Arc::new(AtomicUsize::new(0));
            let identity_probes = Arc::new(AtomicUsize::new(0));
            let delivered_to = Arc::new(Mutex::new(Vec::new()));
            let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(GoneSessionHost {
                names_member: Arc::clone(&names_member),
                identity: member.clone(),
                deliveries: Arc::clone(&session_deliveries),
            });
            let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(MemberMobHost {
                probes: Arc::clone(&identity_probes),
                delivered_to: Arc::clone(&delivered_to),
            });
            let adapter = Arc::new(SharedScheduleTargetAdapter::new(
                service.clone(),
                session_host,
                mob_host,
            ));
            let driver = host_runnable_driver(service.clone(), store.clone(), adapter);

            let started = std::time::Instant::now();
            let ended_missing = loop {
                driver.tick_once().await.expect("driver tick");
                let ended = service
                    .list_occurrences(&schedule.schedule_id)
                    .await
                    .expect("list occurrences")
                    .into_iter()
                    .find(|occurrence| occurrence_phase_is_terminal(occurrence.phase));
                if let Some(occurrence) = ended {
                    break occurrence;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(20),
                    "no occurrence ended while the target was missing"
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
            };
            assert_eq!(
                ended_missing.phase, ends_as,
                "the occurrence ends as its schedule's missing-target policy says"
            );
            if with_class.is_some() {
                assert_eq!(ended_missing.failure_class, with_class);
            }
            assert_eq!(
                (
                    identity_probes.load(Ordering::SeqCst),
                    delivered_to.lock().expect("delivered lock").len(),
                    session_deliveries.load(Ordering::SeqCst),
                ),
                (0, 0, 0),
                "while the recovery names nobody, no member is asked for and nothing is delivered"
            );

            names_member.store(true, Ordering::SeqCst);
            let delivered = loop {
                driver.tick_once().await.expect("driver tick");
                let occurrences = service
                    .list_occurrences(&schedule.schedule_id)
                    .await
                    .expect("list occurrences");
                if let Some(occurrence) = occurrences
                    .iter()
                    .find(|occurrence| occurrence.phase == OccurrencePhase::Completed)
                {
                    break occurrence.clone();
                }
                assert!(
                    started.elapsed() < Duration::from_secs(40),
                    "no occurrence was delivered once the recovery named the member: {:?}",
                    occurrences
                        .iter()
                        .map(|occurrence| (occurrence.phase, occurrence.failure_class))
                        .collect::<Vec<_>>()
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
            };
            assert_ne!(delivered.occurrence_id, ended_missing.occurrence_id);
            assert_eq!(delivered.failure_class, None);
            let delivered_to = delivered_to.lock().expect("delivered lock").clone();
            assert!(
                !delivered_to.is_empty() && delivered_to.iter().all(|identity| *identity == member),
                "the occurrence is delivered to the member the recovery names: {delivered_to:?}"
            );
            assert!(
                identity_probes.load(Ordering::SeqCst) >= 1,
                "the occurrence is probed by the member's identity"
            );
            assert_eq!(
                session_deliveries.load(Ordering::SeqCst),
                0,
                "the session the target names is asked for no delivery"
            );
        }
    }

    // -----------------------------------------------------------------------
    // HostRunnable targets
    // -----------------------------------------------------------------------

    use meerkat_schedule::{
        HostRunnable, HostRunnableError, HostRunnableName, HostRunnableOutcome,
        HostRunnableRegistry, OccurrenceFailureClass,
    };

    struct RecordingHostRunnable {
        invocations: Arc<Mutex<Vec<HostRunnableInvocation>>>,
        failure_detail: Option<String>,
    }

    #[async_trait]
    impl HostRunnable for RecordingHostRunnable {
        async fn run(
            &self,
            invocation: HostRunnableInvocation,
        ) -> Result<HostRunnableOutcome, HostRunnableError> {
            self.invocations
                .lock()
                .expect("invocation lock")
                .push(invocation);
            match &self.failure_detail {
                Some(detail) => Err(HostRunnableError::Failed {
                    detail: detail.clone(),
                }),
                None => Ok(HostRunnableOutcome::completed()),
            }
        }
    }

    fn runnable_name(value: &str) -> HostRunnableName {
        HostRunnableName::parse(value).expect("valid runnable name")
    }

    fn host_runnable_target(name: &str, params: Option<&str>) -> TargetBinding {
        TargetBinding::host_runnable(HostRunnableTargetBinding {
            runnable: runnable_name(name),
            params: params.map(|raw| HostRunnableParams::parse(raw).expect("valid raw params")),
        })
    }

    fn registry_with(name: &str, runnable: Arc<dyn HostRunnable>) -> Arc<dyn ScheduleRunnableHost> {
        let mut registry = HostRunnableRegistry::new();
        registry
            .register(runnable_name(name), runnable)
            .expect("runnable registration");
        Arc::new(registry)
    }

    fn host_runnable_adapter(
        service: ScheduleService,
        runnable_host: Option<Arc<dyn ScheduleRunnableHost>>,
    ) -> SharedScheduleTargetAdapter {
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(PanicOnMaterializeHost {
            materialize_calls: Arc::new(AtomicUsize::new(0)),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = SharedScheduleTargetAdapter::new(service, session_host, mob_host);
        match runnable_host {
            Some(runnable_host) => adapter.with_runnable_host(runnable_host),
            None => adapter,
        }
    }

    fn recording_runnable(
        failure_detail: Option<&str>,
    ) -> (
        Arc<RecordingHostRunnable>,
        Arc<Mutex<Vec<HostRunnableInvocation>>>,
    ) {
        let invocations = Arc::new(Mutex::new(Vec::new()));
        let runnable = Arc::new(RecordingHostRunnable {
            invocations: Arc::clone(&invocations),
            failure_detail: failure_detail.map(str::to_string),
        });
        (runnable, invocations)
    }

    #[tokio::test]
    async fn host_runnable_probe_matrix_reports_ready_only_when_registered() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let mut occurrence = sample_occurrence();
        occurrence.target_snapshot = host_runnable_target("nightly-report", None);

        // No runnable host configured on the surface.
        let adapter = host_runnable_adapter(service.clone(), None);
        let probe = adapter.probe_target(&occurrence).await.expect("probe");
        let TargetProbeOutcome::Missing { detail } = probe else {
            panic!("expected missing probe without a runnable host, got {probe:?}");
        };
        assert!(
            detail
                .as_deref()
                .is_some_and(|detail| detail.contains("no runnable registry")),
            "missing detail should explain the absent registry: {detail:?}"
        );

        // A registry is configured but the named runnable is not registered.
        let (runnable, _invocations) = recording_runnable(None);
        let adapter = host_runnable_adapter(
            service.clone(),
            Some(registry_with("other-runnable", runnable)),
        );
        let probe = adapter.probe_target(&occurrence).await.expect("probe");
        let TargetProbeOutcome::Missing { detail } = probe else {
            panic!("expected missing probe for unregistered runnable, got {probe:?}");
        };
        assert!(
            detail
                .as_deref()
                .is_some_and(|detail| detail.contains("not registered")),
            "missing detail should name the unregistered runnable: {detail:?}"
        );

        // The named runnable is registered.
        let (runnable, _invocations) = recording_runnable(None);
        let adapter =
            host_runnable_adapter(service, Some(registry_with("nightly-report", runnable)));
        let probe = adapter.probe_target(&occurrence).await.expect("probe");
        assert!(matches!(probe, TargetProbeOutcome::Ready));
    }

    #[tokio::test]
    async fn host_runnable_delivery_without_registry_fails_target_missing() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let adapter = host_runnable_adapter(ScheduleService::new(store), None);
        let mut occurrence = sample_occurrence();
        occurrence.target_snapshot = host_runnable_target("nightly-report", None);

        let delivery_identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let dispatch = adapter
            .deliver_occurrence(&occurrence, &delivery_identity)
            .await
            .expect("delivery dispatch");
        let terminal = dispatch.completion.await.expect("delivery terminal");

        assert_eq!(terminal.phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            terminal.delivery_failure_reason,
            Some(DeliveryFailureReason::TargetMissing)
        );
        assert!(
            terminal
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("no runnable registry")),
            "failure detail should explain the absent registry: {:?}",
            terminal.detail
        );
    }

    #[tokio::test]
    async fn host_runnable_delivery_unregistered_fails_target_missing() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let (runnable, invocations) = recording_runnable(None);
        let adapter = host_runnable_adapter(
            ScheduleService::new(store),
            Some(registry_with("other-runnable", runnable)),
        );
        let mut occurrence = sample_occurrence();
        occurrence.target_snapshot = host_runnable_target("nightly-report", None);

        let delivery_identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let dispatch = adapter
            .deliver_occurrence(&occurrence, &delivery_identity)
            .await
            .expect("delivery dispatch");
        let terminal = dispatch.completion.await.expect("delivery terminal");

        assert_eq!(terminal.phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            terminal.delivery_failure_reason,
            Some(DeliveryFailureReason::TargetMissing)
        );
        assert!(
            invocations.lock().expect("invocation lock").is_empty(),
            "an unregistered runnable must never be invoked"
        );
    }

    #[tokio::test]
    async fn host_runnable_delivery_success_completes_with_typed_invocation() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let (runnable, invocations) = recording_runnable(None);
        let adapter = host_runnable_adapter(
            ScheduleService::new(store),
            Some(registry_with("nightly-report", runnable)),
        );
        let mut occurrence = sample_occurrence();
        occurrence.target_snapshot = host_runnable_target("nightly-report", Some(r#"{"depth":3}"#));

        let delivery_identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let dispatch = adapter
            .deliver_occurrence(&occurrence, &delivery_identity)
            .await
            .expect("delivery dispatch");
        assert_eq!(
            dispatch.receipt.stage,
            DeliveryReceiptStage::DispatchAccepted
        );
        assert_eq!(
            dispatch.receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionAccepted)
        );
        assert_eq!(
            dispatch.correlation_id.as_deref(),
            Some(delivery_identity.correlation_id.as_str())
        );
        let terminal = dispatch.completion.await.expect("delivery terminal");

        assert_eq!(terminal.phase, OccurrencePhase::Completed);
        assert_eq!(terminal.delivery_failure_reason, None);

        let recorded = invocations.lock().expect("invocation lock");
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].occurrence_id, occurrence.occurrence_id);
        assert_eq!(recorded[0].schedule_id, occurrence.schedule_id);
        assert_eq!(
            recorded[0].delivery_idempotency_key,
            delivery_identity.idempotency_key
        );
        assert_eq!(recorded[0].runnable.as_str(), "nightly-report");
        assert_eq!(recorded[0].trigger_time, occurrence.due_at_utc);
        assert_eq!(
            recorded[0]
                .params
                .as_deref()
                .map(serde_json::value::RawValue::get),
            Some(r#"{"depth":3}"#)
        );
    }

    #[tokio::test]
    async fn host_runnable_delivery_missing_evidence_defers_to_occurrence_recovery() {
        struct Deferred;

        #[async_trait]
        impl HostRunnable for Deferred {
            async fn run(
                &self,
                _invocation: HostRunnableInvocation,
            ) -> Result<HostRunnableOutcome, HostRunnableError> {
                Err(HostRunnableError::DeliveryRepairDeferred {
                    detail: "awaiting admission".into(),
                })
            }
        }

        let adapter = host_runnable_adapter(
            ScheduleService::new(Arc::new(meerkat_schedule::MemoryScheduleStore::new())),
            Some(registry_with("nightly-report", Arc::new(Deferred))),
        );
        let mut occurrence = sample_occurrence();
        occurrence.target_snapshot = host_runnable_target("nightly-report", None);
        let delivery_identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let dispatch = adapter
            .deliver_occurrence(&occurrence, &delivery_identity)
            .await
            .expect("delivery dispatch");
        assert!(matches!(
            dispatch.completion.await,
            Err(ScheduleDomainError::DeliveryRepairDeferred { detail }) if detail == "awaiting admission"
        ));
    }

    #[tokio::test]
    async fn host_runnable_delivery_callback_error_maps_to_runtime_rejected() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let (runnable, _invocations) = recording_runnable(Some("downstream export failed"));
        let adapter = host_runnable_adapter(
            ScheduleService::new(store),
            Some(registry_with("nightly-report", runnable)),
        );
        let mut occurrence = sample_occurrence();
        occurrence.target_snapshot = host_runnable_target("nightly-report", None);

        let delivery_identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let dispatch = adapter
            .deliver_occurrence(&occurrence, &delivery_identity)
            .await
            .expect("delivery dispatch");
        let terminal = dispatch.completion.await.expect("delivery terminal");

        assert_eq!(terminal.phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            terminal.delivery_failure_reason,
            Some(DeliveryFailureReason::RuntimeRejected)
        );
        assert!(
            terminal
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("downstream export failed")),
            "failure detail should carry the callback error: {:?}",
            terminal.detail
        );
    }

    async fn wait_for_occurrence_phase(
        service: &ScheduleService,
        schedule_id: &meerkat_schedule::ScheduleId,
        expected_phase: OccurrencePhase,
    ) -> Occurrence {
        for _ in 0..50 {
            let occurrences = service
                .list_occurrences(schedule_id)
                .await
                .expect("list occurrences");
            if let Some(occurrence) = occurrences
                .into_iter()
                .find(|occurrence| occurrence.phase == expected_phase)
            {
                return occurrence;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for occurrence phase {expected_phase:?}");
    }

    async fn create_host_runnable_schedule(
        service: &ScheduleService,
        name: &str,
        params: Option<&str>,
    ) -> meerkat_schedule::Schedule {
        service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some(format!("host-runnable-{name}")),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() - ChronoDuration::seconds(1),
                },
                target: host_runnable_target(name, params),
                misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                overlap_policy: meerkat_schedule::OverlapPolicy::AllowConcurrent,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("host runnable schedule create should pass public api validation")
    }

    fn host_runnable_driver(
        service: ScheduleService,
        store: Arc<dyn ScheduleStore>,
        adapter: Arc<SharedScheduleTargetAdapter>,
    ) -> ScheduleDriver {
        ScheduleDriver::new(
            service,
            store,
            adapter.clone(),
            adapter,
            "host-runnable-driver",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: ChronoDuration::seconds(30),
            },
        )
    }

    #[tokio::test]
    async fn host_runnable_schedule_completes_through_real_driver_tick() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule =
            create_host_runnable_schedule(&service, "nightly-report", Some(r#"{"depth":3}"#)).await;

        let (runnable, invocations) = recording_runnable(None);
        let adapter = Arc::new(host_runnable_adapter(
            service.clone(),
            Some(registry_with("nightly-report", runnable)),
        ));
        let driver = host_runnable_driver(service.clone(), store.clone(), adapter);

        let report = driver.tick_once().await.expect("driver tick");
        assert_eq!(report.claimed_occurrences, 1);

        let occurrence =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Completed)
                .await;
        assert_eq!(occurrence.failure_class, None);

        // Occurrence lifecycle parity with session/mob targets: the driver
        // records the dispatch receipt and the terminal completion receipt
        // through the occurrence authority.
        let receipts = store
            .list_receipts(&occurrence.occurrence_id)
            .await
            .expect("receipts");
        assert!(
            receipts
                .iter()
                .any(|receipt| receipt.stage == DeliveryReceiptStage::DispatchStarted),
            "dispatch receipt should be recorded"
        );
        assert_eq!(
            receipts.last().map(|receipt| receipt.stage),
            Some(DeliveryReceiptStage::Completed),
            "terminal receipt should record completion"
        );

        let recorded = invocations.lock().expect("invocation lock");
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].occurrence_id, occurrence.occurrence_id);
        assert_eq!(recorded[0].schedule_id, schedule.schedule_id);
    }

    #[tokio::test]
    async fn host_runnable_schedule_failure_records_runtime_rejected_through_driver() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = create_host_runnable_schedule(&service, "nightly-report", None).await;

        let (runnable, _invocations) = recording_runnable(Some("downstream export failed"));
        let adapter = Arc::new(host_runnable_adapter(
            service.clone(),
            Some(registry_with("nightly-report", runnable)),
        ));
        let driver = host_runnable_driver(service.clone(), store.clone(), adapter);

        driver.tick_once().await.expect("driver tick");

        let occurrence = wait_for_occurrence_phase(
            &service,
            &schedule.schedule_id,
            OccurrencePhase::DeliveryFailed,
        )
        .await;
        assert_eq!(
            occurrence.failure_class,
            Some(OccurrenceFailureClass::RuntimeRejected)
        );

        let receipts = store
            .list_receipts(&occurrence.occurrence_id)
            .await
            .expect("receipts");
        let last_receipt = receipts.last().expect("terminal receipt");
        assert_eq!(last_receipt.stage, DeliveryReceiptStage::DeliveryFailed);
        assert_eq!(
            last_receipt.failure_class,
            Some(OccurrenceFailureClass::RuntimeRejected)
        );
        assert!(
            last_receipt
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("downstream export failed")),
            "terminal receipt should carry the callback failure detail: {:?}",
            last_receipt.detail
        );
    }

    #[tokio::test]
    async fn host_runnable_schedule_without_registry_misfires_through_driver() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = create_host_runnable_schedule(&service, "nightly-report", None).await;

        let adapter = Arc::new(host_runnable_adapter(service.clone(), None));
        let driver = host_runnable_driver(service.clone(), store.clone(), adapter);

        driver.tick_once().await.expect("driver tick");

        // MissingTargetPolicy::MarkMisfired: the probe reports Missing, the
        // occurrence authority classifies the misfire — same machine path as
        // missing session/mob targets.
        let occurrence =
            wait_for_occurrence_phase(&service, &schedule.schedule_id, OccurrencePhase::Misfired)
                .await;
        assert_eq!(
            occurrence.failure_class,
            Some(OccurrenceFailureClass::TargetMissing)
        );
    }

    /// A session host with a fixed identity judgement whose lifetime a test
    /// watches through a `Weak` of `_alive`.
    struct FixedIdentityHost {
        _alive: Arc<()>,
        identity: TargetProbeOutcome,
    }

    #[async_trait]
    impl SurfaceScheduleSessionHost for FixedIdentityHost {
        async fn probe_session_target(
            &self,
            _binding: &SessionTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            Ok(TargetProbeOutcome::Ready)
        }

        async fn probe_identity_target(
            &self,
            _binding: &IdentityTargetBinding,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            Ok(self.identity.clone())
        }

        async fn materialize_session(
            &self,
            _occurrence: &Occurrence,
            _create: &SessionMaterializationSpec,
        ) -> Result<SessionId, ScheduleDomainError> {
            Err(ScheduleDomainError::Internal(
                "delivery is out of scope for this test".to_string(),
            ))
        }

        async fn deliver_prompt(
            &self,
            _session_id: &SessionId,
            _occurrence: &Occurrence,
            _identity: &ScheduleDeliveryIdentity,
            _dispatch: ScheduledPromptDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            Err(ScheduleDomainError::Internal(
                "delivery is out of scope for this test".to_string(),
            ))
        }

        async fn deliver_event(
            &self,
            _session_id: &SessionId,
            _occurrence: &Occurrence,
            _identity: &ScheduleDeliveryIdentity,
            _dispatch: ScheduledEventDispatch,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            Err(ScheduleDomainError::Internal(
                "delivery is out of scope for this test".to_string(),
            ))
        }
    }

    /// Install agent schedule tools on `service` (as a factory builder's
    /// `default_schedule_tools` slot holds them), spawn a host whose session
    /// host vouches for every identity, and stop that host. Returns the tools
    /// and a watch on the stopped host's session host.
    async fn stop_a_host_under_installed_tools(
        service: &ScheduleService,
    ) -> (
        meerkat_schedule::ScheduleToolDispatcher,
        std::sync::Weak<()>,
    ) {
        let tools = meerkat_schedule::ScheduleToolDispatcher::new(service.clone());
        let alive = Arc::new(());
        let watch = Arc::downgrade(&alive);
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(FixedIdentityHost {
            _alive: alive,
            identity: TargetProbeOutcome::Ready,
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = Arc::new(SharedScheduleTargetAdapter::new(
            service.clone(),
            session_host,
            mob_host,
        ));
        spawn_schedule_host(service.clone(), adapter, "stopped-host")
            .shutdown()
            .await;
        (tools, watch)
    }

    fn memory_schedule_service() -> ScheduleService {
        ScheduleService::new(
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>
        )
    }

    /// Schedule tools installed on a builder hold a clone of the service, and
    /// the session service owns that builder. Once the host has stopped they
    /// must not keep its session host (and through it the session service)
    /// alive, so an embedder needs no manual clear after teardown.
    #[tokio::test]
    async fn a_stopped_schedule_host_releases_its_session_host_under_installed_tools() {
        let service = memory_schedule_service();
        let (tools, watch) = stop_a_host_under_installed_tools(&service).await;
        let released = tokio::time::timeout(Duration::from_secs(5), async {
            while watch.upgrade().is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            released.is_ok(),
            "the stopped host's session host is still owned through the schedule tools"
        );
        drop(tools);
    }

    /// After its host has stopped, an identity-target create through the
    /// installed tools is a typed unavailable result, never a judgement by
    /// the stopped host.
    #[tokio::test]
    async fn installed_schedule_tools_report_a_stopped_host_as_unavailable() {
        use meerkat_core::AgentToolDispatcher;

        let service = memory_schedule_service();
        let (tools, _watch) = stop_a_host_under_installed_tools(&service).await;
        let arguments = serde_json::to_string(&identity_create_request("domain:ops"))
            .expect("encode create arguments");
        let raw =
            serde_json::value::RawValue::from_string(arguments).expect("encode tool arguments");
        let error = tools
            .dispatch(meerkat_core::ToolCallView {
                id: "create-after-teardown",
                name: "meerkat_schedule_create",
                args: raw.as_ref(),
            })
            .await
            .expect_err("no stopped host may judge an identity target");
        assert!(
            matches!(error, meerkat_core::ToolError::Unavailable { .. }),
            "expected a typed unavailable result, found {error:?}"
        );
    }

    /// A host attached after the first one stopped judges identity targets
    /// itself: the first attach no longer wins once its host is gone.
    #[tokio::test]
    async fn a_host_attached_after_teardown_judges_identity_targets() {
        let service = memory_schedule_service();
        let (_tools, _watch) = stop_a_host_under_installed_tools(&service).await;
        let refusing: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(FixedIdentityHost {
            _alive: Arc::new(()),
            identity: TargetProbeOutcome::Missing {
                detail: Some("unknown to the second host".to_string()),
            },
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let _second = SharedScheduleTargetAdapter::new(service.clone(), refusing, mob_host);
        let error = service
            .create(identity_create_request("domain:ops"))
            .await
            .expect_err("the second host refuses the identity");
        assert!(
            matches!(
                &error,
                ScheduleDomainError::InvalidSchedule(reason)
                    if reason.contains("unknown to the second host")
            ),
            "expected the second host's refusal, found {error:?}"
        );
    }

    /// Call one schedule tool through `tools` and decode its result.
    async fn call_schedule_tool(
        tools: &meerkat_schedule::ScheduleToolDispatcher,
        name: &str,
        arguments: &serde_json::Value,
    ) -> Result<serde_json::Value, meerkat_core::ToolError> {
        use meerkat_core::AgentToolDispatcher;

        let raw = serde_json::value::RawValue::from_string(arguments.to_string())
            .expect("encode tool arguments");
        let outcome = tools
            .dispatch(meerkat_core::ToolCallView {
                id: name,
                name,
                args: raw.as_ref(),
            })
            .await?;
        Ok(serde_json::from_str(&outcome.result.text_content()).expect("decode tool result"))
    }

    /// Teardown takes away only the identity judgement: tool calls that read
    /// or change the store alone keep working through the installed tools
    /// after the host has stopped.
    #[tokio::test]
    async fn installed_schedule_tools_keep_store_only_calls_after_teardown() {
        let service = memory_schedule_service();
        let (tools, _watch) = stop_a_host_under_installed_tools(&service).await;
        let schedule_id = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("after-teardown".to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() + ChronoDuration::days(1),
                },
                target: materialize_on_demand_target(),
                misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                overlap_policy: meerkat_schedule::OverlapPolicy::SkipIfRunning,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("a session target is never judged by a host")
            .schedule_id
            .to_string();
        let by_id = serde_json::json!({ "schedule_id": schedule_id });

        let listed = call_schedule_tool(&tools, "meerkat_schedule_list", &serde_json::json!({}))
            .await
            .expect("list keeps working after teardown");
        assert_eq!(
            listed["schedules"][0]["schedule_id"].as_str(),
            Some(schedule_id.as_str())
        );
        let fetched = call_schedule_tool(&tools, "meerkat_schedule_get", &by_id)
            .await
            .expect("get keeps working after teardown");
        assert_eq!(fetched["phase"].as_str(), Some("active"));
        let paused = call_schedule_tool(&tools, "meerkat_schedule_pause", &by_id)
            .await
            .expect("pause keeps working after teardown");
        assert_eq!(paused["phase"].as_str(), Some("paused"));
    }

    /// Two real hosts over one shared service: the earlier one judges
    /// identity targets while it runs, the later one judges once the earlier
    /// one has stopped, and with both stopped identity targets are refused as
    /// stopped.
    #[tokio::test]
    async fn two_hosts_over_one_service_judge_in_attach_order_and_hand_off() {
        let service = memory_schedule_service();
        let adapter = |identity: TargetProbeOutcome| {
            let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(FixedIdentityHost {
                _alive: Arc::new(()),
                identity,
            });
            let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
                "mob targets unsupported in this test",
            ));
            Arc::new(SharedScheduleTargetAdapter::new(
                service.clone(),
                session_host,
                mob_host,
            ))
        };
        let first = spawn_schedule_host(
            service.clone(),
            adapter(TargetProbeOutcome::Missing {
                detail: Some("unknown to the first host".to_string()),
            }),
            "first-host",
        );
        let second = spawn_schedule_host(
            service.clone(),
            adapter(TargetProbeOutcome::Ready),
            "second-host",
        );

        let refused = service
            .create(identity_create_request("domain:ops"))
            .await
            .expect_err("the first host judges while it runs");
        assert!(
            matches!(
                &refused,
                ScheduleDomainError::InvalidSchedule(reason)
                    if reason.contains("unknown to the first host")
            ),
            "expected the first host's refusal, found {refused:?}"
        );

        first.shutdown().await;
        service
            .create(identity_create_request("domain:ops"))
            .await
            .expect("the second host judges once the first has stopped");

        second.shutdown().await;
        let stopped = service
            .create(identity_create_request("domain:ops"))
            .await
            .expect_err("no running host is left to judge");
        assert!(
            matches!(stopped, ScheduleDomainError::DriverStopped),
            "expected DriverStopped, found {stopped:?}"
        );
    }

    fn mandate_agent(name: &str) -> meerkat_core::PrincipalRef {
        meerkat_core::PrincipalRef::new(meerkat_core::PrincipalKind::PersonalAgent, name)
            .expect("agent principal")
    }

    /// A governed host's agent; the adapter only reads it, and the session
    /// host (not under test here) binds it.
    struct FixedAgentBinding(meerkat_core::PrincipalRef);

    #[async_trait]
    impl ScheduledSessionAgentBinding for FixedAgentBinding {
        fn agent(&self) -> &meerkat_core::PrincipalRef {
            &self.0
        }

        async fn bind_scheduled_session(
            &self,
            _machine: &meerkat_runtime::MeerkatMachine,
            _session_id: &SessionId,
            _configured_servers: &[meerkat_core::McpServerConfig],
        ) -> Result<(), ScheduleDomainError> {
            Ok(())
        }
    }

    struct CountingMaterializeHost {
        materialize_calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl SurfaceScheduleSessionHost for CountingMaterializeHost {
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
            self.materialize_calls.fetch_add(1, Ordering::SeqCst);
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

    /// The planned occurrence of one due materialize-on-demand schedule
    /// created through `service` (so with `service`'s commissioning agent).
    async fn planned_commissioned_occurrence(service: &ScheduleService) -> Occurrence {
        planned_commissioned_occurrence_due_at(
            service,
            chrono::Utc::now() - ChronoDuration::seconds(1),
            materialize_on_demand_target(),
        )
        .await
    }

    async fn dispatch_commissioned_occurrence(service: &ScheduleService) -> Occurrence {
        let planned = planned_commissioned_occurrence(service).await;
        start_materializing_dispatch(service, &planned).await
    }

    async fn planned_commissioned_occurrence_due_at(
        service: &ScheduleService,
        due_at_utc: chrono::DateTime<chrono::Utc>,
        target: TargetBinding,
    ) -> Occurrence {
        let schedule = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("commissioned".to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Once { due_at_utc },
                target,
                misfire_policy: meerkat_schedule::MisfirePolicy::Skip,
                overlap_policy: meerkat_schedule::OverlapPolicy::AllowConcurrent,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::Skip,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("schedule create");
        service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list occurrences")
            .into_iter()
            .next()
            .expect("planned occurrence")
    }

    /// Deliver `occurrence` through an adapter over `host_service`, bound to
    /// `host_agent` when given: the terminal's phase, failure reason and
    /// detail, and how many sessions the host materialized.
    async fn deliver_under_host_agent(
        host_service: ScheduleService,
        host_agent: Option<meerkat_core::PrincipalRef>,
        occurrence: &Occurrence,
    ) -> (
        OccurrencePhase,
        Option<DeliveryFailureReason>,
        Option<String>,
        usize,
    ) {
        let materialize_calls = Arc::new(AtomicUsize::new(0));
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(CountingMaterializeHost {
            materialize_calls: Arc::clone(&materialize_calls),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        let adapter = SharedScheduleTargetAdapter::new(host_service, session_host, mob_host);
        let adapter = match host_agent {
            Some(agent) => adapter.with_session_agent_binding(Arc::new(FixedAgentBinding(agent))),
            None => adapter,
        };
        let identity = ScheduleDeliveryIdentity::for_occurrence(occurrence);
        let dispatch = adapter
            .deliver_occurrence(occurrence, &identity)
            .await
            .expect("delivery dispatch");
        assert_eq!(
            dispatch.correlation_id.as_deref(),
            Some(identity.correlation_id.as_str())
        );
        let terminal = dispatch.completion.await.expect("delivery completion");
        (
            terminal.phase,
            terminal.delivery_failure_reason,
            terminal.detail,
            materialize_calls.load(Ordering::SeqCst),
        )
    }

    /// `occurrence` as the adapter is handed it from a store that holds a
    /// create spec written before a write was held to the spec's rules: the
    /// spec of its target, changed by `write`. A write through the service
    /// refuses such a spec, so it is put on the occurrence itself.
    fn with_stored_create_spec(
        mut occurrence: Occurrence,
        write: impl FnOnce(&mut SessionMaterializationSpec),
    ) -> Occurrence {
        let TargetBinding::Session(binding) = &mut occurrence.target_snapshot else {
            panic!("expected a session target binding");
        };
        let SessionTargetBinding::MaterializeOnDemandSession { create, .. } = binding.as_mut()
        else {
            panic!("expected a session created on demand");
        };
        write(create);
        occurrence
    }

    /// THE STORED SPEC IS JUDGED AT THE FIRE, WHOEVER WROTE IT. A fire
    /// builds no session from a stored create spec that carries a label, a
    /// peer-metadata label or an app-context key the host reserves, a comms
    /// name of a mob member's form, or a realm where the host states none
    /// of its own. The occurrence ends `DeliveryFailed` as
    /// `target_materialization_failed`, its detail names the member, the
    /// session host is not asked to build anything, and the schedule
    /// stays. A stored spec with members of its own (a plain comms name,
    /// ordinary labels, peer metadata and app context) builds as before.
    #[tokio::test]
    async fn a_fire_builds_no_session_from_a_stored_spec_with_a_reserved_member() {
        let cases: [(&str, &str, fn(&mut SessionMaterializationSpec)); 10] = [
            ("the label mob_id", "mob_id", |spec| {
                spec.labels.insert("mob_id".into(), "ops".into());
            }),
            ("the label agent_identity", "agent_identity", |spec| {
                spec.labels.insert("agent_identity".into(), "w1".into());
            }),
            ("a reserved label in another letter case", "Role", |spec| {
                spec.labels.insert("Role".into(), "worker".into());
            }),
            ("the label profile_name", "profile_name", |spec| {
                spec.labels.insert("profile_name".into(), "worker".into());
            }),
            (
                "the peer-metadata label profile_name in another letter case",
                "Profile_Name",
                |spec| {
                    spec.peer_meta = Some(
                        meerkat_core::PeerMeta::default().with_label("Profile_Name", "worker"),
                    );
                },
            ),
            (
                "a label of the reserved namespace",
                "meerkat.runtime_id",
                |spec| {
                    spec.labels
                        .insert("meerkat.runtime_id".into(), "r-1".into());
                },
            ),
            ("a reserved peer-metadata label", "meerkat_id", |spec| {
                spec.peer_meta =
                    Some(meerkat_core::PeerMeta::default().with_label("meerkat_id", "w1"));
            }),
            (
                "an app-context key of the reserved namespace",
                "meerkat.runtime_id",
                |spec| {
                    spec.app_context = Some(serde_json::json!({ "meerkat.runtime_id": "r-1" }));
                },
            ),
            (
                "a comms name of a mob member's form",
                "comms_name",
                |spec| {
                    spec.comms_name = Some("ops/worker/w1".into());
                },
            ),
            (
                "a realm, where the host states none of its own",
                "realm_id",
                |spec| {
                    spec.realm_id = Some("another".into());
                },
            ),
        ];
        for (case, member, write) in cases {
            let store =
                Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
            let service = ScheduleService::new(store);
            let planned = dispatch_commissioned_occurrence(&service).await;
            let occurrence = with_stored_create_spec(planned.clone(), write);

            let (phase, reason, detail, materialized) =
                deliver_under_host_agent(service.clone(), None, &occurrence).await;

            assert_eq!(
                (phase, reason),
                (
                    OccurrencePhase::DeliveryFailed,
                    Some(DeliveryFailureReason::TargetMaterializationFailed)
                ),
                "{case}: {detail:?}"
            );
            assert!(
                detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains(member)),
                "{case}: the detail names the member: {detail:?}"
            );
            assert_eq!(materialized, 0, "{case}: no session is built");
            let schedule = service
                .get(&planned.schedule_id)
                .await
                .expect("the schedule stays");
            assert_ne!(
                schedule.phase,
                meerkat_schedule::SchedulePhase::Deleted,
                "{case}: the schedule is not deleted"
            );
        }

        // Members of its own: built as before.
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let planned = dispatch_commissioned_occurrence(&service).await;
        let occurrence = with_stored_create_spec(planned, |spec| {
            spec.comms_name = Some("scheduled-worker".into());
            spec.labels.insert("team".into(), "infra".into());
            spec.peer_meta = Some(meerkat_core::PeerMeta::default().with_label("lang", "rust"));
            spec.app_context = Some(serde_json::json!({ "client_ref": "r-1" }));
        });
        let (phase, reason, detail, materialized) =
            deliver_under_host_agent(service, None, &occurrence).await;
        assert_eq!(
            (phase, reason, materialized),
            (OccurrencePhase::Completed, None, 1),
            "a spec with members of its own builds: {detail:?}"
        );
    }

    /// THE SESSION A SCHEDULE CREATES STANDS IN THE SCHEDULE'S OWN REALM:
    /// the realm the host's schedule service stands in. A stored spec that
    /// names another realm builds no session, whoever wrote it; one that
    /// names that realm, and one that names none, build as before. Where
    /// the host states no realm, a spec that names none still builds, and
    /// one that names any is not built: nothing shows it to be the
    /// schedule's own.
    #[tokio::test]
    async fn a_fire_builds_a_session_only_in_the_schedules_own_realm() {
        let realm = |slug: &str| meerkat_core::RealmId::parse(slug).expect("realm id");
        for (case, stated, named, built) in [
            ("none named, a realm stated", Some("home"), None, true),
            (
                "the schedule's own realm named",
                Some("home"),
                Some("home"),
                true,
            ),
            ("another realm named", Some("home"), Some("another"), false),
            ("none named, none stated", None, None, true),
            ("a realm named, none stated", None, Some("home"), false),
        ] {
            let store =
                Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
            let service = ScheduleService::new(store);
            service.stand_in_realm(stated.map(realm));
            let planned = dispatch_commissioned_occurrence(&service).await;
            let occurrence = with_stored_create_spec(planned.clone(), |spec| {
                spec.realm_id = named.map(str::to_string);
            });

            let (phase, reason, detail, materialized) =
                deliver_under_host_agent(service.clone(), None, &occurrence).await;

            if built {
                assert_eq!(
                    (phase, reason, materialized),
                    (OccurrencePhase::Completed, None, 1),
                    "{case}: {detail:?}"
                );
            } else {
                assert_eq!(
                    (phase, reason, materialized),
                    (
                        OccurrencePhase::DeliveryFailed,
                        Some(DeliveryFailureReason::TargetMaterializationFailed),
                        0
                    ),
                    "{case}: {detail:?}"
                );
                assert!(
                    detail
                        .as_deref()
                        .is_some_and(|detail| detail.contains("realm_id")),
                    "{case}: the detail names the member: {detail:?}"
                );
                assert!(
                    service.get(&planned.schedule_id).await.is_ok(),
                    "{case}: the schedule stays"
                );
            }
        }
    }

    /// A session host that keeps the realm of each create spec it is asked
    /// to build a session from.
    struct RealmKeepingHost {
        asked: Arc<std::sync::Mutex<Vec<Option<String>>>>,
    }

    #[async_trait]
    impl SurfaceScheduleSessionHost for RealmKeepingHost {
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
            self.asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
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

    /// A SPEC IS HANDED ON AS STORED. The session host is asked to build
    /// from the create spec as the schedule stores it. A spec that names no
    /// realm reaches it naming none, whether or not the service states a
    /// realm: what such a session is built with stays the session host's to
    /// say, as before, and the schedule's realm is not written into the
    /// spec. A spec that names the schedule's own realm reaches it naming
    /// that realm.
    #[tokio::test]
    async fn a_spec_that_names_no_realm_is_handed_on_as_stored() {
        let realm = |slug: &str| meerkat_core::RealmId::parse(slug).expect("realm id");
        for (case, stated, named, handed) in [
            ("none named, a realm stated", Some("home"), None, None),
            (
                "the schedule's own realm named",
                Some("home"),
                Some("home"),
                Some("home"),
            ),
            ("none named, none stated", None, None, None),
        ] {
            let store =
                Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
            let service = ScheduleService::new(store);
            service.stand_in_realm(stated.map(realm));
            let planned = dispatch_commissioned_occurrence(&service).await;
            let occurrence = with_stored_create_spec(planned, |spec| {
                spec.realm_id = named.map(str::to_string);
            });
            let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
            let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(RealmKeepingHost {
                asked: Arc::clone(&asked),
            });
            let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
                "mob targets unsupported in this test",
            ));
            let adapter = SharedScheduleTargetAdapter::new(service, session_host, mob_host);
            let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);

            let dispatch = adapter
                .deliver_occurrence(&occurrence, &identity)
                .await
                .expect("delivery dispatch");
            let terminal = dispatch.completion.await.expect("delivery completion");

            assert_eq!(
                terminal.phase,
                OccurrencePhase::Completed,
                "{case}: {:?}",
                terminal.detail
            );
            assert_eq!(
                *asked
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                vec![handed.map(str::to_string)],
                "{case}: the realm the session host is asked to build in"
            );
        }
    }

    /// A LABEL THE HOST KEEPS BUILDS NO SESSION AT THE FIRE. A stored create
    /// spec that carries a label the host's schedule service keeps for
    /// itself, as a label or as a label of the peer metadata, in any letter
    /// case, builds no session: the occurrence ends `DeliveryFailed` as
    /// `target_materialization_failed`, its detail names the key as the
    /// spec writes it, and the session host is not asked to build anything.
    /// On a host that kept no label the same spec builds.
    #[tokio::test]
    async fn a_fire_builds_no_session_from_a_stored_spec_with_a_label_the_host_keeps() {
        let cases: [(&str, &str, fn(&mut SessionMaterializationSpec)); 3] = [
            ("the kept label", "desk.owner", |spec| {
                spec.labels.insert("desk.owner".into(), "someone".into());
            }),
            (
                "the kept label in another letter case",
                "Desk.Owner",
                |spec| {
                    spec.labels.insert("Desk.Owner".into(), "someone".into());
                },
            ),
            (
                "the kept label among the peer metadata's labels",
                "desk.owner",
                |spec| {
                    spec.peer_meta =
                        Some(meerkat_core::PeerMeta::default().with_label("desk.owner", "someone"));
                },
            ),
        ];
        for (case, key, write) in cases {
            for kept in [true, false] {
                let store = Arc::new(meerkat_schedule::MemoryScheduleStore::new())
                    as Arc<dyn ScheduleStore>;
                let service = ScheduleService::new(store);
                let planned = dispatch_commissioned_occurrence(&service).await;
                if kept {
                    service.reserve_session_label("desk.owner");
                }
                let occurrence = with_stored_create_spec(planned, write);

                let (phase, reason, detail, materialized) =
                    deliver_under_host_agent(service, None, &occurrence).await;

                if kept {
                    assert_eq!(
                        (phase, reason, materialized),
                        (
                            OccurrencePhase::DeliveryFailed,
                            Some(DeliveryFailureReason::TargetMaterializationFailed),
                            0
                        ),
                        "{case}: {detail:?}"
                    );
                    assert!(
                        detail.as_deref().is_some_and(|detail| detail.contains(key)),
                        "{case}: the detail names the key: {detail:?}"
                    );
                } else {
                    assert_eq!(
                        (phase, reason, materialized),
                        (OccurrencePhase::Completed, None, 1),
                        "{case}, on a host that kept no label: {detail:?}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn governed_host_fires_a_schedule_its_own_agent_commissioned() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new_commissioned(store, mandate_agent("agent-a"));
        let occurrence = dispatch_commissioned_occurrence(&service).await;

        let (phase, reason, _detail, materialized) =
            deliver_under_host_agent(service, Some(mandate_agent("agent-a")), &occurrence).await;

        assert_eq!(phase, OccurrencePhase::Completed);
        assert_eq!(reason, None);
        assert_eq!(materialized, 1);
    }

    #[tokio::test]
    async fn governed_host_refuses_a_schedule_another_agent_commissioned() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let commissioning =
            ScheduleService::new_commissioned(Arc::clone(&store), mandate_agent("agent-b"));
        let occurrence = dispatch_commissioned_occurrence(&commissioning).await;
        let host_service = ScheduleService::new_commissioned(store, mandate_agent("agent-a"));

        let (phase, reason, detail, materialized) =
            deliver_under_host_agent(host_service, Some(mandate_agent("agent-a")), &occurrence)
                .await;

        assert_eq!(phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            reason,
            Some(DeliveryFailureReason::ScheduleMandateUnavailable)
        );
        assert!(
            detail
                .as_deref()
                .is_some_and(|detail| detail.contains("agent-b") && detail.contains("agent-a")),
            "the refusal names both agents: {detail:?}"
        );
        assert_eq!(materialized, 0, "a refused fire materializes no session");
    }

    /// A schedule recorded before commissioning agents existed (or by an
    /// ungoverned host) is refused by a governed host: fail closed.
    #[tokio::test]
    async fn governed_host_refuses_a_schedule_recorded_without_an_agent() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let occurrence =
            dispatch_commissioned_occurrence(&ScheduleService::new(Arc::clone(&store))).await;
        let host_service = ScheduleService::new_commissioned(store, mandate_agent("agent-a"));

        let (phase, reason, detail, materialized) =
            deliver_under_host_agent(host_service, Some(mandate_agent("agent-a")), &occurrence)
                .await;

        assert_eq!(phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            reason,
            Some(DeliveryFailureReason::ScheduleMandateUnavailable)
        );
        assert!(
            detail
                .as_deref()
                .is_some_and(|detail| detail.contains("records no commissioning agent")),
            "the refusal says the schedule records no agent: {detail:?}"
        );
        assert_eq!(materialized, 0);
    }

    /// A host whose service commissions schedules for an agent, composed
    /// without that agent's binding, fires none: it cannot bind the agent.
    #[tokio::test]
    async fn commissioned_service_without_a_binding_fires_no_schedule() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new_commissioned(store, mandate_agent("agent-a"));
        let occurrence = dispatch_commissioned_occurrence(&service).await;

        let (phase, reason, _detail, materialized) =
            deliver_under_host_agent(service, None, &occurrence).await;

        assert_eq!(phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            reason,
            Some(DeliveryFailureReason::ScheduleMandateUnavailable)
        );
        assert_eq!(materialized, 0);
    }

    #[tokio::test]
    async fn ungoverned_host_fires_schedules_unchecked() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store);
        let occurrence = dispatch_commissioned_occurrence(&service).await;

        let (phase, reason, _detail, materialized) =
            deliver_under_host_agent(service, None, &occurrence).await;

        assert_eq!(phase, OccurrencePhase::Completed);
        assert_eq!(reason, None);
        assert_eq!(materialized, 1);
    }

    /// Through the real driver and the generated occurrence authority, a
    /// refused fire is durably `DeliveryFailed` with the typed
    /// `schedule_mandate_unavailable` class on the occurrence and its
    /// terminal receipt, and the target never runs.
    #[tokio::test]
    async fn refused_mandate_records_schedule_mandate_unavailable_through_driver() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let commissioning =
            ScheduleService::new_commissioned(Arc::clone(&store), mandate_agent("agent-b"));
        let schedule = create_host_runnable_schedule(&commissioning, "nightly-report", None).await;
        assert_eq!(
            schedule.config.commissioning_agent,
            Some(mandate_agent("agent-b"))
        );

        let host_service =
            ScheduleService::new_commissioned(Arc::clone(&store), mandate_agent("agent-a"));
        let (runnable, invocations) = recording_runnable(None);
        let adapter = Arc::new(
            host_runnable_adapter(
                host_service.clone(),
                Some(registry_with("nightly-report", runnable)),
            )
            .with_session_agent_binding(Arc::new(FixedAgentBinding(mandate_agent("agent-a")))),
        );
        let driver = host_runnable_driver(host_service.clone(), Arc::clone(&store), adapter);

        driver.tick_once().await.expect("driver tick");

        let occurrence = wait_for_occurrence_phase(
            &host_service,
            &schedule.schedule_id,
            OccurrencePhase::DeliveryFailed,
        )
        .await;
        assert_eq!(
            occurrence.failure_class,
            Some(OccurrenceFailureClass::ScheduleMandateUnavailable)
        );
        let receipts = store
            .list_receipts(&occurrence.occurrence_id)
            .await
            .expect("receipts");
        let last_receipt = receipts.last().expect("terminal receipt");
        assert_eq!(last_receipt.stage, DeliveryReceiptStage::DeliveryFailed);
        assert_eq!(
            last_receipt.failure_class,
            Some(OccurrenceFailureClass::ScheduleMandateUnavailable)
        );
        assert!(
            invocations.lock().expect("invocation lock").is_empty(),
            "a refused fire never runs its target"
        );
    }

    /// Plan against a target that already carries an earlier fire's
    /// binding. No pending occurrence authorizes a new materialization.
    async fn planned_bound_occurrence(
        service: &ScheduleService,
        due_at_utc: chrono::DateTime<chrono::Utc>,
    ) -> Occurrence {
        let mut target = materialize_on_demand_target();
        let session = SessionId::new();
        assert!(target.bind_materialized_session(&session));
        let pending = planned_commissioned_occurrence_due_at(service, due_at_utc, target).await;
        assert_eq!(pending.phase, OccurrencePhase::Pending);
        assert_eq!(
            bound_target_session_id(&pending.target_snapshot),
            Some(session)
        );
        pending
    }

    /// An adapter over `host_service` for a governed host acting as `agent`,
    /// whose session host counts materializations into `materialize_calls`.
    fn governed_counting_adapter(
        host_service: ScheduleService,
        agent: &str,
        materialize_calls: &Arc<AtomicUsize>,
    ) -> Arc<SharedScheduleTargetAdapter> {
        let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(CountingMaterializeHost {
            materialize_calls: Arc::clone(materialize_calls),
        });
        let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(NoopScheduleMobHost::new(
            "mob targets unsupported in this test",
        ));
        Arc::new(
            SharedScheduleTargetAdapter::new(host_service, session_host, mob_host)
                .with_session_agent_binding(Arc::new(FixedAgentBinding(mandate_agent(agent)))),
        )
    }

    /// A governed host refuses a fire whose materialize-on-demand target an
    /// earlier fire bound. The refusal names that bound session, as every
    /// dispatch for the occurrence must, so the driver records it: the
    /// occurrence ends `DeliveryFailed` with `schedule_mandate_unavailable` in
    /// one tick, and the tick does not fail.
    #[tokio::test]
    async fn refused_mandate_on_a_bound_target_ends_the_occurrence_in_one_tick() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let commissioning =
            ScheduleService::new_commissioned(Arc::clone(&store), mandate_agent("agent-b"));
        let planned = planned_bound_occurrence(
            &commissioning,
            chrono::Utc::now() - ChronoDuration::seconds(1),
        )
        .await;

        let host_service =
            ScheduleService::new_commissioned(Arc::clone(&store), mandate_agent("agent-a"));
        let materialize_calls = Arc::new(AtomicUsize::new(0));
        let adapter =
            governed_counting_adapter(host_service.clone(), "agent-a", &materialize_calls);
        let driver = host_runnable_driver(host_service.clone(), Arc::clone(&store), adapter);

        driver
            .tick_once()
            .await
            .expect("a refused fire is not a driver fault");

        let occurrence = wait_for_occurrence_phase(
            &host_service,
            &planned.schedule_id,
            OccurrencePhase::DeliveryFailed,
        )
        .await;
        assert_eq!(
            occurrence.failure_class,
            Some(OccurrenceFailureClass::ScheduleMandateUnavailable)
        );
        let receipts = store
            .list_receipts(&occurrence.occurrence_id)
            .await
            .expect("receipts");
        let last_receipt = receipts.last().expect("terminal receipt");
        assert_eq!(last_receipt.stage, DeliveryReceiptStage::DeliveryFailed);
        assert_eq!(
            last_receipt.failure_class,
            Some(OccurrenceFailureClass::ScheduleMandateUnavailable)
        );
        assert_eq!(
            materialize_calls.load(Ordering::SeqCst),
            0,
            "a refused fire materializes no session"
        );
    }

    /// One refused fire does not hold back the rest of the tick. A schedule
    /// recorded without a commissioning agent, whose target an earlier fire
    /// bound, is claimed first and refused; the host agent's own schedule,
    /// claimed in the same tick, still fires.
    #[tokio::test]
    async fn a_refused_bound_target_does_not_hold_back_the_rest_of_the_tick() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let unrecorded = ScheduleService::new(Arc::clone(&store));
        // Due first, so claimed first.
        let legacy = planned_bound_occurrence(
            &unrecorded,
            chrono::Utc::now() - ChronoDuration::seconds(10),
        )
        .await;
        let host_service =
            ScheduleService::new_commissioned(Arc::clone(&store), mandate_agent("agent-a"));
        let own = planned_commissioned_occurrence(&host_service).await;

        let materialize_calls = Arc::new(AtomicUsize::new(0));
        let adapter =
            governed_counting_adapter(host_service.clone(), "agent-a", &materialize_calls);
        let driver = host_runnable_driver(host_service.clone(), Arc::clone(&store), adapter);

        let tick = driver.tick_once().await;

        wait_for_occurrence_phase(&host_service, &own.schedule_id, OccurrencePhase::Completed)
            .await;
        assert_eq!(materialize_calls.load(Ordering::SeqCst), 1);
        let refused = wait_for_occurrence_phase(
            &host_service,
            &legacy.schedule_id,
            OccurrencePhase::DeliveryFailed,
        )
        .await;
        assert_eq!(
            refused.failure_class,
            Some(OccurrenceFailureClass::ScheduleMandateUnavailable)
        );
        let report = tick.expect("a refused fire is not a driver fault");
        assert_eq!(report.claimed_occurrences, 2);
    }

    /// An update by a writer that commissions no agent clears the schedule's
    /// agent (a redefinition is commissioned by its writer), and a gated host
    /// then refuses the schedule's fire.
    #[tokio::test]
    async fn an_uncommissioned_update_clears_the_agent_and_a_gated_host_refuses() {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let host_service =
            ScheduleService::new_commissioned(Arc::clone(&store), mandate_agent("agent-a"));
        let commissioned = planned_commissioned_occurrence(&host_service).await;

        let updated = ScheduleService::new(Arc::clone(&store))
            .update(
                &commissioned.schedule_id,
                meerkat_schedule::UpdateScheduleRequest {
                    name: Some("rewritten".to_string()),
                    ..meerkat_schedule::UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("update");
        assert_eq!(updated.config.commissioning_agent, None);
        let occurrence = host_service
            .list_occurrences(&commissioned.schedule_id)
            .await
            .expect("list occurrences")
            .into_iter()
            .rev()
            .find(|occurrence| occurrence.phase == OccurrencePhase::Pending)
            .unwrap_or(commissioned);

        let (phase, reason, detail, materialized) =
            deliver_under_host_agent(host_service, Some(mandate_agent("agent-a")), &occurrence)
                .await;

        assert_eq!(phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            reason,
            Some(DeliveryFailureReason::ScheduleMandateUnavailable)
        );
        assert!(
            detail
                .as_deref()
                .is_some_and(|detail| detail.contains("records no commissioning agent")),
            "the refusal says the schedule records no agent: {detail:?}"
        );
        assert_eq!(materialized, 0);
    }

    // --- An admitted input's outcome that cannot be read yet ---
    //
    // The host reads an admitted input's exact terminal completion when the
    // runtime returned no live handle. The read is injected, so these tests
    // script the runtime's answers: no finalized receipt yet (`Ok(None)`, the
    // answer a degraded session gives until its reload), a store read failure
    // (`Internal`), a read that never answers, or a final typed error.

    /// The misfire window the policy rows leave after the claim: a Skip row
    /// due 28 s ago, against Skip's fixed 30 s grace.
    const POLICY_ROW_MISFIRE_WINDOW: Duration = Duration::from_secs(2);

    /// A scripted exact terminal-completion read. `answer` gets the number of
    /// earlier calls and returns this call's answer; `None` is a read that
    /// never answers.
    fn scripted_outcome_read(
        calls: Arc<AtomicUsize>,
        answer: impl Fn(usize) -> Option<AdmittedOutcomeAnswer> + Send + Sync + 'static,
    ) -> AdmittedOutcomeReadFn {
        Box::new(move || {
            let answer = answer(calls.fetch_add(1, Ordering::SeqCst));
            Box::pin(async move {
                match answer {
                    Some(answer) => answer,
                    None => std::future::pending().await,
                }
            })
        })
    }

    #[test]
    fn admitted_outcome_reread_bounds_are_named_lease_periods() {
        let lease = Duration::from_secs(
            u64::try_from(SCHEDULE_HOST_LEASE_SECONDS).expect("the host lease is positive"),
        );
        assert_eq!(
            ADMITTED_OUTCOME_REREAD_BOUND,
            lease * 5,
            "the overall bound is five periods of the host lease"
        );
        assert_eq!(
            ADMITTED_OUTCOME_READ_BOUND,
            lease / 4,
            "one read is bounded at a quarter of the host lease"
        );
        assert_eq!(
            ADMITTED_OUTCOME_REREAD_FIRST_BACKOFF,
            Duration::from_secs(1)
        );
        assert_eq!(
            AdmittedOutcomeRereadBounds::HOST,
            AdmittedOutcomeRereadBounds {
                overall: ADMITTED_OUTCOME_REREAD_BOUND,
                per_read: ADMITTED_OUTCOME_READ_BOUND,
                first_backoff: ADMITTED_OUTCOME_REREAD_FIRST_BACKOFF,
            }
        );

        let test = AdmittedOutcomeRereadBounds::TEST;
        assert_eq!(AdmittedOutcomeRereadBounds::for_host(), test);
        assert!(
            test.per_read < TEST_SCHEDULE_DRIVER_LEASE,
            "a first read that outlived the claim lease would let it lapse before the wait starts"
        );
        assert!(
            test.overall > POLICY_ROW_MISFIRE_WINDOW + TEST_SCHEDULE_DRIVER_LEASE,
            "a wait that gave its lease up at the bound must reclaim past the misfire deadline"
        );
        assert!(test.first_backoff <= test.per_read);
    }

    /// Which completion one first answer of the read yields.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ExpectedAdmittedCompletion {
        /// The input's own terminal, at once.
        Terminal,
        /// The bounded re-read loop: the next read decides.
        Reread,
        /// The typed terminal at once.
        AuthorityUnavailable,
    }

    /// The table of the fallback read's answers. `Ok(None)`, `Internal` and a
    /// read that hits its bound enter the re-read loop (here the next read
    /// answers Completed); every other typed error ends authority-unavailable
    /// at once, and an exact receipt resolves at once.
    #[tokio::test]
    async fn admitted_outcome_read_maps_each_answer_to_its_completion() {
        use ExpectedAdmittedCompletion::{AuthorityUnavailable, Reread, Terminal};

        let input_id = InputId::new();
        let rows: Vec<(
            &str,
            Option<AdmittedOutcomeAnswer>,
            ExpectedAdmittedCompletion,
        )> = vec![
            (
                "an exact receipt",
                Some(Ok(Some(CompletionOutcome::CompletedWithoutResult))),
                Terminal,
            ),
            ("no finalized receipt yet", Some(Ok(None)), Reread),
            (
                "a stalled commit holds the degraded session's driver",
                Some(Err(RuntimeDriverError::InputTerminalNotYetReadable {
                    input_id: InputId::new(),
                    reason: "the terminal is not known yet".to_string(),
                })),
                Reread,
            ),
            (
                "a store read failure",
                Some(Err(RuntimeDriverError::Internal(
                    "database is locked".to_string(),
                ))),
                Reread,
            ),
            ("a read that hits its bound", None, Reread),
            (
                "a terminal without a receipt",
                Some(Err(RuntimeDriverError::InputTerminalWithoutReceipt {
                    input_id: input_id.clone(),
                    terminal: meerkat_runtime::InputTerminalOutcome::Consumed,
                })),
                AuthorityUnavailable,
            ),
            (
                "a repair-blocked row",
                Some(Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: "terminal row without its recorded result".to_string(),
                })),
                AuthorityUnavailable,
            ),
            (
                "a corrupt row",
                Some(Err(RuntimeDriverError::RecoveryCorruption {
                    reason: "terminal row without a receipt".to_string(),
                })),
                AuthorityUnavailable,
            ),
            (
                "an unknown runtime",
                Some(Err(RuntimeDriverError::NotFound {
                    runtime_id: meerkat_runtime::LogicalRuntimeId("gone".to_string()),
                })),
                AuthorityUnavailable,
            ),
            (
                "a destroyed runtime",
                Some(Err(RuntimeDriverError::NotReady {
                    state: meerkat_runtime::RuntimeState::Destroyed,
                })),
                AuthorityUnavailable,
            ),
        ];

        let occurrence = sample_occurrence();
        for (row, first_answer, expected) in rows {
            let error_text = match &first_answer {
                Some(Err(error)) => Some(error.to_string()),
                _ => None,
            };
            let calls = Arc::new(AtomicUsize::new(0));
            let read = scripted_outcome_read(Arc::clone(&calls), move |call| {
                if call == 0 {
                    first_answer.clone()
                } else {
                    Some(Ok(Some(CompletionOutcome::CompletedWithoutResult)))
                }
            });
            let completion = admitted_input_completion(
                input_id.clone(),
                AdmittedOutcomeRereadBounds::for_host(),
                read,
            )
            .await;
            let yielded = match &completion {
                AcceptedScheduledInputCompletion::Terminal(_) => Terminal,
                AcceptedScheduledInputCompletion::Reread(_) => Reread,
                AcceptedScheduledInputCompletion::AuthorityUnavailable { .. } => {
                    AuthorityUnavailable
                }
                AcceptedScheduledInputCompletion::Handle { .. } => {
                    panic!("{row}: the fallback read never yields a live handle")
                }
            };
            assert_eq!(yielded, expected, "{row}");

            let accepted = AcceptedScheduledInput {
                correlation_id: Some("stable-correlation".to_string()),
                admission_outcome: ScheduleAdmissionOutcome::Deduplicated,
                completion,
            };
            let result = build_dispatch_from_accepted(&occurrence, accepted, None)
                .completion
                .await;
            match expected {
                Terminal | Reread => {
                    let terminal = result.unwrap_or_else(|error| {
                        panic!("{row}: the input's own outcome resolves it: {error}")
                    });
                    assert_eq!(
                        terminal.runtime_completion_outcome,
                        Some(meerkat_schedule::RuntimeCompletionOutcome::Completed),
                        "{row}"
                    );
                    let expected_calls = if expected == Terminal { 1 } else { 2 };
                    assert_eq!(calls.load(Ordering::SeqCst), expected_calls, "{row}");
                }
                AuthorityUnavailable => {
                    match result {
                        Err(ScheduleDomainError::DeliveryCompletionFailed { reason, detail }) => {
                            assert_eq!(
                                reason,
                                DeliveryCompletionFailureReason::RuntimeCompletionAuthorityUnavailable,
                                "{row}"
                            );
                            let error_text = error_text.as_deref().unwrap_or_default();
                            assert!(
                                detail.contains(error_text),
                                "{row}: the detail carries the runtime's typed error: {detail}"
                            );
                        }
                        other => panic!("{row}: expected the typed terminal, got {other:?}"),
                    }
                    assert_eq!(calls.load(Ordering::SeqCst), 1, "{row}: no re-read");
                }
            }
        }
    }

    /// A delivery that admits each occurrence once, as the runtime does
    /// without a live completion handle. Its completion is the host's own
    /// admitted-outcome completion over the scripted read `read` builds.
    /// With `wait_failure` it admits with a live completion instead, whose
    /// wait fails with that error, and `read` reads the input's own terminal
    /// past it, as [`runtime_delivery_dispatch_from_admission`] wires it.
    struct ScriptedAdmissionDelivery {
        admission_outcome: ScheduleAdmissionOutcome,
        wait_failure: Option<CompletionWaitError>,
        read: Box<dyn Fn() -> AdmittedOutcomeReadFn + Send + Sync>,
        admissions: AtomicUsize,
    }

    #[async_trait]
    impl ScheduleTargetProbe for ScriptedAdmissionDelivery {
        async fn probe_target(
            &self,
            _occurrence: &Occurrence,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            Ok(TargetProbeOutcome::Ready)
        }
    }

    #[async_trait]
    impl ScheduleTargetDelivery for ScriptedAdmissionDelivery {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            self.admissions.fetch_add(1, Ordering::SeqCst);
            let completion = match self.wait_failure.clone() {
                Some(error) => AcceptedScheduledInputCompletion::Handle {
                    wait: Box::pin(async move { Err(error) }),
                    outcome_read: Some(AdmittedInputOutcomeRead {
                        input_id: InputId::new(),
                        bounds: AdmittedOutcomeRereadBounds::for_host(),
                        read: (self.read)(),
                        resumable: unregistered_runtime_wait_failure_resumable(),
                    }),
                },
                None => {
                    admitted_input_completion(
                        InputId::new(),
                        AdmittedOutcomeRereadBounds::for_host(),
                        (self.read)(),
                    )
                    .await
                }
            };
            Ok(build_dispatch_from_accepted(
                occurrence,
                AcceptedScheduledInput {
                    correlation_id: Some(identity.correlation_id.clone()),
                    admission_outcome: self.admission_outcome,
                    completion,
                },
                None,
            ))
        }
    }

    /// One occurrence driven to its end through a real [`ScheduleDriver`]
    /// with the test lease.
    struct AdmittedOutcomeRun {
        occurrence: Occurrence,
        reports: Vec<meerkat_schedule::ScheduleTickReport>,
        /// The occurrence's phase and attempt count after each tick.
        observed: Vec<(OccurrencePhase, u32)>,
        admissions: usize,
        elapsed: Duration,
    }

    fn occurrence_phase_is_terminal(phase: OccurrencePhase) -> bool {
        matches!(
            phase,
            OccurrencePhase::Completed
                | OccurrencePhase::Skipped
                | OccurrencePhase::Misfired
                | OccurrencePhase::Superseded
                | OccurrencePhase::DeliveryFailed
        )
    }

    /// Plan one occurrence due at `due_at_utc` under `misfire_policy` and drive
    /// it through a [`ScheduleDriver`] whose lease is
    /// [`TEST_SCHEDULE_DRIVER_LEASE`], ticking every 100 ms as the host loop
    /// does, until the occurrence is terminal. The run fails after 15 s.
    async fn run_admitted_outcome_occurrence(
        misfire_policy: meerkat_schedule::MisfirePolicy,
        due_at_utc: chrono::DateTime<chrono::Utc>,
        delivery: ScriptedAdmissionDelivery,
    ) -> AdmittedOutcomeRun {
        let store =
            Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
        let service = ScheduleService::new(store.clone());
        let schedule = service
            .create(meerkat_schedule::CreateScheduleRequest {
                name: Some("admitted-outcome".to_string()),
                description: None,
                trigger: meerkat_schedule::TriggerSpec::Once { due_at_utc },
                target: TargetBinding::session(SessionTargetBinding::ExactSession {
                    session_id: SessionId::new(),
                    action: ScheduledSessionAction::Prompt {
                        prompt: ContentInput::Text("scheduled prompt".to_string()),
                        system_prompt: None,
                        render_metadata: None,
                        skill_refs: Vec::new(),
                        additional_instructions: Vec::new(),
                    },
                }),
                misfire_policy,
                overlap_policy: meerkat_schedule::OverlapPolicy::SkipIfRunning,
                missing_target_policy: meerkat_schedule::MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("create the schedule");
        let delivery = Arc::new(delivery);
        let driver = ScheduleDriver::new(
            service.clone(),
            store,
            delivery.clone(),
            delivery.clone(),
            "admitted-outcome-driver",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: ChronoDuration::from_std(TEST_SCHEDULE_DRIVER_LEASE)
                    .expect("test lease"),
            },
        );

        let started = std::time::Instant::now();
        let mut reports = Vec::new();
        let mut observed = Vec::new();
        loop {
            reports.push(driver.tick_once().await.expect("driver tick"));
            let occurrence = service
                .list_occurrences(&schedule.schedule_id)
                .await
                .expect("list occurrences")
                .into_iter()
                .next();
            if let Some(occurrence) = occurrence {
                observed.push((occurrence.phase, occurrence.attempt_count));
                if occurrence_phase_is_terminal(occurrence.phase) {
                    return AdmittedOutcomeRun {
                        occurrence,
                        reports,
                        observed,
                        admissions: delivery.admissions.load(Ordering::SeqCst),
                        elapsed: started.elapsed(),
                    };
                }
            }
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "the occurrence never ended; observed {observed:?}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// What every run whose outcome stayed unreadable shows: one attempt,
    /// lease kept, no misfire, and the typed terminal at the bound.
    fn assert_ended_at_the_bound(run: &AdmittedOutcomeRun, cause: &str) {
        let bound = AdmittedOutcomeRereadBounds::for_host().overall;
        assert!(
            run.observed.iter().all(|(phase, _)| {
                !matches!(phase, OccurrencePhase::Misfired | OccurrencePhase::Skipped)
            }),
            "a proven admission never ends misfired or skipped: {:?}",
            run.observed
        );
        // A tick that only planned leaves a Pending row before the claim.
        let claimed: Vec<_> = run
            .observed
            .iter()
            .skip_while(|(phase, _)| *phase == OccurrencePhase::Pending)
            .collect();
        assert!(
            claimed.iter().all(|(_, attempt)| *attempt == 1),
            "the lease is renewed through the wait, so nothing reclaims: {:?}",
            run.observed
        );
        let waiting = &claimed[..claimed.len().saturating_sub(1)];
        assert!(
            waiting
                .iter()
                .all(|(phase, _)| *phase == OccurrencePhase::AwaitingCompletion),
            "the occurrence waits in AwaitingCompletion: {:?}",
            run.observed
        );
        assert!(
            run.reports.iter().all(|report| report.fault_count() == 0),
            "no tick reports a row fault, a refused lease-expiry reclaim included"
        );
        assert_eq!(run.admissions, 1, "one admission, no redelivery");
        assert!(run.elapsed >= bound, "it ends at the bound, not before");
        assert_eq!(run.occurrence.phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            run.occurrence.failure_class,
            Some(OccurrenceFailureClass::InternalError),
            "runtime_completion_authority_unavailable records the internal class"
        );
        let detail = run.occurrence.failure_detail.as_deref().unwrap_or_default();
        assert!(
            detail.contains(&format!("terminal unreadable for {bound:?}"))
                && detail.contains(cause),
            "the detail names the bound and the last cause: {detail}"
        );
    }

    /// Not readable yet on every read (the answer while the session's
    /// degradation holds). The occurrence keeps its lease and ends typed at
    /// the bound.
    fn always_not_yet_readable() -> ScriptedAdmissionDelivery {
        ScriptedAdmissionDelivery {
            admission_outcome: ScheduleAdmissionOutcome::Deduplicated,
            wait_failure: None,
            read: Box::new(|| {
                scripted_outcome_read(Arc::new(AtomicUsize::new(0)), |_| Some(Ok(None)))
            }),
            admissions: AtomicUsize::new(0),
        }
    }

    /// The policy row under Skip: the misfire deadline falls inside the wait,
    /// which outlasts it. A wait that gave its lease up at the bound would be
    /// reclaimed past the deadline and end misfired with a row fault.
    #[tokio::test]
    async fn unreadable_outcome_under_skip_never_misfires_and_ends_typed_at_the_bound() {
        let due_at_utc = chrono::Utc::now() - ChronoDuration::seconds(30)
            + ChronoDuration::from_std(POLICY_ROW_MISFIRE_WINDOW).expect("window");
        let run = run_admitted_outcome_occurrence(
            meerkat_schedule::MisfirePolicy::Skip,
            due_at_utc,
            always_not_yet_readable(),
        )
        .await;
        assert_ended_at_the_bound(&run, "no finalized receipt yet");
    }

    /// The policy row under a one-second catch-up window.
    #[tokio::test]
    async fn unreadable_outcome_under_catch_up_within_never_misfires_and_ends_typed_at_the_bound() {
        let run = run_admitted_outcome_occurrence(
            meerkat_schedule::MisfirePolicy::CatchUpWithin { window_seconds: 1 },
            chrono::Utc::now() - ChronoDuration::milliseconds(200),
            always_not_yet_readable(),
        )
        .await;
        assert_ended_at_the_bound(&run, "no finalized receipt yet");
    }

    /// A deduplicated admission whose session degraded before the outcome
    /// read: the outcome becomes readable once the degradation clears (its
    /// reload settles the receipt), before the bound. The occurrence resolves
    /// from the input's own outcome on its first attempt.
    #[tokio::test]
    async fn deduplicated_admission_resolves_once_its_degradation_clears_before_the_bound() {
        let degraded = Arc::new(AtomicBool::new(true));
        let clearing = Arc::clone(&degraded);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1_500)).await;
            clearing.store(false, Ordering::SeqCst);
        });
        let read_degraded = Arc::clone(&degraded);
        let delivery = ScriptedAdmissionDelivery {
            admission_outcome: ScheduleAdmissionOutcome::Deduplicated,
            wait_failure: None,
            read: Box::new(move || {
                let degraded = Arc::clone(&read_degraded);
                scripted_outcome_read(Arc::new(AtomicUsize::new(0)), move |_| {
                    if degraded.load(Ordering::SeqCst) {
                        Some(Ok(None))
                    } else {
                        Some(Ok(Some(CompletionOutcome::CompletedWithoutResult)))
                    }
                })
            }),
            admissions: AtomicUsize::new(0),
        };
        let run = run_admitted_outcome_occurrence(
            meerkat_schedule::MisfirePolicy::Skip,
            chrono::Utc::now() - ChronoDuration::seconds(1),
            delivery,
        )
        .await;
        assert_eq!(run.occurrence.phase, OccurrencePhase::Completed);
        assert_eq!(run.occurrence.failure_class, None);
        assert_eq!(run.occurrence.attempt_count, 1);
        assert_eq!(run.admissions, 1);
        assert!(
            run.elapsed < AdmittedOutcomeRereadBounds::for_host().overall,
            "it resolves before the bound"
        );
    }

    /// The same degradation held past the bound: the typed terminal.
    #[tokio::test]
    async fn deduplicated_admission_whose_degradation_outlasts_the_bound_ends_typed() {
        let run = run_admitted_outcome_occurrence(
            meerkat_schedule::MisfirePolicy::Skip,
            chrono::Utc::now() - ChronoDuration::seconds(1),
            always_not_yet_readable(),
        )
        .await;
        assert_ended_at_the_bound(&run, "no finalized receipt yet");
    }

    /// The accepted path: an accepted input already terminal at admission
    /// whose outcome read answers no finalized receipt yet. Before the
    /// bounded wait it ended delivery_failed at once; now it waits like a
    /// deduplicated admission, under the same policy row.
    #[tokio::test]
    async fn accepted_input_terminal_at_admission_waits_for_its_receipt_under_the_bound() {
        let due_at_utc = chrono::Utc::now() - ChronoDuration::seconds(30)
            + ChronoDuration::from_std(POLICY_ROW_MISFIRE_WINDOW).expect("window");
        let mut delivery = always_not_yet_readable();
        delivery.admission_outcome = ScheduleAdmissionOutcome::Accepted;
        let run = run_admitted_outcome_occurrence(
            meerkat_schedule::MisfirePolicy::Skip,
            due_at_utc,
            delivery,
        )
        .await;
        assert_ended_at_the_bound(&run, "no finalized receipt yet");
    }

    /// A store read failure on every read: not readable yet, never final on
    /// its own. The bound ends it, and the detail carries the store's text.
    #[tokio::test]
    async fn store_read_failure_on_every_read_ends_typed_at_the_bound() {
        let reads = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reads);
        let delivery = ScriptedAdmissionDelivery {
            admission_outcome: ScheduleAdmissionOutcome::Deduplicated,
            wait_failure: None,
            read: Box::new(move || {
                scripted_outcome_read(Arc::clone(&counted), |_| {
                    Some(Err(RuntimeDriverError::Internal(
                        "database is locked".to_string(),
                    )))
                })
            }),
            admissions: AtomicUsize::new(0),
        };
        let run = run_admitted_outcome_occurrence(
            meerkat_schedule::MisfirePolicy::Skip,
            chrono::Utc::now() - ChronoDuration::seconds(1),
            delivery,
        )
        .await;
        assert_ended_at_the_bound(&run, "database is locked");
        assert!(
            reads.load(Ordering::SeqCst) > 2,
            "the loop re-reads a store read failure"
        );
    }

    /// The control: a store read failure on the first three reads, then the
    /// input's exact receipt before the bound. The occurrence completes from
    /// it.
    #[tokio::test]
    async fn store_read_failures_then_a_receipt_complete_from_the_input() {
        let reads = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reads);
        let delivery = ScriptedAdmissionDelivery {
            admission_outcome: ScheduleAdmissionOutcome::Deduplicated,
            wait_failure: None,
            read: Box::new(move || {
                scripted_outcome_read(Arc::clone(&counted), |call| {
                    if call < 3 {
                        Some(Err(RuntimeDriverError::Internal(
                            "database is locked".to_string(),
                        )))
                    } else {
                        Some(Ok(Some(CompletionOutcome::CompletedWithoutResult)))
                    }
                })
            }),
            admissions: AtomicUsize::new(0),
        };
        let run = run_admitted_outcome_occurrence(
            meerkat_schedule::MisfirePolicy::Skip,
            chrono::Utc::now() - ChronoDuration::seconds(1),
            delivery,
        )
        .await;
        assert_eq!(run.occurrence.phase, OccurrencePhase::Completed);
        assert_eq!(run.occurrence.failure_class, None);
        assert_eq!(run.occurrence.attempt_count, 1);
        assert_eq!(reads.load(Ordering::SeqCst), 4);
    }

    // --- A live wait that fails without saying the input's outcome ---
    //
    // A run whose boundary commit rolled back (`BoundaryRolledBack`) or whose
    // durable outcome is unknown (`DurableOutcomeUnknown`) fails its live
    // completion waiters. The input stays admitted and reaches its own
    // terminal after its session reloads. A graceful stop that kept a queued
    // input (`RequeuedAcrossStop`) leaves it admitted the same way, until the
    // next start runs it. These tests script the failed wait and the reads of
    // the input's terminal that follow it.

    fn rolled_back_boundary() -> CompletionWaitError {
        CompletionWaitError::BoundaryRolledBack {
            run_id: meerkat_core::lifecycle::RunId::new(),
            detail: "the store rejected the boundary commit".to_string(),
        }
    }

    fn unknown_durable_outcome() -> CompletionWaitError {
        CompletionWaitError::DurableOutcomeUnknown {
            run_id: meerkat_core::lifecycle::RunId::new(),
        }
    }

    fn requeued_across_stop() -> CompletionWaitError {
        CompletionWaitError::RequeuedAcrossStop {
            stopped_at: chrono::Utc::now(),
        }
    }

    /// The production resolution ([`runtime_wait_failure_resumable`]) on a
    /// runtime that holds no session: only a failure the generated authority
    /// resolves without the session, a graceful stop's requeue, is
    /// resumable.
    fn unregistered_runtime_wait_failure_resumable() -> AdmittedWaitResumableFn {
        runtime_wait_failure_resumable(&MeerkatMachine::ephemeral(), &SessionId::new())
    }

    /// Which wait failures read the input's own terminal: a rolled-back
    /// boundary, an unknown durable outcome and a failure the generated
    /// wait-failure authority resolves as resumable (a graceful stop's
    /// requeue), when the host knows the input. Every other wait failure, and a handle
    /// built without its input (`AcceptedScheduledInput::with_runtime_handle`),
    /// ends the delivery with the wait failure at once, with no read.
    #[tokio::test]
    async fn only_a_wait_that_leaves_the_input_admitted_reads_its_terminal() {
        use DeliveryCompletionFailureReason::{
            RuntimeCompletionAuthorityUnavailable, RuntimeCompletionChannelClosed,
        };

        let rows: Vec<(
            &str,
            CompletionWaitError,
            bool,
            Option<DeliveryCompletionFailureReason>,
        )> = vec![
            ("a rolled-back boundary", rolled_back_boundary(), true, None),
            (
                "an unknown durable outcome",
                unknown_durable_outcome(),
                true,
                None,
            ),
            (
                "a rolled-back boundary without its input",
                rolled_back_boundary(),
                false,
                Some(RuntimeCompletionAuthorityUnavailable),
            ),
            (
                "an unknown durable outcome without its input",
                unknown_durable_outcome(),
                false,
                Some(RuntimeCompletionAuthorityUnavailable),
            ),
            (
                "a requeue across a graceful stop",
                requeued_across_stop(),
                true,
                None,
            ),
            (
                "a requeue across a graceful stop without its input",
                requeued_across_stop(),
                false,
                Some(RuntimeCompletionAuthorityUnavailable),
            ),
            (
                "a closed channel",
                CompletionWaitError::ChannelClosed,
                true,
                Some(RuntimeCompletionChannelClosed),
            ),
            (
                "a replaced attachment",
                CompletionWaitError::AttachmentReplaced,
                true,
                Some(RuntimeCompletionAuthorityUnavailable),
            ),
            (
                "unavailable authority",
                CompletionWaitError::AuthorityUnavailable("no completion authority".to_string()),
                true,
                Some(RuntimeCompletionAuthorityUnavailable),
            ),
        ];

        let occurrence = sample_occurrence();
        for (row, error, knows_input, immediate) in rows {
            let calls = Arc::new(AtomicUsize::new(0));
            let outcome_read = knows_input.then(|| AdmittedInputOutcomeRead {
                input_id: InputId::new(),
                bounds: AdmittedOutcomeRereadBounds::for_host(),
                read: scripted_outcome_read(Arc::clone(&calls), |_| {
                    Some(Ok(Some(CompletionOutcome::CompletedWithoutResult)))
                }),
                resumable: unregistered_runtime_wait_failure_resumable(),
            });
            let wait_error = error.clone();
            let accepted = AcceptedScheduledInput {
                correlation_id: Some("stable-correlation".to_string()),
                admission_outcome: ScheduleAdmissionOutcome::Accepted,
                completion: AcceptedScheduledInputCompletion::Handle {
                    wait: Box::pin(async move { Err(wait_error) }),
                    outcome_read,
                },
            };
            let result = build_dispatch_from_accepted(&occurrence, accepted, None)
                .completion
                .await;
            match immediate {
                None => {
                    let terminal = result.unwrap_or_else(|failure| {
                        panic!("{row}: the input's own terminal resolves it: {failure}")
                    });
                    assert_eq!(
                        terminal.runtime_completion_outcome,
                        Some(meerkat_schedule::RuntimeCompletionOutcome::Completed),
                        "{row}"
                    );
                    assert_eq!(
                        calls.load(Ordering::SeqCst),
                        1,
                        "{row}: one read after the failed wait"
                    );
                }
                Some(expected_reason) => {
                    match result {
                        Err(ScheduleDomainError::DeliveryCompletionFailed { reason, detail }) => {
                            assert_eq!(reason, expected_reason, "{row}");
                            assert!(
                                detail.contains(&error.to_string()),
                                "{row}: the detail names the wait failure: {detail}"
                            );
                        }
                        other => panic!("{row}: expected the wait failure, got {other:?}"),
                    }
                    assert_eq!(calls.load(Ordering::SeqCst), 0, "{row}: no read");
                }
            }
        }
    }

    /// A delivery admitted with a live completion whose wait fails with
    /// `wait_failure`; the reads of the input's terminal that follow answer
    /// `answer`, which gets the number of earlier reads.
    fn failed_wait_delivery(
        wait_failure: CompletionWaitError,
        reads: Arc<AtomicUsize>,
        answer: impl Fn(usize) -> Option<AdmittedOutcomeAnswer> + Clone + Send + Sync + 'static,
    ) -> ScriptedAdmissionDelivery {
        ScriptedAdmissionDelivery {
            admission_outcome: ScheduleAdmissionOutcome::Accepted,
            wait_failure: Some(wait_failure),
            read: Box::new(move || scripted_outcome_read(Arc::clone(&reads), answer.clone())),
            admissions: AtomicUsize::new(0),
        }
    }

    /// No proven terminal on the first two reads (the session reloads and the
    /// input runs again), then `terminal`.
    fn terminal_after_the_reload(
        terminal: CompletionOutcome,
    ) -> impl Fn(usize) -> Option<AdmittedOutcomeAnswer> + Clone + Send + Sync + 'static {
        move |read| {
            if read < 2 {
                Some(Ok(None))
            } else {
                Some(Ok(Some(terminal.clone())))
            }
        }
    }

    /// A scheduled delivery whose run's boundary commit was rejected.
    /// The input stays admitted, runs again after its session reloads and
    /// fails there. The occurrence ends with the input's own failed terminal
    /// (runtime_rejected, with the input's detail), never with the wait
    /// failure (internal_error, naming the rolled-back boundary).
    #[tokio::test]
    async fn rolled_back_boundary_ends_with_the_inputs_later_failed_terminal() {
        let reads = Arc::new(AtomicUsize::new(0));
        let delivery = failed_wait_delivery(
            rolled_back_boundary(),
            Arc::clone(&reads),
            terminal_after_the_reload(CompletionOutcome::Abandoned {
                reason: "the input failed after the reload".to_string(),
                error: meerkat_core::TurnErrorMetadata::runtime_apply_failure(
                    "the input failed after the reload",
                ),
            }),
        );
        let run = run_admitted_outcome_occurrence(
            meerkat_schedule::MisfirePolicy::Skip,
            chrono::Utc::now() - ChronoDuration::seconds(1),
            delivery,
        )
        .await;
        assert_eq!(run.occurrence.phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            run.occurrence.failure_class,
            Some(OccurrenceFailureClass::RuntimeRejected),
            "the input's own failure, not the wait failure's internal_error"
        );
        let detail = run.occurrence.failure_detail.as_deref().unwrap_or_default();
        assert!(
            detail.contains("the input failed after the reload"),
            "the detail is the input's own: {detail}"
        );
        assert!(
            !detail.contains("rolled back"),
            "the wait failure is not the occurrence's outcome: {detail}"
        );
        assert_eq!(run.occurrence.attempt_count, 1);
        assert_eq!(run.admissions, 1);
        assert_eq!(reads.load(Ordering::SeqCst), 3);
    }

    /// The same, and the input succeeds after the reload: the occurrence
    /// completes.
    #[tokio::test]
    async fn rolled_back_boundary_ends_completed_when_the_input_later_succeeds() {
        let reads = Arc::new(AtomicUsize::new(0));
        let delivery = failed_wait_delivery(
            rolled_back_boundary(),
            Arc::clone(&reads),
            terminal_after_the_reload(CompletionOutcome::CompletedWithoutResult),
        );
        let run = run_admitted_outcome_occurrence(
            meerkat_schedule::MisfirePolicy::Skip,
            chrono::Utc::now() - ChronoDuration::seconds(1),
            delivery,
        )
        .await;
        assert_eq!(run.occurrence.phase, OccurrencePhase::Completed);
        assert_eq!(run.occurrence.failure_class, None);
        assert_eq!(run.occurrence.attempt_count, 1);
        assert_eq!(run.admissions, 1);
        assert_eq!(reads.load(Ordering::SeqCst), 3);
    }

    /// An unknown durable outcome: the commit past its deadline still
    /// holds the degraded session's driver, so the reads answer
    /// InputTerminalNotYetReadable until the store answers and the reload
    /// settles the run; then the input's terminal resolves the occurrence.
    #[tokio::test]
    async fn unknown_durable_outcome_ends_with_the_inputs_terminal_once_readable() {
        let reads = Arc::new(AtomicUsize::new(0));
        let delivery =
            failed_wait_delivery(unknown_durable_outcome(), Arc::clone(&reads), |read| {
                if read < 2 {
                    Some(Err(RuntimeDriverError::InputTerminalNotYetReadable {
                        input_id: InputId::new(),
                        reason: "the terminal is not known yet".to_string(),
                    }))
                } else {
                    Some(Ok(Some(CompletionOutcome::CompletedWithoutResult)))
                }
            });
        let run = run_admitted_outcome_occurrence(
            meerkat_schedule::MisfirePolicy::Skip,
            chrono::Utc::now() - ChronoDuration::seconds(1),
            delivery,
        )
        .await;
        assert_eq!(run.occurrence.phase, OccurrencePhase::Completed);
        assert_eq!(run.occurrence.failure_class, None);
        assert_eq!(run.occurrence.attempt_count, 1);
        assert_eq!(reads.load(Ordering::SeqCst), 3);
    }

    /// At the bound: a rolled-back boundary whose session no traffic
    /// reloads within the bound. The input's terminal never becomes
    /// readable, and the occurrence ends with the loop's typed end, under
    /// the Skip policy row: never misfired, one attempt, no row fault.
    #[tokio::test]
    async fn rolled_back_boundary_whose_input_stays_unreadable_ends_typed_at_the_bound() {
        let due_at_utc = chrono::Utc::now() - ChronoDuration::seconds(30)
            + ChronoDuration::from_std(POLICY_ROW_MISFIRE_WINDOW).expect("window");
        let delivery = failed_wait_delivery(
            rolled_back_boundary(),
            Arc::new(AtomicUsize::new(0)),
            |_| Some(Ok(None)),
        );
        let run = run_admitted_outcome_occurrence(
            meerkat_schedule::MisfirePolicy::Skip,
            due_at_utc,
            delivery,
        )
        .await;
        assert_ended_at_the_bound(&run, "no finalized receipt yet");
    }
}
