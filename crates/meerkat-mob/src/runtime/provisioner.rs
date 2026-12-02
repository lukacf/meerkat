#[cfg(feature = "runtime-adapter")]
use super::bridge::MobBoundMemberRuntimeBridge;
#[cfg(feature = "runtime-adapter")]
use super::local_bridge::LocalMobRuntimeBridge;
use super::*;
use crate::RuntimeBinding;
use crate::definition::ExternalBackendConfig;
use crate::event::MemberRef;
use crate::runtime::handle::MemberSpawnReceipt;
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use async_trait::async_trait;
#[cfg(feature = "runtime-adapter")]
use futures::FutureExt as _;
use meerkat_core::comms::{PeerAddress, PeerName, TrustedPeerDescriptor};
use meerkat_core::event_injector::SubscribableInjector;
#[cfg(feature = "runtime-adapter")]
use meerkat_core::lifecycle::InputId;
use meerkat_core::lifecycle::RunId as CoreRunId;
#[cfg(feature = "runtime-adapter")]
use meerkat_core::lifecycle::core_executor::{
    CoreApplyOutput, CoreExecutor, CoreExecutorBoundaryHandle, CoreExecutorError,
    CoreExecutorInterruptHandle, CoreExecutorPostStopCleanupHandle, CoreExecutorPublicationHandle,
    CoreExecutorTurnFinalizationBoundaryHandle, CoreExecutorTurnFinalizationGuard,
};
#[cfg(feature = "runtime-adapter")]
use meerkat_core::lifecycle::run_primitive::{CoreRenderable, RunApplyBoundary, RunPrimitive};
use meerkat_core::ops::OperationId;
#[cfg(feature = "runtime-adapter")]
use meerkat_core::ops_lifecycle::OperationStatus;
use meerkat_core::ops_lifecycle::{OperationSource, OpsLifecycleRegistry};
use meerkat_core::service::{CreateSessionRequest, SessionError, StartTurnRequest};
use meerkat_core::time_compat::{Duration, Instant};
use meerkat_core::types::SessionId;
#[cfg(feature = "runtime-adapter")]
use meerkat_core::{TurnTerminalClassifier, TurnTerminalKind};
#[cfg(feature = "runtime-adapter")]
#[allow(unused_imports)]
use meerkat_runtime::service_ext::SessionServiceRuntimeExt as _;
#[cfg(feature = "runtime-adapter")]
use meerkat_runtime::{
    EnsureRuntimeExecutorAttachment, Input, InputDurability, InputHeader, InputOrigin,
    InputVisibility, MeerkatMachine, PendingRuntimeExecutorAttachment,
    PreparedAttachedSessionActorRecovery, PreparedSessionMaterialization, PromptInput,
    RuntimeExecutorAttachmentWitness, RuntimeSessionRegistrationWitness,
};
#[cfg(feature = "runtime-adapter")]
use std::collections::HashMap;
#[cfg(feature = "runtime-adapter")]
use std::sync::Mutex as StdMutex;
#[cfg(feature = "runtime-adapter")]
use tokio::sync::{Mutex, RwLock, mpsc, oneshot};

type TurnEventTx = tokio::sync::mpsc::Sender<meerkat_core::EventEnvelope<meerkat_core::AgentEvent>>;

#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
type ArchiveDisposalFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<ArchiveDisposalOutcome, SessionError>> + Send + 'a>,
>;

#[cfg(all(feature = "runtime-adapter", target_arch = "wasm32"))]
type ArchiveDisposalFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<ArchiveDisposalOutcome, SessionError>> + 'a>,
>;

#[cfg(feature = "runtime-adapter")]
const DEFERRED_TURN_EVENT_CHANNEL_CAPACITY: usize = 1024;

/// How often a retried input's terminal wait checks that its session is
/// still making progress. At each check the input is parked only when
/// nothing progressed in its session: no run holds the input (it is not
/// staged or applied), it gained no execution attempt since the last check,
/// and the session has no running turn. A parked input ends the wait, and
/// the turn reports the failed attempt it observed. A run that holds the
/// input is waited for however long it takes, as the first attempt is, and
/// so is a retry queued behind another run of the session. The session's
/// running turn is read at the check, so a session that ran other inputs
/// during the period but is idle at the check, with this input still queued,
/// counts as parked: an idle session is not working the input.
#[cfg(all(feature = "runtime-adapter", not(test)))]
const RETRIED_INPUT_PROGRESS_BOUND: Duration = Duration::from_mins(2);

#[cfg(all(feature = "runtime-adapter", test))]
const RETRIED_INPUT_PROGRESS_BOUND: Duration = Duration::from_secs(2);

#[cfg(not(test))]
pub(super) const MEMBER_RETIRE_TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(test)]
pub(super) const MEMBER_RETIRE_TOTAL_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a retirement waits for the sends of the answers the member's
/// session owes for ended peer inputs, in the one quiesce that follows the
/// detach of the member's ingress, before it removes the member from its
/// peers' trust. A third of a retire's budget
/// ([`MEMBER_RETIRE_TOTAL_TIMEOUT`]): 10 of 30 seconds (3 of 10 in a test
/// build). A retirement that is taken up again waits it once, and what
/// follows the wait keeps the rest.
#[cfg(feature = "runtime-adapter")]
pub(super) const MEMBER_RETIRE_OWED_ANSWER_SEND_WAIT: Duration =
    Duration::from_secs(MEMBER_RETIRE_TOTAL_TIMEOUT.as_secs() / 3);

#[cfg(not(test))]
pub(super) const EXPLICIT_RESUME_RETIRE_TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(test)]
pub(super) const EXPLICIT_RESUME_RETIRE_TOTAL_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(not(test))]
pub(super) const EXPLICIT_RESUME_PROGRESS_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(test)]
pub(super) const EXPLICIT_RESUME_PROGRESS_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(all(feature = "runtime-adapter", not(test)))]
const MEMBER_RETIRE_COOPERATIVE_GRACE: Duration = Duration::from_secs(2);

#[cfg(all(feature = "runtime-adapter", test))]
const MEMBER_RETIRE_COOPERATIVE_GRACE: Duration = Duration::from_millis(100);

#[cfg(all(feature = "runtime-adapter", not(test)))]
const MEMBER_RETIRE_CALLBACK_WAIT: Duration = Duration::from_millis(250);

#[cfg(all(feature = "runtime-adapter", test))]
const MEMBER_RETIRE_CALLBACK_WAIT: Duration = Duration::from_millis(50);

#[cfg(feature = "runtime-adapter")]
const MEMBER_RETIRE_IN_PROGRESS_KIND: &str = "mob_runtime_retirement_in_progress";

#[derive(Debug, Clone)]
pub(crate) struct PeerOnlyRebindObservation {
    pub observed_peer: TrustedPeerDescriptor,
    pub bootstrap_token: super::bridge_protocol::BridgeBootstrapToken,
    /// The raw typed wire rejection cause carried up to the machine-owning
    /// caller. The provisioner does NOT reduce this into a recoverable-vs-fatal
    /// conclusion — that semantic verdict is owned by MobMachine and decided by
    /// the caller (resume builder) via `classify_bridge_rejection_recovery`.
    pub rejection_cause: super::bridge_protocol::BridgeRejectionCause,
}

#[derive(Debug, Clone)]
pub(crate) struct PeerOnlyRebindAuthority {
    pub peer: TrustedPeerDescriptor,
    pub bootstrap_token: super::bridge_protocol::BridgeBootstrapToken,
    pub direct_member_incarnation: super::bridge_protocol::BridgeDirectMemberIncarnation,
}

#[derive(Debug, Clone)]
pub(crate) struct PeerOnlyTrustOverlay {
    handoff: super::bridge_protocol::BridgeMobPeerOverlayHandoff,
    peers: Vec<TrustedPeerDescriptor>,
}

impl PeerOnlyTrustOverlay {
    pub(crate) fn from_generated_mob_member_peer_overlay(
        obligation: &crate::generated::protocol_mob_member_peer_overlay::MobMemberPeerOverlayObligation,
    ) -> Result<Self, MobError> {
        crate::generated::protocol_mob_member_peer_overlay::validate_overlay_freshness(obligation)
            .map_err(MobError::WiringError)?;
        let mut peers = obligation
            .peer_overlay_endpoints()
            .iter()
            .map(trusted_peer_descriptor_from_generated_member_endpoint)
            .collect::<Result<Vec<_>, _>>()?;
        peers.sort_by(|a, b| {
            a.peer_id
                .to_string()
                .cmp(&b.peer_id.to_string())
                .then_with(|| a.name.as_str().cmp(b.name.as_str()))
                .then_with(|| a.address.to_string().cmp(&b.address.to_string()))
        });
        let mut seen_peer_ids = std::collections::BTreeSet::new();
        for peer in &peers {
            if !seen_peer_ids.insert(peer.peer_id.to_string()) {
                return Err(MobError::WiringError(format!(
                    "generated MobMachine peer overlay for '{}' contains duplicate peer '{}'",
                    obligation.agent_identity().0,
                    peer.peer_id
                )));
            }
        }
        let handoff = super::bridge_protocol::BridgeMobPeerOverlayHandoff {
            recipient_peer_id: obligation.peer_id().0.clone(),
            topology_epoch: obligation.epoch(),
            peer_specs: peers
                .iter()
                .cloned()
                .map(super::bridge_protocol::BridgePeerSpec::from)
                .collect(),
        };
        Ok(Self { handoff, peers })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.peers.is_empty()
    }

    pub(crate) fn peers(&self) -> &[TrustedPeerDescriptor] {
        &self.peers
    }

    pub(crate) fn bridge_handoff(&self) -> super::bridge_protocol::BridgeMobPeerOverlayHandoff {
        self.handoff.clone()
    }
}

fn trusted_peer_descriptor_from_generated_member_endpoint(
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
            "generated MobMachine peer overlay carried invalid endpoint '{}': {error}",
            endpoint.name.0
        ))
    })
}

#[derive(Debug, Clone, Default)]
pub(crate) struct PeerOnlyTrustReconcileReport {
    pub rebind_required: Option<PeerOnlyRebindObservation>,
    pub direct_member_fence: Option<super::bridge_protocol::BridgeDirectMemberFence>,
}

#[derive(Debug, Clone)]
struct PeerOnlySupervisorAuthorization {
    peer: TrustedPeerDescriptor,
    rebind_required: Option<PeerOnlyRebindObservation>,
    direct_member_fence: Option<super::bridge_protocol::BridgeDirectMemberFence>,
}

#[cfg(feature = "runtime-adapter")]
struct DeferredTurnEventDelivery {
    release_tx: oneshot::Sender<DeferredTurnEventOutcome>,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeferredTurnEventOutcome {
    Succeeded,
    CallbackPending,
    ExtractionFailed,
    Failed,
}

#[cfg(feature = "runtime-adapter")]
impl DeferredTurnEventDelivery {
    fn release(self, outcome: DeferredTurnEventOutcome) {
        let _ = self.release_tx.send(outcome);
    }
}

#[cfg(feature = "runtime-adapter")]
fn deferred_terminal_kind_matches_outcome(
    terminal_kind: TurnTerminalKind,
    outcome: DeferredTurnEventOutcome,
) -> bool {
    match terminal_kind {
        TurnTerminalKind::RunCompleted
        | TurnTerminalKind::ExtractionSucceeded
        | TurnTerminalKind::InteractionComplete => outcome == DeferredTurnEventOutcome::Succeeded,
        TurnTerminalKind::InteractionCallbackPending => {
            outcome == DeferredTurnEventOutcome::CallbackPending
        }
        TurnTerminalKind::ExtractionFailed => outcome == DeferredTurnEventOutcome::ExtractionFailed,
        TurnTerminalKind::RunFailed
        | TurnTerminalKind::InteractionFailed
        | TurnTerminalKind::ChannelClosed => outcome == DeferredTurnEventOutcome::Failed,
    }
}

/// Collapse the observer set for one batched runtime primitive into the single
/// event sender accepted by `StartTurnRequest` without losing request-local
/// streams. Every destination here is already the output of
/// `defer_turn_events_until_machine_completion`, so terminal commit gating
/// remains independent for each contributing input.
///
/// Sends for one envelope are polled concurrently so a healthy destination is
/// not ordered behind a slower sibling. The next envelope waits for every live
/// destination, preserving the original bounded backpressure contract and a
/// complete, ordered stream. Only closed destinations are removed.
#[cfg(feature = "runtime-adapter")]
fn fan_out_turn_event_txs(event_txs: Vec<TurnEventTx>) -> Option<TurnEventTx> {
    fan_out_turn_event_txs_with_capacity(event_txs, DEFERRED_TURN_EVENT_CHANNEL_CAPACITY)
}

#[cfg(feature = "runtime-adapter")]
fn fan_out_turn_event_txs_with_capacity(
    mut event_txs: Vec<TurnEventTx>,
    channel_capacity: usize,
) -> Option<TurnEventTx> {
    match event_txs.len() {
        0 => None,
        1 => event_txs.pop(),
        _ => {
            let (fanout_tx, mut fanout_rx) = mpsc::channel::<
                meerkat_core::EventEnvelope<meerkat_core::AgentEvent>,
            >(channel_capacity);
            tokio::spawn(async move {
                while let Some(event) = fanout_rx.recv().await {
                    event_txs = futures::future::join_all(event_txs.drain(..).map(|event_tx| {
                        let event = event.clone();
                        async move { event_tx.send(event).await.map(|()| event_tx) }
                    }))
                    .await
                    .into_iter()
                    .filter_map(Result::ok)
                    .collect();
                    if event_txs.is_empty() {
                        break;
                    }
                }
            });
            Some(fanout_tx)
        }
    }
}

#[cfg(feature = "runtime-adapter")]
fn defer_turn_events_until_machine_completion(
    _session_id: &SessionId,
    event_tx: Option<TurnEventTx>,
) -> (Option<TurnEventTx>, Option<DeferredTurnEventDelivery>) {
    let Some(event_tx) = event_tx else {
        return (None, None);
    };

    let (deferred_tx, mut deferred_rx) = mpsc::channel::<
        meerkat_core::EventEnvelope<meerkat_core::AgentEvent>,
    >(DEFERRED_TURN_EVENT_CHANNEL_CAPACITY);
    let (release_tx, release_rx) = oneshot::channel();
    tokio::spawn(async move {
        let mut release_rx = Box::pin(release_rx);
        let mut terminal_classifier = TurnTerminalClassifier::new();
        let mut buffered_terminal = Vec::new();
        let mut stream_closed = false;
        let mut released = None;

        loop {
            tokio::select! {
                event = deferred_rx.recv(), if !stream_closed => {
                    match event {
                        Some(event) => {
                            let terminal_kind = terminal_classifier
                                .observe(&event.payload)
                                .map(|terminal| terminal.kind);
                            match (terminal_kind, released) {
                                (Some(terminal_kind), None) => {
                                    buffered_terminal.push((event, terminal_kind));
                                }
                                (Some(terminal_kind), Some(outcome)) => {
                                    if deferred_terminal_kind_matches_outcome(
                                        terminal_kind,
                                        outcome,
                                    ) && event_tx.send(event).await.is_err()
                                    {
                                        return;
                                    }
                                }
                                (None, _) => {
                                    if event_tx.send(event).await.is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                        None => stream_closed = true,
                    }
                }
                result = &mut release_rx, if released.is_none() => {
                    // A dropped release authority is failure-closed: never let a
                    // buffered success terminal escape without a matching
                    // machine completion result.
                    let outcome = result.unwrap_or(DeferredTurnEventOutcome::Failed);
                    released = Some(outcome);
                    for (event, terminal_kind) in buffered_terminal.drain(..) {
                        if deferred_terminal_kind_matches_outcome(terminal_kind, outcome)
                            && event_tx.send(event).await.is_err()
                        {
                            return;
                        }
                    }
                }
            }

            if stream_closed && released.is_some() {
                break;
            }
        }
        // No synthetic terminal event. The mob actor receives the
        // authoritative terminal signal from CompletionOutcome via
        // runtime_completion_to_mob_result(). Shell code must not
        // fabricate EventEnvelopes with invented sequence numbers
        // (dogma §3: shell owns mechanics, not meaning).
    });

    (
        Some(deferred_tx),
        Some(DeferredTurnEventDelivery { release_tx }),
    )
}

pub struct ProvisionMemberRequest {
    pub create_session: CreateSessionRequest,
    /// Exact owner-issued resume body and authority used to derive this
    /// request's body-dependent configuration. Resume callers carry this
    /// receipt into provisioning so the provisioner never pairs a newly read
    /// transcript with metadata derived from an earlier snapshot.
    pub(crate) authorized_resume: Option<super::session_service::AuthorizedSessionResume>,
    /// Whether provisioning created a new durable session or is temporarily
    /// attaching an existing one. Cancellation only quiesces the exact live
    /// incarnation; durable session lifecycle changes require an explicit
    /// owner operation.
    pub session_origin: ProvisionSessionOrigin,
    pub binding: RuntimeBinding,
    pub peer_name: String,
    pub(crate) owner_bridge_session_id: Option<SessionId>,
    pub ops_registry: Option<Arc<dyn OpsLifecycleRegistry>>,
    pub(crate) generated_self_owned_operation_owner: Option<SessionId>,
    /// Internal proof that MobMachine authorized rebuilding a durable member
    /// whose live session materialization is missing in this process. Only
    /// that delivery-time revival may publish the missing-owner observation
    /// and re-run same-session readmission before attaching its replacement.
    pub(crate) runtime_revival_intent: RuntimeRevivalIntent,
    /// Mob-owned semantic incarnation reserved before a peer-only V5 bind.
    /// The receiving runtime combines this with its opaque runtime/session
    /// token and returns the exact retirement fence.
    pub(crate) direct_member_incarnation:
        Option<super::bridge_protocol::BridgeDirectMemberIncarnation>,
    /// A held setup's bound ([`MobProvisioner::provision_member_held`]): the
    /// caller's setup deadline and the caller's loss, `None` for every other
    /// provision. The provisioner checks it, deadline first, after each
    /// unbounded step before the hold point and before the next effect; a
    /// step stopped there awaits the cleanup of what it holds and fails
    /// typed. It coordinates cancellation only and never supplies authority.
    pub(crate) held_bound: Option<super::held_spawn::HeldProvisionBound>,
    /// The continuity intent of the incarnation this provision builds, as
    /// its `MemberSpawned` records it. A durable identity is a durable
    /// worker: when the mob has a `DurableResumeGate`, the backend binds it
    /// on the worker's exact registration before the worker's actor is
    /// created.
    pub(crate) continuity_intent: super::handle::SpawnContinuityIntent,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum RuntimeRevivalIntent {
    #[default]
    None,
    MissingLiveMaterialization,
    /// `MobBuilder::resume` restoring a member at boot: on its durable session,
    /// or on a fresh one (as when the session service keeps no durable
    /// sessions). A member's wake restores it the same way.
    /// It provisions as `None` does, except that a durable session that still
    /// holds a parent-owned operation binding in this process (the wake of a
    /// coordinator-owned worker) is rebound under that owner context, as a
    /// missing-live revival rebinds it. A host refusal of the registration it
    /// prepared comes back typed (`MobError::MemberRegistrationRefused`), and
    /// the transaction's own rollback removes that registration.
    ColdRestore,
    /// The successor of a respawn, provisioned through a spawn. It is no
    /// revival: it provisions exactly as `None` does. The spawn's activation
    /// restores the predecessor's wiring after the build, so the session is
    /// built with the accept of its comms listeners held (see
    /// [`hold_restored_member_listeners`]) and the activation releases them
    /// once that wiring is realized.
    RespawnRestore,
}

impl RuntimeRevivalIntent {
    /// Whether this provision revives or restores a member (a spawn, a
    /// respawn's included, does not).
    fn is_revival(self) -> bool {
        match self {
            Self::None | Self::RespawnRestore => false,
            Self::MissingLiveMaterialization | Self::ColdRestore => true,
        }
    }

    /// Whether the caller of this provision restores the member's trust
    /// rows in a later step of its own (see
    /// [`hold_restored_member_listeners`]). A spawn that is no respawn does
    /// not: nothing would release its listeners.
    #[cfg(feature = "runtime-adapter")]
    fn restores_trust_rows_after_the_build(self) -> bool {
        match self {
            Self::None => false,
            Self::MissingLiveMaterialization | Self::ColdRestore | Self::RespawnRestore => true,
        }
    }
}

/// Whether the member's session is built with the accept of its comms
/// listeners held. Every restore of a member builds the session first and
/// restores the trust rows of the edges MobMachine holds afterwards, in a
/// step that releases the listeners (`CommsRuntime::release_held_listeners`):
/// a cold restore (a boot resume or a wake) at its topology step, an explicit
/// Resume's rebuild at the Resume's topology step, a registration reload's
/// revival once its topology has drained, a respawn's successor once its
/// spawn's wiring step has realized the restored wiring. An envelope a wired
/// peer in another process sends in between then waits in the listener's
/// queue instead of being judged against an empty trust store.
///
/// Every provision states it on the bindings it builds from, so a request a
/// failed build left behind is never taken by a build that does not ask.
#[cfg(feature = "runtime-adapter")]
fn hold_restored_member_listeners(
    bindings: &meerkat_core::SessionRuntimeBindings,
    intent: RuntimeRevivalIntent,
) {
    if intent.restores_trust_rows_after_the_build() {
        bindings.request_peer_listener_hold();
    } else {
        let _ = bindings.take_peer_listener_hold_request();
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ProvisionSessionOrigin {
    Fresh,
    ResumedDurable,
    RevivedRetired,
}

/// Why a resumed provision is being rolled back.
///
/// The same rollback mechanics serve two callers with opposite roster
/// outcomes, so the caller states which one it is instead of the rollback
/// inferring it from the session origin (both are resumed origins):
///
/// - a failed spawn removes the member from the roster, so nothing will ever
///   rebind or retire its operation binding again;
/// - a failed revival or explicit-resume rebuild keeps the member seated, and
///   its next revival rebinds under the preserved owner context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollbackOrigin {
    /// Rollback of a spawn attempt; the member leaves the roster.
    SpawnRollback,
    /// Rollback of a revival or explicit-resume rebuild; the member stays
    /// seated.
    RevivalOrRebuild,
}

/// Typed cold-boot intent recovered from the provision request before any
/// actor or runtime attachment is prepared.
///
/// `ProvisionSessionOrigin` also appears on the eventual receipt, where
/// `RevivedRetired` is an outcome. Keeping this private request-side type
/// prevents that outcome from being accepted as a new materialization input
/// and retains the durable document's archived fact until the runtime machine
/// can authorize the exact revival route.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug)]
enum RequestedSessionMaterialization {
    Fresh,
    Resume {
        materialization: super::session_service::SessionResumeMaterialization,
        authority: super::session_service::SessionResumeAuthority,
        preparation: Option<super::session_service::SessionResumePreparationReceipt>,
    },
}

#[cfg(feature = "runtime-adapter")]
impl RequestedSessionMaterialization {
    fn actor_route(
        &mut self,
    ) -> Result<super::session_service::SessionActorMaterializationRoute, MobError> {
        match self {
            Self::Fresh => Ok(super::session_service::SessionActorMaterializationRoute::Fresh),
            Self::Resume { preparation, .. } => Ok(
                super::session_service::SessionActorMaterializationRoute::Resume {
                    preparation: preparation.take().ok_or_else(|| {
                        MobError::Internal(
                            "durable resume preparation receipt was already consumed".to_string(),
                        )
                    })?,
                },
            ),
        }
    }

    fn requires_machine_revival(&self) -> bool {
        matches!(
            self,
            Self::Resume {
                materialization: super::session_service::SessionResumeMaterialization::Revivable,
                ..
            }
        )
    }

    fn authorize_revival(
        &self,
        route: super::session_service::SessionActorMaterializationRoute,
        authorization: meerkat_runtime::ArchivedSessionActorMaterializationAuthorization,
    ) -> Result<super::session_service::SessionActorMaterializationRoute, MobError> {
        match self {
            Self::Resume {
                materialization: super::session_service::SessionResumeMaterialization::Revivable,
                ..
            } => match route {
                super::session_service::SessionActorMaterializationRoute::Resume {
                    preparation,
                } => Ok(
                    super::session_service::SessionActorMaterializationRoute::Revivable {
                        authorization,
                        preparation,
                    },
                ),
                _ => Err(MobError::Internal(
                    "revivable resume lost its typed resume actor route".to_string(),
                )),
            },
            Self::Resume {
                materialization: super::session_service::SessionResumeMaterialization::Active,
                ..
            } => Err(MobError::Internal(
                "runtime machine issued archived-resume authority for an active resume".to_string(),
            )),
            Self::Fresh => Err(MobError::Internal(
                "runtime machine issued archived-resume authority for a fresh session".to_string(),
            )),
        }
    }

    fn is_resume(&self) -> bool {
        matches!(self, Self::Resume { .. })
    }

    async fn revalidate_authority(
        &self,
        session_service: &Arc<dyn MobSessionService>,
        session_id: &SessionId,
    ) -> Result<(), MobError> {
        let Self::Resume { authority, .. } = self else {
            return Ok(());
        };
        session_service
            .revalidate_session_resume_authority(session_id, authority)
            .await
            .map_err(MobError::SessionError)?
            .map_err(super::session_service::SessionResumeRejection::into_mob_error)
    }

    async fn revalidate_authority_after_machine_prepare(
        &self,
        session_service: &Arc<dyn MobSessionService>,
        session_id: &SessionId,
        prepared: &PreparedSessionMaterialization,
    ) -> Result<(), MobError> {
        let Self::Resume { authority, .. } = self else {
            return Ok(());
        };
        revalidate_session_resume_authority_after_machine_prepare(
            session_service,
            session_id,
            authority,
            prepared,
        )
        .await
        .map_err(MobError::SessionError)?
        .map_err(super::session_service::SessionResumeRejection::into_mob_error)
    }
}

/// Revalidate one owner-issued resume authority after the runtime owner has
/// prepared the same session for actor creation.
///
/// Exact equality remains the ordinary path. The only accepted difference is
/// the lifecycle transition proven by the non-cloneable machine preparation
/// lease itself; shell callers do not reproduce that transition table.
#[cfg(feature = "runtime-adapter")]
pub(crate) async fn revalidate_session_resume_authority_after_machine_prepare(
    session_service: &Arc<dyn MobSessionService>,
    session_id: &SessionId,
    expected: &super::session_service::SessionResumeAuthority,
    prepared: &PreparedSessionMaterialization,
) -> Result<Result<(), super::session_service::SessionResumeRejection>, SessionError> {
    let current = session_service
        .observe_session_resume_authority(session_id)
        .await?;
    if &current == expected
        || authorized_machine_prepare_lifecycle_transition(expected, &current, prepared).await
    {
        return Ok(Ok(()));
    }
    let super::session_service::SessionResumeVerdict::Rejected(rejection) =
        super::session_service::SessionResumeVerdict::authority_changed_during_materialization(
            session_id, current,
        )
    else {
        unreachable!("authority-change constructor always rejects")
    };
    Ok(Err(rejection))
}

#[cfg(feature = "runtime-adapter")]
fn same_physical_session_catalog(
    expected: &meerkat_runtime::store::RuntimeSessionCatalogEntry,
    current: &meerkat_runtime::store::RuntimeSessionCatalogEntry,
) -> bool {
    expected.session_id() == current.session_id()
        && expected.persistence_profile() == current.persistence_profile()
        && expected.created_at() == current.created_at()
        && expected.updated_at() == current.updated_at()
        && expected.message_count() == current.message_count()
        && expected.total_tokens() == current.total_tokens()
        && expected.labels() == current.labels()
        && expected.lifecycle_terminal() == current.lifecycle_terminal()
}

#[cfg(feature = "runtime-adapter")]
async fn authorized_machine_prepare_lifecycle_transition(
    expected: &super::session_service::SessionResumeAuthority,
    current: &super::session_service::SessionResumeAuthority,
    prepared: &PreparedSessionMaterialization,
) -> bool {
    let (Some(expected), Some(current)) =
        (expected.observation.as_ref(), current.observation.as_ref())
    else {
        return false;
    };
    if expected.session_authority() != current.session_authority() {
        return false;
    }
    let (Some(expected_catalog), Some(current_catalog)) =
        (expected.catalog_entry(), current.catalog_entry())
    else {
        return false;
    };
    if current_catalog.runtime_state() != Some(meerkat_runtime::RuntimeState::Idle)
        || !same_physical_session_catalog(expected_catalog, current_catalog)
    {
        return false;
    }
    prepared
        .owns_resume_lifecycle_transition(expected, current)
        .await
}

/// ADJ-3: the `MaterializeMember` bridge budget. Member builds include
/// session create + preflight; the send holds the bridge single-flight lock
/// for its whole duration (relaxation is phase 6). The ADJ-4 single resend
/// gives an effective 120s ceiling.
pub(crate) const MATERIALIZE_BRIDGE_TIMEOUT: Duration = Duration::from_mins(1);

/// DEC-R4: the `ReleaseMember` bridge budget (remote quiesce + drain +
/// commit-first archive; the BindHost 60s precedent).
pub(crate) const HOST_RELEASE_TIMEOUT: Duration = Duration::from_mins(1);

/// DEC-P6E-8: per-attempt `HardCancelMember` bridge budget. The receiver
/// withholds ACK until the exact expected run is unbound/terminal, while a
/// transient resend reuses the byte-identical operation/run tuple.
pub(crate) const HARD_CANCEL_BRIDGE_TIMEOUT: Duration = Duration::from_secs(5);

/// Transport budget for one `StopMemberRun` round trip. The member host
/// replies only after every contributor of the stopped run is terminal. The
/// budget bounds one transport attempt, never the stop: on timeout the
/// controller resends the same `operation_id`, which the host joins to the
/// in-flight stop, so the caller always receives the one typed receipt.
pub(crate) const STOP_MEMBER_RUN_BRIDGE_TIMEOUT: Duration = Duration::from_mins(1);

/// Exact tracked-input cancellation waits for the member host to durably
/// fence and, when necessary, quiesce a racing admission. Its transport
/// envelope must remain strictly larger than the host's 5s settle budget.
pub(crate) const TRACKED_INPUT_CANCEL_BRIDGE_TIMEOUT: Duration = Duration::from_secs(15);

/// DEC-P6F-4: directive-bearing delivery budget per attempt (the plain
/// peer-delivery 5s budget), with exactly ONE ADJ-4-class resend on
/// send-timeout / wire `Unavailable`.
pub(crate) const TURN_DIRECTIVE_DELIVERY_TIMEOUT: Duration = Duration::from_secs(5);

/// Input to [`MobProvisioner::materialize_member`]. The PAYLOAD is fully
/// built by the ACTOR from the machine's `RequestMemberMaterialization`
/// effect (owner realization); the provisioner is transport.
pub struct MaterializeMemberRequest {
    /// Bound host peer (endpoint + pubkey from MobMachine host maps —
    /// machine-owned facts).
    pub host_peer: TrustedPeerDescriptor,
    pub payload: Box<super::bridge_protocol::BridgeMaterializePayload>,
    /// `render_member_comms_name` output for the member.
    pub peer_name: String,
    /// REQUIRED (not Option): §19.L5 invariant — placed members always bind
    /// a controlling-side ops owner; the machine guard
    /// `owner_bridge_present` already refused None.
    pub owner_bridge_session_id: SessionId,
    pub ops_registry: Arc<dyn OpsLifecycleRegistry>,
    /// Canonical operation id durably anchored in the Pending placed carrier
    /// before this transport is allowed to send.
    pub provision_operation_id: OperationId,
    /// Whether this dispatch is realizing a newly persisted Pending carrier
    /// or re-materializing an already Committed carrier.  The caller performs
    /// the corresponding exact lifecycle preflight before transport; this
    /// mode controls the post-ACK transition without rediscovering/minting an
    /// operation from the returned endpoint.
    pub operation_anchor: PlacedProvisionOperationAnchor,
    pub timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacedProvisionOperationAnchor {
    /// Exact operation was registered in Provisioning after Pending became
    /// durable and before any bridge send.
    NewPending,
    /// Exact operation belongs to an existing Committed carrier and was
    /// verified Running before the revival bridge send.
    ExistingCommitted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacedOperationRecoveryExpectation {
    /// Normal live/revival path: only exact Running is compatible.
    Active,
    /// Retirement recovery: exact Running or Retiring is compatible; a
    /// reconstructed/Provisioning row first becomes Running and the
    /// retirement retry owns the subsequent Retiring transition.
    Retiring,
}

/// Receipt from a successful materialization.
pub struct MaterializedSpawnReceipt {
    pub(crate) receipt: MemberSpawnReceipt,
}

/// Domain carrier of the transport-validated `MemberMaterialized` ack facts
/// (design §4.2 step 6). The digest/engine-version echoes are NOT verified
/// here — they are MACHINE guards at `CommitSpawnMembershipRemote`; the
/// provisioner validates only the transport-integrity facts it owns.
#[derive(Debug, Clone)]
pub(crate) struct MaterializedMemberAck {
    /// Canonical, identity-validated member peer descriptor.
    pub(crate) member_peer: TrustedPeerDescriptor,
    /// Remote session id — machine-bound only (DEC-P3-6): never stuffed
    /// into the shell `MemberRef`.
    pub(crate) session_id: SessionId,
    pub(crate) spec_digest_echo: String,
    pub(crate) engine_version: String,
    #[allow(dead_code)]
    pub(crate) launch_outcome: super::bridge_protocol::MaterializeLaunchOutcome,
    #[allow(dead_code)]
    pub(crate) resolved_auth_binding: Option<meerkat_core::AuthBindingRef>,
    /// The first turn of the session a plain resume adopted, as its member
    /// host reported it. Present only when the request asked.
    pub(crate) adopted_first_turn: Option<super::bridge_protocol::BridgeAdoptedFirstTurn>,
}

/// Input to [`MobProvisioner::release_host_member`].
#[derive(Clone)]
pub struct HostMemberReleaseRequest {
    pub mob_id: crate::MobId,
    pub agent_identity: String,
    pub generation: u64,
    pub fence_token: u64,
    /// Immutable authority snapshot captured before the detached release is
    /// spawned. The provisioner must never re-read the live supervisor.
    pub supervisor_authority: crate::store::SupervisorAuthorityRecord,
    pub supervisor: super::bridge_protocol::BridgePeerSpec,
    pub binding_generation: u64,
    /// Host route material — projection of MobMachine host maps, resolved
    /// by the actor (the provisioner has no machine state).
    pub host: TrustedPeerDescriptor,
}

/// Actor-minted authority and stable correlation for one placed plain turn.
/// Every field comes from the controlling MobMachine placement/incarnation;
/// the provisioner only realizes transport and never infers placement from a
/// `MemberRef` shape.
#[derive(Debug, Clone)]
pub(crate) struct PlacedTurnDeliveryContext {
    pub input_id: String,
    /// Caller-supplied transcript identity, when present. Admission keeps
    /// absence as `None` so the member runtime retains its normal minting
    /// semantics; completion supplies the exact sidecar/waiter correlation.
    pub transcript_interaction_id: Option<String>,
    pub expected_member: super::bridge_protocol::BridgeMemberIncarnation,
    /// Explicit durable host-terminal custody. Ingress-only placed turns omit
    /// it; autonomous kickoff and ordinary AwaitTurnCompletion both pair
    /// `Interaction` with matching machine custody. The exact volatile waiter
    /// (if still present) resolves only after durable machine convergence and
    /// before ACK eligibility.
    pub outcome_tracking: Option<super::bridge_protocol::BridgeOutcomeTracking>,
    pub bounded_result_spec: Option<super::bridge_protocol::BridgeBoundedResultSpec>,
}

/// Exact attachment-local authority carried from a successful resume until
/// the surrounding mob roster transaction commits.
///
/// The type is public only because [`MobProvisioner`] is a public extension
/// seam; its witness is intentionally opaque and can be minted only by the
/// runtime-backed provisioner after validating the machine and sidecar pair.
#[doc(hidden)]
#[derive(Clone)]
pub struct ResumedMemberRollbackAuthority {
    #[cfg(feature = "runtime-adapter")]
    state: Option<Arc<RuntimeSessionState>>,
    #[cfg(not(feature = "runtime-adapter"))]
    _private: (),
}

impl std::fmt::Debug for ResumedMemberRollbackAuthority {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        #[cfg(feature = "runtime-adapter")]
        {
            formatter
                .debug_struct("ResumedMemberRollbackAuthority")
                .field("witness", &self.state.as_ref().map(|state| state.witness()))
                .finish()
        }
        #[cfg(not(feature = "runtime-adapter"))]
        formatter
            .debug_struct("ResumedMemberRollbackAuthority")
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "runtime-adapter")]
impl ResumedMemberRollbackAuthority {
    fn new(state: Arc<RuntimeSessionState>) -> Self {
        Self { state: Some(state) }
    }

    fn state(&self) -> Option<&Arc<RuntimeSessionState>> {
        self.state.as_ref()
    }

    pub(super) fn attachment_witness(&self) -> Option<&RuntimeExecutorAttachmentWitness> {
        self.state.as_ref().map(|state| state.witness())
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self { state: None }
    }
}

/// What a failed provisioning attempt proved about its OWN effects.
///
/// A provisioning error is never evidence of absence. Only
/// [`Self::ReleasedByOwner`] and [`Self::NoEffect`] are settled negative
/// outcomes, and both are positive recorded facts; every other value means
/// owner-created resources may still be serving, so a cancelling caller must
/// keep its cancellation pending and retry the exact compensation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProvisionEffectSettlement {
    /// The process-owned materialization task ran to completion and its exact
    /// cleanup succeeded before the error was returned. No serving attachment
    /// or transient actor resource from this attempt survives. Durable writes
    /// are not undone by this receipt: session documents remain retained and
    /// explicitly resumable.
    ReleasedByOwner,
    /// The owner task reported that exact cleanup did not complete, or the
    /// cleanup was detached without an awaited settlement. Effects may still
    /// be serving.
    RetainedUncertain,
    /// Typed runtime authority refused the attempt before it created any
    /// runtime registration, materialization claim, actor, attachment, or ops
    /// row (#1251). This is a recorded positive fact, never inferred from an
    /// empty ledger: the attempt provably has nothing to compensate.
    NoEffect(PreEffectRefusal),
    /// This provisioner cannot prove either outcome. Callers must treat it
    /// exactly like [`Self::RetainedUncertain`]; it is never proof of absence.
    Unproven,
}

/// Why typed runtime authority refused an attempt before any effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreEffectRefusal {
    /// Another owner holds the session's materialization claim. Transient
    /// within one process: the owner releases it, and the claim-release event
    /// (`MeerkatMachine::materialization_claim_released`) is the retry signal.
    RegistrationOwned,
    /// The expected registration was replaced before the attempt.
    RegistrationNotCurrent,
}

impl PreEffectRefusal {
    fn from_bindings_error(error: &meerkat_runtime::RuntimeBindingsError) -> Option<Self> {
        match error {
            meerkat_runtime::RuntimeBindingsError::RegistrationOwned(_) => {
                Some(Self::RegistrationOwned)
            }
            meerkat_runtime::RuntimeBindingsError::RegistrationNotCurrent(_) => {
                Some(Self::RegistrationNotCurrent)
            }
            _ => None,
        }
    }
}

impl ProvisionEffectSettlement {
    /// Whether the caller must keep compensation open. True for everything
    /// except a proven owner-side release or a proven no-effect refusal.
    pub fn requires_further_cleanup(self) -> bool {
        !matches!(self, Self::ReleasedByOwner | Self::NoEffect(_))
    }
}

/// Whether a failed attempt had minted its exact ops provision row at the
/// moment it recorded a retained effect.
///
/// This is an ORDERING fact taken from the attempt's own ledger, never an
/// inference from a missing value. The mint (`prepare_member_provision_operation`)
/// and the attachment commit that can leave a retained witness are strictly
/// ordered inside one provisioning attempt, so the ledger can state which side
/// of the mint an effect landed on — or refuse to state it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetainedOperationAnchor {
    /// The attempt minted this exact operation BEFORE the retained effect was
    /// recorded. Compensation must abort this row as part of the retry.
    Minted(OperationId),
    /// The retained effect was recorded while the attempt had not minted an
    /// operation, and no mint followed it. There is no ops row to abort.
    NotMintedBeforeEffect,
    /// The recording owner cannot order a mint against the effect (a mint
    /// landed after custody was recorded). Retry must refuse rather than
    /// guess; this is not proven absence and never authorizes a fabricated id.
    Unproven,
}

/// Exact, caller-actionable custody for effects a failed provisioning attempt
/// could not release.
///
/// The carrier holds the same authority a successful [`MemberSpawnReceipt`]
/// would have carried, so a caller compensates a failed attempt with the
/// ordinary rollback mechanics instead of a second attempt registry: the
/// member ref addresses the exact resource, and `rollback_authority` is the
/// attachment witness `restore_resumed_member` re-validates before touching
/// anything. Retry stays fail-closed — a successor incarnation makes the retry
/// refuse rather than retire the successor.
///
/// Custody is never issued without a real witness, so the authority is not
/// optional. The ops row is a separate fact and carries its own typed anchor;
/// callers must NOT convert this into a [`super::provision_guard::PendingProvision`]
/// unless the anchor is [`RetainedOperationAnchor::Minted`]. Use
/// [`MobProvisioner::retry_retained_provision_cleanup`] instead: the owner that
/// issued the custody knows which compensation its anchor authorizes.
#[cfg_attr(not(feature = "runtime-adapter"), allow(dead_code))]
#[derive(Debug)]
pub struct RetainedProvisionEffects {
    member_ref: MemberRef,
    session_origin: ProvisionSessionOrigin,
    operation_anchor: RetainedOperationAnchor,
    rollback_authority: ResumedMemberRollbackAuthority,
    detail: String,
}

impl RetainedProvisionEffects {
    pub fn member_ref(&self) -> &MemberRef {
        &self.member_ref
    }

    pub fn session_origin(&self) -> ProvisionSessionOrigin {
        self.session_origin
    }

    /// The typed ops-row ordering fact. There is deliberately no
    /// `Option<OperationId>` accessor: a missing id is a classification, not a
    /// value the caller may substitute.
    pub fn operation_anchor(&self) -> &RetainedOperationAnchor {
        &self.operation_anchor
    }

    /// The exact attachment authority a retry must present.
    pub fn rollback_authority(&self) -> &ResumedMemberRollbackAuthority {
        &self.rollback_authority
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// Split into the exact retry authority. Only a
    /// [`RetainedOperationAnchor::Minted`] anchor yields an operation id;
    /// the other variants intentionally have none to hand out.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn into_parts(
        self,
    ) -> (
        MemberRef,
        ProvisionSessionOrigin,
        RetainedOperationAnchor,
        ResumedMemberRollbackAuthority,
    ) {
        (
            self.member_ref,
            self.session_origin,
            self.operation_anchor,
            self.rollback_authority,
        )
    }
}

/// A retained-cleanup retry that did not settle. The exact custody is returned
/// unchanged alongside the NEW failure, so the caller keeps ownership and can
/// retry again; nothing is released, archived, or forgotten by the failure.
#[must_use = "retained cleanup custody must be retried again or explicitly surfaced"]
#[derive(Debug)]
pub struct RetainedProvisionCleanupFailure {
    retained: RetainedProvisionEffects,
    error: MobError,
    unsupported: bool,
}

impl RetainedProvisionCleanupFailure {
    /// This provisioner cannot compensate the custody it was handed. Explicit
    /// refusal, never a default success.
    pub fn unsupported(retained: RetainedProvisionEffects, reason: impl Into<String>) -> Self {
        Self {
            retained,
            error: MobError::LifecycleOperationPending {
                intent: format!(
                    "retained provisioning cleanup is unsupported: {}",
                    reason.into()
                ),
            },
            unsupported: true,
        }
    }

    /// The compensation was attempted against the exact witness and failed.
    pub fn failed(retained: RetainedProvisionEffects, error: MobError) -> Self {
        Self {
            retained,
            error,
            unsupported: false,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn retained(&self) -> &RetainedProvisionEffects {
        &self.retained
    }

    pub fn error(&self) -> &MobError {
        &self.error
    }

    /// Whether the refusal was "this owner cannot compensate" rather than
    /// "the compensation ran and failed". Both keep custody open.
    pub fn is_unsupported(&self) -> bool {
        self.unsupported
    }

    /// Take back the exact custody plus the newest error.
    pub fn into_parts(self) -> (RetainedProvisionEffects, MobError) {
        (self.retained, self.error)
    }
}

impl std::fmt::Display for RetainedProvisionCleanupFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "retained provision cleanup did not settle: {} (custody retained: {:?}, anchor {:?})",
            self.error,
            self.retained.member_ref(),
            self.retained.operation_anchor()
        )
    }
}

/// The compensation one retained custody authorizes, decided from the recorded
/// facts alone. Nothing here reads live runtime state; the chosen verb is then
/// executed against the exact witness, which re-validates fail-closed.
#[cfg_attr(not(feature = "runtime-adapter"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RetainedCleanupPlan {
    /// Resume compensation that must also abort this exact ops row.
    RestoreResumedWithOperation(OperationId),
    /// Resume compensation for an attempt that provably never minted an ops
    /// row: the same before-receipt helper, minus an abort it has nothing to
    /// abort. No operation id is invented.
    RestoreResumedWithoutOperation,
    /// Explicit refusal. Custody stays with the caller.
    Refuse(&'static str),
}

/// Decide the compensation for one retained custody.
///
/// Fresh-origin custody is refused on purpose: its compensation is the
/// session-wide retire/archive authority, and broadening this witness-exact
/// seam to that verb could remove a successor incarnation.
#[cfg_attr(not(feature = "runtime-adapter"), allow(dead_code))]
pub(super) fn plan_retained_cleanup(retained: &RetainedProvisionEffects) -> RetainedCleanupPlan {
    match retained.session_origin() {
        ProvisionSessionOrigin::Fresh => RetainedCleanupPlan::Refuse(
            "fresh-attempt compensation needs session-wide retire/archive authority; this witness-exact retained-cleanup seam refuses to broaden into successor cleanup",
        ),
        ProvisionSessionOrigin::ResumedDurable | ProvisionSessionOrigin::RevivedRetired => {
            match retained.operation_anchor() {
                RetainedOperationAnchor::Minted(operation_id) => {
                    RetainedCleanupPlan::RestoreResumedWithOperation(operation_id.clone())
                }
                RetainedOperationAnchor::NotMintedBeforeEffect => {
                    RetainedCleanupPlan::RestoreResumedWithoutOperation
                }
                RetainedOperationAnchor::Unproven => RetainedCleanupPlan::Refuse(
                    "retained custody could not order its ops mint against the retained effect; retry refuses rather than abort or skip an unproven operation row",
                ),
            }
        }
    }
}

/// Typed failure of one provisioning attempt: the error, what the attempt
/// proved about its own effects, and any exact retained custody.
#[derive(Debug)]
pub struct ProvisionAttemptFailure {
    error: MobError,
    settlement: ProvisionEffectSettlement,
    retained: Option<RetainedProvisionEffects>,
}

impl ProvisionAttemptFailure {
    /// The attempt failed and its effects were NOT proven released.
    pub fn unproven(error: MobError) -> Self {
        Self {
            error,
            settlement: ProvisionEffectSettlement::Unproven,
            retained: None,
        }
    }

    #[cfg_attr(not(feature = "runtime-adapter"), allow(dead_code))]
    /// The attempt reported that its own compensation could not be certified,
    /// without exposing exact local custody (for example an external
    /// provisioner that quarantined its reservation on its own side).
    pub fn retained_without_custody(error: MobError) -> Self {
        Self {
            error,
            settlement: ProvisionEffectSettlement::RetainedUncertain,
            retained: None,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn error(&self) -> &MobError {
        &self.error
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn settlement(&self) -> ProvisionEffectSettlement {
        self.settlement
    }

    /// Whether the caller must keep cancellation pending and retry cleanup.
    pub fn requires_further_cleanup(&self) -> bool {
        self.settlement.requires_further_cleanup()
    }

    pub fn retained_effects(&self) -> Option<&RetainedProvisionEffects> {
        self.retained.as_ref()
    }

    pub fn into_error(self) -> MobError {
        self.error
    }

    pub fn into_parts(
        self,
    ) -> (
        MobError,
        ProvisionEffectSettlement,
        Option<RetainedProvisionEffects>,
    ) {
        (self.error, self.settlement, self.retained)
    }
}

impl std::fmt::Display for ProvisionAttemptFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} (settlement: {:?})",
            self.error, self.settlement
        )
    }
}

/// Project a peer-only provisioning failure onto typed settlement.
///
/// The external lane owns no local materialization task, so the only typed
/// evidence it can offer is its own uncertain-compensation error. Everything
/// else stays `Unproven`; nothing here may be read as proof of absence.
#[cfg(feature = "runtime-adapter")]
fn classify_external_provision_failure(error: MobError) -> ProvisionAttemptFailure {
    if matches!(error, MobError::ExternalMemberCleanupUncertain { .. }) {
        ProvisionAttemptFailure::retained_without_custody(error)
    } else {
        ProvisionAttemptFailure::unproven(error)
    }
}

/// Settlement facts recorded by the process-owned tasks of ONE provisioning
/// attempt.
///
/// The ledger is written by the owner tasks themselves (including after the
/// observing caller has gone away) and read once by the settled provisioning
/// entry point. `RetainedUncertain` is sticky: a later success cannot erase an
/// earlier failure to certify cleanup within this attempt.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Default)]
pub(super) struct ProvisionSettlementLedger {
    facts: std::sync::Mutex<ProvisionSettlementFacts>,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Default)]
struct ProvisionSettlementFacts {
    owner_releases: usize,
    /// Typed runtime authority refused the attempt before any effect.
    rejected_before_effect: Option<PreEffectRefusal>,
    retained_details: Vec<String>,
    retained_attachment: Option<(SessionId, ResumedMemberRollbackAuthority)>,
    /// Ops anchor captured AT the moment custody was first recorded.
    retained_anchor: Option<RetainedOperationAnchor>,
    /// A mint that landed after custody was recorded cannot be ordered against
    /// that effect, so the anchor degrades to `Unproven`.
    mint_after_retained_record: bool,
    attempt_origin: Option<ProvisionSessionOrigin>,
    attempt_operation_id: Option<OperationId>,
}

#[cfg(feature = "runtime-adapter")]
impl ProvisionSettlementLedger {
    fn with_facts<R>(&self, apply: impl FnOnce(&mut ProvisionSettlementFacts) -> R) -> R {
        let mut facts = self
            .facts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        apply(&mut facts)
    }

    /// Record the attempt's CURRENT session origin. A resumed attempt that
    /// crosses the revival lifecycle restamps this, so retained custody names
    /// the compensation the parent must actually run.
    pub(super) fn set_attempt_origin(&self, origin: ProvisionSessionOrigin) {
        self.with_facts(|facts| facts.attempt_origin = Some(origin));
    }

    /// Record the exact ops operation id once the attempt has minted one.
    ///
    /// The mint is ordered against any already-recorded retained effect: a
    /// mint that lands afterwards cannot be attributed to that effect, so the
    /// anchor degrades to `Unproven` instead of silently claiming the row.
    pub(super) fn set_attempt_operation_id(&self, operation_id: OperationId) {
        self.with_facts(|facts| {
            if facts.retained_attachment.is_some() {
                facts.mint_after_retained_record = true;
            }
            facts.attempt_operation_id = Some(operation_id);
        });
    }

    /// An owner task proved its exact cleanup completed.
    pub(super) fn record_owner_release(&self) {
        self.with_facts(|facts| facts.owner_releases += 1);
    }

    /// Typed runtime authority refused this attempt before it reserved a
    /// claim, inserted a registration, or installed any handle.
    pub(super) fn record_rejected_before_effect(&self, refusal: PreEffectRefusal) {
        self.with_facts(|facts| facts.rejected_before_effect = Some(refusal));
    }

    /// `RetainedUncertain` is sticky: a later release inside the same attempt
    /// cannot erase an earlier failure to certify compensation.
    fn settlement_of(facts: &ProvisionSettlementFacts) -> ProvisionEffectSettlement {
        if !facts.retained_details.is_empty() {
            ProvisionEffectSettlement::RetainedUncertain
        } else if facts.owner_releases > 0 {
            ProvisionEffectSettlement::ReleasedByOwner
        } else if let Some(refusal) = facts.rejected_before_effect {
            ProvisionEffectSettlement::NoEffect(refusal)
        } else {
            ProvisionEffectSettlement::Unproven
        }
    }

    /// Read the current classification without consuming retained custody.
    #[cfg(test)]
    pub(crate) fn settlement_for_test(&self) -> ProvisionEffectSettlement {
        self.with_facts(|facts| Self::settlement_of(facts))
    }

    /// An owner task could not certify cleanup. Callers keep compensating.
    pub(super) fn record_retained(&self, detail: impl Into<String>) {
        self.with_facts(|facts| facts.retained_details.push(detail.into()));
    }

    /// Record exact attachment retry custody alongside the retained
    /// classification. The first recorded custody wins: it belongs to the
    /// innermost owner that actually failed to release the attachment.
    pub(super) fn record_retained_attachment(
        &self,
        session_id: &SessionId,
        rollback_authority: ResumedMemberRollbackAuthority,
        detail: impl Into<String>,
    ) {
        self.with_facts(|facts| {
            facts.retained_details.push(detail.into());
            if facts.retained_attachment.is_none() {
                // Capture the ops ordering AT the effect, not at projection
                // time: this is the only moment the two facts are comparable.
                facts.retained_anchor = Some(match facts.attempt_operation_id.clone() {
                    Some(operation_id) => RetainedOperationAnchor::Minted(operation_id),
                    None => RetainedOperationAnchor::NotMintedBeforeEffect,
                });
                facts.retained_attachment = Some((session_id.clone(), rollback_authority));
            }
        });
    }

    /// Project the recorded facts onto a typed failure for `error`.
    pub(super) fn settle_failure(&self, error: MobError) -> ProvisionAttemptFailure {
        self.with_facts(|facts| {
            let settlement = Self::settlement_of(facts);
            let detail = facts.retained_details.join("; ");
            let anchor = if facts.mint_after_retained_record {
                RetainedOperationAnchor::Unproven
            } else {
                facts
                    .retained_anchor
                    .take()
                    .unwrap_or(RetainedOperationAnchor::Unproven)
            };
            // Custody is emitted only when the attempt's own origin is known.
            // Without it the compensation verb would be a guess, and a guessed
            // verb is worse than an explicit "no exact custody".
            let retained = match (facts.attempt_origin, facts.retained_attachment.take()) {
                (Some(session_origin), Some((session_id, rollback_authority))) => {
                    Some(RetainedProvisionEffects {
                        member_ref: MemberRef::from_bridge_session_id(session_id),
                        session_origin,
                        operation_anchor: anchor,
                        rollback_authority,
                        detail,
                    })
                }
                _ => None,
            };
            ProvisionAttemptFailure {
                error,
                settlement,
                retained,
            }
        })
    }
}

/// Physical registration-reload settlement, before the actor authorizes its
/// live materialization. A discarded registration carries its exact successor
/// so later publication cannot be certified by a session-id-only observation.
pub enum MemberRegistrationReload {
    NotCurrent,
    NotDegraded,
    Discarded {
        #[cfg(feature = "runtime-adapter")]
        successor: meerkat_runtime::RuntimeSessionRegistrationWitness,
    },
    #[cfg(feature = "runtime-adapter")]
    Published {
        successor: meerkat_runtime::RuntimeSessionRegistrationWitness,
        publication: ResumedMemberRollbackAuthority,
    },
    /// A durability-ready registration without a committed executor
    /// attachment was unregistered to terminal completion and its live
    /// materialization discarded. The actor must revive the same session.
    #[cfg(feature = "runtime-adapter")]
    Reattach,
}

impl MemberRegistrationReload {
    pub(super) fn disposition(&self) -> super::handle::MemberReloadDisposition {
        match self {
            Self::NotCurrent => super::handle::MemberReloadDisposition::NotCurrent,
            Self::NotDegraded => super::handle::MemberReloadDisposition::NotDegraded,
            Self::Discarded { .. } => super::handle::MemberReloadDisposition::Discarded,
            #[cfg(feature = "runtime-adapter")]
            Self::Published { .. } => super::handle::MemberReloadDisposition::Discarded,
            #[cfg(feature = "runtime-adapter")]
            Self::Reattach => super::handle::MemberReloadDisposition::Reattached,
        }
    }
}

/// What an exact-run stop cancel did to the run a run-start hold found
/// current (#1500). The run can end on its own between the hold and the
/// cancel; that is reported, not treated as a failed stop.
pub(super) fn classify_stop_member_cancel(
    cancelled: Result<bool, meerkat_runtime::RuntimeDriverError>,
    run_id: meerkat_core::lifecycle::RunId,
) -> Result<super::stop_report::MemberStopRun, meerkat_runtime::RuntimeDriverError> {
    use super::stop_report::MemberStopRun;
    match cancelled {
        // The runtime accepted and recorded the cancel for the exact run; an
        // outcome-unknown error is a live-delivery failure after that, and
        // the recorded cancel still ends the run at its next boundary.
        Ok(true)
        | Err(meerkat_runtime::RuntimeDriverError::InterruptDispatchOutcomeUnknown { .. }) => {
            Ok(MemberStopRun::CancelledAtBoundary { run_id })
        }
        Ok(false) => Ok(MemberStopRun::RunEndedBeforeCancel { run_id }),
        // The run's attachment was replaced or the runtime left Running
        // between the hold and the cancel: the run is over.
        Err(
            meerkat_runtime::RuntimeDriverError::StaleAuthority { .. }
            | meerkat_runtime::RuntimeDriverError::NotReady { .. },
        ) => Ok(MemberStopRun::RunEndedBeforeCancel { run_id }),
        Err(error) => Err(error),
    }
}

/// The member stop's answer for a cancel the runtime refused after the
/// stop's run-start hold was placed. A typed `RecoveryRepairBlocked` that
/// `durability_reload_required` confirms means the registration degraded
/// between the hold and the cancel, and the cancel's wait for the session's
/// mutation gate ended on that degradation: the cancel dispatched nothing,
/// so the run is the member's `ReloadRequired` run, never
/// `CancelDispatched`, and the hold stays placed. Any other refusal fails the
/// stop, as before.
#[cfg(feature = "runtime-adapter")]
async fn stop_member_cancel_refusal(
    adapter: &MeerkatMachine,
    session_id: &SessionId,
    error: meerkat_runtime::RuntimeDriverError,
    context: impl FnOnce() -> String,
) -> Result<super::stop_report::MemberStopRun, MobError> {
    if matches!(
        error,
        meerkat_runtime::RuntimeDriverError::RecoveryRepairBlocked { .. }
    ) && adapter
        .durability_reload_required(session_id)
        .await
        .is_some()
    {
        return Ok(super::stop_report::MemberStopRun::ReloadRequired);
    }
    Err(MobError::Internal(format!("{}: {error}", context())))
}

/// What a force cancel or cancel-all-work did to the work the member had
/// admitted at the cancel point.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MemberWorkCancelOutcome {
    /// The run current at the cancel point.
    run: MemberRunCancelOutcome,
    /// The inputs queued at the cancel point, abandoned before any of them
    /// started.
    abandoned_queued_inputs: Vec<meerkat_core::lifecycle::InputId>,
}

/// What a force cancel or cancel-all-work did to the member's run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MemberRunCancelOutcome {
    /// The member had no run.
    NoRun,
    /// The run current when the cancel was taken is cancelled at its next
    /// boundary.
    Cancelled {
        run_id: meerkat_core::lifecycle::RunId,
    },
    /// The run ended before the cancel reached it.
    RunEndedBeforeCancel {
        run_id: meerkat_core::lifecycle::RunId,
    },
}

/// The answer for a member work cancel its runtime refused. The runtime's
/// typed `RecoveryRepairBlocked` from the cancel point is the authority that
/// the member needs a durability reload: it answers the member's
/// `MemberReloadRequired`, whose repair is
/// `MobHandle::reload_member_registration`. Any other refusal stays internal.
pub(super) fn member_work_cancel_error(
    member_identity: &AgentIdentity,
    error: meerkat_runtime::RuntimeDriverError,
    context: impl FnOnce() -> String,
) -> MobError {
    match error {
        meerkat_runtime::RuntimeDriverError::RecoveryRepairBlocked { reason, .. } => {
            MobError::MemberReloadRequired {
                member_id: member_identity.clone(),
                reason,
            }
        }
        error => MobError::Internal(format!("{}: {error}", context())),
    }
}

/// Classify an exact-run cancel's result for the cancel verbs, by type.
///
/// `InterruptDispatchOutcomeUnknown` is a cancel the runtime accepted and
/// recorded for the exact run, and whose live delivery then failed, for
/// example because the run crossed a boundary during the delivery. The
/// recorded cancel still ends the run at its next boundary (meerkat-runtime's
/// `exact_run_boundary_cancel_delivery_failure_keeps_the_recorded_cancel`),
/// so it is `Cancelled`, as the member stop's `classify_stop_member_cancel`
/// reads it.
pub(super) fn classify_member_run_cancel(
    cancelled: Result<bool, meerkat_runtime::RuntimeDriverError>,
    run_id: meerkat_core::lifecycle::RunId,
) -> Result<MemberRunCancelOutcome, meerkat_runtime::RuntimeDriverError> {
    match cancelled {
        Ok(true)
        | Err(meerkat_runtime::RuntimeDriverError::InterruptDispatchOutcomeUnknown { .. }) => {
            Ok(MemberRunCancelOutcome::Cancelled { run_id })
        }
        Ok(false)
        | Err(
            meerkat_runtime::RuntimeDriverError::StaleAuthority { .. }
            | meerkat_runtime::RuntimeDriverError::NotReady { .. },
        ) => Ok(MemberRunCancelOutcome::RunEndedBeforeCancel { run_id }),
        Err(error) => Err(error),
    }
}

/// What a member stop does to the run its run-start hold found current.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberRunCancel {
    /// Leave it running (a turn-driven member under Stop).
    Leave,
    /// Cancel it at its next boundary (Stop).
    AtBoundary,
    /// Cancel it immediately (Shutdown).
    Now,
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait MobProvisioner: Send + Sync {
    /// Whether this exact member delivery path can apply a per-turn LLM
    /// identity at the runtime executor boundary. This is intentionally
    /// member-specific: an actor may host lifecycle adapters alongside direct,
    /// peer-only, or remotely hosted backends that cannot realize an override.
    fn supports_member_turn_llm_reconfigure(&self, _member_ref: &MemberRef) -> bool {
        false
    }

    async fn provision_member(
        &self,
        req: ProvisionMemberRequest,
    ) -> Result<MemberSpawnReceipt, MobError>;

    /// Provision a fresh member and hold it before its publication: its
    /// agent finished under its host's selection and its built surface
    /// verified, its actor not yet serving. See [`HeldMemberProvision`]. A
    /// provisioner that cannot hold its members refuses.
    #[cfg(feature = "runtime-adapter")]
    async fn provision_member_held(
        &self,
        _req: ProvisionMemberRequest,
    ) -> Result<HeldMemberProvision, MobError> {
        Err(MobError::HeldProvisionUnsupported {
            reason: "this provisioner cannot hold a member before its publication".into(),
        })
    }

    #[cfg(feature = "runtime-adapter")]
    async fn provision_member_from_reload_claim(
        &self,
        _req: ProvisionMemberRequest,
        prepared: PreparedSessionMaterialization,
    ) -> Result<MemberSpawnReceipt, MobError> {
        Err(MobError::MemberReloadRefused {
            session_id: prepared.session_id().clone(),
            reason: "provisioner cannot materialize an exact reload registration".to_string(),
        })
    }

    /// Provision a member and, on failure, report typed settlement of the
    /// attempt's own effects.
    ///
    /// This is the cold-resume cancellation seam: an observer deadline or a
    /// dropped caller future never means "did not happen". A caller that is
    /// cancelling must keep cancellation pending until this call reports
    /// [`ProvisionEffectSettlement::ReleasedByOwner`], or until it has
    /// compensated the returned [`RetainedProvisionEffects`] with an
    /// acknowledged rollback.
    ///
    /// The default implementation delegates to [`Self::provision_member`] and
    /// reports [`ProvisionEffectSettlement::Unproven`]: a provisioner that does
    /// not own the local materialization seam cannot certify that its owner
    /// tasks settled. That is deliberately not a claim of "no resources"; it is
    /// the explicit "this provisioner cannot prove it" answer.
    async fn provision_member_settled(
        &self,
        req: ProvisionMemberRequest,
    ) -> Result<MemberSpawnReceipt, ProvisionAttemptFailure> {
        self.provision_member(req)
            .await
            .map_err(ProvisionAttemptFailure::unproven)
    }

    /// Retry the exact owner-side compensation for the effects a failed
    /// attempt retained, WITHOUT the caller reconstructing a provision guard.
    ///
    /// The custody carries a real attachment witness and a typed ops anchor;
    /// the owner that issued it is the only party that knows which
    /// compensation that anchor authorizes. `Ok(())` means the exact retained
    /// effect is settled. `Err` returns the same custody unchanged plus the
    /// newest error, so the caller keeps ownership and stays cancelling.
    ///
    /// `rollback_origin` states whether the failed attempt was a spawn (the
    /// member leaves the roster) or a revival/rebuild (the member stays
    /// seated); see [`RollbackOrigin`].
    ///
    /// The default implementation refuses explicitly: a provisioner that did
    /// not issue this custody cannot compensate it, and a default `Ok` would
    /// be a fabricated settlement.
    async fn retry_retained_provision_cleanup(
        &self,
        retained: RetainedProvisionEffects,
        rollback_origin: RollbackOrigin,
    ) -> Result<(), RetainedProvisionCleanupFailure> {
        let _ = rollback_origin;
        Err(RetainedProvisionCleanupFailure::unsupported(
            retained,
            "this provisioner does not own the local materialization seam that issued the retained custody",
        ))
    }
    async fn abort_member_provision(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        reason: &str,
    ) -> Result<(), MobError>;
    /// Capture the exact executor attachment that a later failed roster
    /// commit is allowed to roll back. Implementations must fail closed when
    /// they cannot prove a live, matching attachment; a SessionId alone is
    /// never rollback authority.
    async fn capture_resumed_member_rollback_authority(
        &self,
        member_ref: &MemberRef,
    ) -> Result<ResumedMemberRollbackAuthority, MobError>;
    /// Release a failed resume provision without archiving its durable
    /// session. The runtime is returned to durable idle and detached from the
    /// failed member incarnation.
    ///
    /// `rollback_origin` states whether the failed attempt was a spawn (the
    /// member leaves the roster, so its operation binding is released and a
    /// coordinator's operation settled) or a revival/rebuild (the member stays
    /// seated and keeps a coordinator-owned binding for its next revival).
    async fn restore_resumed_member(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        original_origin: ProvisionSessionOrigin,
        rollback_authority: &ResumedMemberRollbackAuthority,
        rollback_origin: RollbackOrigin,
    ) -> Result<(), MobError>;
    /// Retire the member and report the typed disposal the provisioner
    /// observed (§19.L4): `Archived` when the mob's archive authority owns
    /// and durably archived the session, `RuntimeReleasedOnlyHostOwned` when
    /// the session's durable record belongs to another host and only the
    /// runtime session + binding were released.
    async fn retire_member(
        &self,
        member_ref: &MemberRef,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError>;

    /// Retire under one owner-minted absolute deadline. Implementations that
    /// do not own a runtime callback boundary may use the ordinary method;
    /// runtime-backed implementations must carry this exact deadline through
    /// cancellation, backlog drain, and finalization-boundary acquisition.
    async fn retire_member_until(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
        deadline: Instant,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError>;

    /// Retire a member whose retirement is archive-only: MobMachine routes
    /// it no runtime retire (it was not materialized in this process when its
    /// retirement started, or its retirement was recovered at a start), or
    /// its host refused its registration, as MobMachine records it. Such a
    /// member holds no owner operation binding in this process unless one
    /// was bound since, so its retirement projects into one only when one is
    /// bound, where the fresh archive of any other member fails closed on a
    /// missing binding. `deadline` bounds it as in
    /// [`Self::retire_member_until`]; without one it retires under
    /// [`Self::retire_member`]'s budget. The default retires it as any
    /// member.
    async fn retire_member_archive_only(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
        deadline: Option<Instant>,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError> {
        match deadline {
            Some(deadline) => {
                self.retire_member_until(member_ref, member_identity, deadline)
                    .await
            }
            None => self.retire_member(member_ref).await,
        }
    }
    async fn interrupt_member(
        &self,
        member_ref: &MemberRef,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
    ) -> Result<(), MobError>;
    /// Stop the member for a mob Stop (#1500): hold its run starts, so input
    /// admitted before the stop stays queued until Resume, and when
    /// `cancel_current_run`, cancel exactly the run the hold found current.
    ///
    /// The default cannot hold: it interrupts as before and reports the
    /// member as not holdable, so the caller never mistakes it for paused.
    async fn stop_member_runtime(
        &self,
        member_ref: &MemberRef,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
        cancel_current_run: bool,
    ) -> Result<super::stop_report::MemberStopOutcome, MobError> {
        if cancel_current_run {
            self.interrupt_member(member_ref, expected_member).await?;
        }
        Ok(super::stop_report::MemberStopOutcome {
            run: super::stop_report::MemberStopRun::Interrupted,
            starts: super::stop_report::MemberRunStarts::NotHoldable {
                reason: super::stop_report::NotHoldableReason::ProvisionerLacksCapability,
            },
        })
    }
    /// [`Self::stop_member_runtime`] for a mob Shutdown: hold the member's run
    /// starts and cancel the run the hold found current immediately, not at
    /// its next boundary. Shutdown means stop now; Stop keeps the boundary
    /// cancel so the member can resume its work.
    ///
    /// The default has no immediate cancel and cancels as Stop does.
    async fn stop_member_runtime_now(
        &self,
        member_ref: &MemberRef,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
    ) -> Result<super::stop_report::MemberStopOutcome, MobError> {
        self.stop_member_runtime(member_ref, expected_member, true)
            .await
    }

    /// Cancel the work the member had admitted when the cancel was taken
    /// (force cancel, cancel all work): its current run, exactly that run, at
    /// its next boundary, and the input it held queued. Input admitted after
    /// the cancel is untouched. `Ok(())` means the member has no admitted work
    /// left that this cancel is responsible for. A member runtime that needs a
    /// durability reload refuses typed as `member_identity`'s
    /// [`MobError::MemberReloadRequired`]. The default interrupts the member.
    async fn cancel_member_admitted_work(
        &self,
        member_ref: &MemberRef,
        _member_identity: &AgentIdentity,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
    ) -> Result<(), MobError> {
        self.interrupt_member(member_ref, expected_member).await
    }

    /// Release a hold taken by [`Self::stop_member_runtime`] (Resume).
    async fn release_member_run_starts(
        &self,
        _member_ref: &MemberRef,
        _expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
        _reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        Ok(())
    }
    /// Stage a run-start hold the member's runtime registration applies
    /// (#1500), so a restored member starts no run before `reason` is
    /// released. Only a runtime this process hosts can be held this way; the
    /// default holds nothing.
    async fn stage_member_registration_run_start_hold(
        &self,
        _member_ref: &MemberRef,
        _reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        Ok(())
    }
    /// Stage a run-start hold that the member's next runtime registration
    /// applies (#1500), without holding the registration that is current: a
    /// mob Stop stages `MobStop` this way and then holds the member with
    /// [`Self::stop_member_runtime`], so a registration that replaces the
    /// held one while the mob is Stopped (a reload) is held too. The reason
    /// stays staged until [`Self::release_member_run_starts`] releases it or
    /// [`Self::unstage_member_registration_run_start_hold`] removes it. Only
    /// a runtime this process hosts is staged; the default stages nothing.
    async fn stage_member_registration_run_start_hold_only(
        &self,
        _member_ref: &MemberRef,
        _reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        Ok(())
    }
    /// Remove a run-start hold staged for the member's runtime registration
    /// (#1500), and nothing more: a hold the current registration already
    /// applies stays in place. For a member that is gone for good (retired,
    /// torn down by Shutdown, disposed by destroy), so that a later
    /// registration of the same session is not held for it, and for a
    /// restore that drops a `MobStop` an earlier incarnation staged before
    /// any member registers. The default removes nothing.
    async fn unstage_member_registration_run_start_hold(
        &self,
        _member_ref: &MemberRef,
        _reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        Ok(())
    }
    async fn hard_cancel_member(
        &self,
        member_ref: &MemberRef,
        reason: &str,
    ) -> Result<(), MobError>;
    /// Hard-cancel a PLACED member over the supervisor bridge (DEC-P6E-8).
    /// Placement is the CALLER's machine fact (ADJ-24: never the ref shape)
    /// and the caller has already gated on the recorded host
    /// `hard_cancel_member` capability. Default = typed reject (never a
    /// silent fallback).
    async fn hard_cancel_placed_member(
        &self,
        member_ref: &MemberRef,
        expected_member: &super::bridge_protocol::BridgeMemberIncarnation,
        reason: &str,
    ) -> Result<(), MobError> {
        let _ = (member_ref, expected_member, reason);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "this provisioner serves no placed hard-cancel bridge lane".to_string(),
        })
    }
    /// Run-fenced Stop of one exact run of a LOCAL member: stop
    /// `expected_run_id` through the member session's MeerkatMachine and
    /// terminalize every contributor bound to it. Default = typed reject.
    async fn stop_member_run(
        &self,
        member_ref: &MemberRef,
        expected_run_id: &CoreRunId,
        reason: &str,
    ) -> Result<meerkat_contracts::WireRunStopReceipt, MobError> {
        let _ = (member_ref, expected_run_id, reason);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "this provisioner serves no run-fenced member stop".to_string(),
        })
    }
    /// Run-fenced Stop of one exact run of a PLACED member over the
    /// supervisor bridge (`StopMemberRun`). Placement is the caller's machine
    /// fact and the caller has already gated on the recorded host
    /// `hard_cancel_member` capability. Default = typed reject.
    async fn stop_placed_member_run(
        &self,
        member_ref: &MemberRef,
        expected_member: &super::bridge_protocol::BridgeMemberIncarnation,
        expected_run_id: &CoreRunId,
        reason: &str,
    ) -> Result<meerkat_contracts::WireRunStopReceipt, MobError> {
        let _ = (member_ref, expected_member, expected_run_id, reason);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "this provisioner serves no placed run-fenced stop bridge lane".to_string(),
        })
    }
    /// Settle the run a LOCAL member's runtime retained, without resuming it
    /// and without a model request, through the member session's
    /// MeerkatMachine (`settle_retained_run`). A session with no runtime
    /// registration in this process is `member_identity`'s
    /// [`MobError::MemberSessionNotLive`]. Default = typed reject.
    async fn settle_member_retained_run(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
    ) -> Result<meerkat_runtime::RetainedRunSettlement, MobError> {
        let _ = (member_ref, member_identity);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "this provisioner serves no retained-run settle".to_string(),
        })
    }
    /// Ask a LOCAL member's next compaction check to compact, through the
    /// member session's MeerkatMachine (`request_compaction`). A session
    /// with no runtime registration in this process is `member_identity`'s
    /// [`MobError::MemberSessionNotLive`]. Default = typed reject.
    async fn request_member_compaction(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
    ) -> Result<meerkat_runtime::CompactionRequestReceipt, MobError> {
        let _ = (member_ref, member_identity);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "this provisioner serves no compaction request".to_string(),
        })
    }
    /// Level-triggered cancellation of one exact tracked placed input.
    /// Implementations must preserve the full residency fence and return only
    /// an authenticated, replay-stable host receipt; transport failure is
    /// ambiguous and the caller retries this same command without resending
    /// the work input.
    async fn cancel_tracked_placed_input(
        &self,
        member_ref: &MemberRef,
        expected_member: &super::bridge_protocol::BridgeMemberIncarnation,
        input_id: &str,
    ) -> Result<super::bridge_protocol::BridgeTrackedInputCancelResponse, MobError> {
        let _ = (member_ref, expected_member, input_id);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "this provisioner serves no tracked placed-input cancellation lane".to_string(),
        })
    }
    /// Run one turn on the member and report its outcome.
    ///
    /// For a runtime-backed member the outcome is the admitted input's
    /// terminal. An execution attempt that fails while the runtime still owes
    /// the input a run (it retries the input within its bounded attempts)
    /// does not end the call: an error is the input's final failure, and an
    /// attempt that fails before a retry delivers the turn is a success.
    async fn start_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
    ) -> Result<(), MobError>;
    /// `start_turn` variant surfacing the bridge request envelope id for
    /// PLACED members (DEC-P6E-19): the member-side input's `InteractionId`
    /// IS that envelope id, so the pumped interaction terminals carry it and
    /// remote completion waiters can key on it. Local completions have no
    /// envelope — `None` is the local realization, not a fallback.
    async fn start_turn_with_receipt(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
    ) -> Result<Option<String>, MobError> {
        self.start_turn(member_ref, req).await.map(|()| None)
    }
    /// Start a turn using actor-minted placement authority and stable
    /// interaction correlation for a placed delivery. The payload `input_id`
    /// survives idempotent resend/dedup and is stamped by the member runtime
    /// onto its interaction terminal. Local realizations receive no context
    /// and return `None`.
    async fn start_turn_with_correlation(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
        placed: Option<PlacedTurnDeliveryContext>,
    ) -> Result<Option<String>, MobError> {
        if placed.is_some() {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "this provisioner does not implement the placed turn correlation lane"
                    .to_string(),
            });
        }
        self.start_turn_with_receipt(member_ref, req).await
    }
    /// Deliver a directive-bearing flow turn to a placed member (§18 O1,
    /// DEC-P6F-4): `DeliverMemberInput` with `payload.turn = Some(directive)`
    /// at the CALLER-minted `input_id`, ADJ-4 single-resend class. Default =
    /// typed reject (never a silent fallback).
    async fn deliver_turn_directive(
        &self,
        member_ref: &MemberRef,
        request: super::remote_flow_ticket::TurnDirectiveDelivery,
    ) -> Result<super::remote_flow_ticket::BridgeDeliveryOutcomeReceipt, MobError> {
        let _ = (member_ref, request);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "turn directives are not supported by this provisioner".to_string(),
        })
    }
    async fn admit_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
    ) -> Result<(), MobError>;
    /// [`Self::admit_turn`], answering the member session's canonical
    /// admission of the turn's input: `Some` when the member's runtime
    /// admitted it, with the input id its accept outcome names (never a
    /// requested id); `None` when no runtime admission is observed, as for a
    /// member that is not runtime-backed or a delivery to a peer. The default
    /// answers `None` after [`Self::admit_turn`].
    async fn admit_turn_with_admission(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
    ) -> Result<Option<super::handle::MemberInputAdmission>, MobError> {
        self.admit_turn(member_ref, req).await.map(|()| None)
    }
    /// Admit a turn and resolve `completion_tx` from the authoritative runtime
    /// completion boundary without holding the mob actor until completion.
    async fn admit_tracked_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
        completion_tx: super::handle::ExactTurnCompletionSender,
        llm_identity_applied_tx: Option<super::handle::MemberTurnLlmIdentityAppliedSender>,
    ) -> Result<(), MobError> {
        let _ = (member_ref, req, completion_tx, llm_identity_applied_tx);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "tracked completion is not supported by this provisioner".to_string(),
        })
    }
    /// Host-designated conversational input with exact replay semantics.
    /// Implementations must not emulate this through an autonomous inbox.
    async fn admit_host_human_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
        completion_tx: Option<super::handle::ExactTurnCompletionSender>,
    ) -> Result<(), MobError> {
        let _ = (member_ref, req, completion_tx);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::AutonomousHost,
            reason: "host human input is not supported by this provisioner".to_string(),
        })
    }
    /// Admit an already-bound governed input to the member's session
    /// through native admission, exactly as bound. The mob never builds,
    /// rebinds or alters it; refusal stays the runtime's typed verdict.
    /// Returns the session's canonical admission unchanged. A supplied
    /// `custody` is handed to that native admission, which settles it; an
    /// implementation that does not attempt admission drops it, settling
    /// `NotAdmitted`.
    #[cfg(feature = "runtime-adapter")]
    async fn admit_governed_input(
        &self,
        member_ref: &MemberRef,
        input: meerkat_runtime::Input,
        completion_tx: super::handle::ExactTurnCompletionSender,
        custody: Option<super::handle::GovernedInputCustody>,
    ) -> Result<super::handle::MemberInputAdmission, MobError> {
        let _ = (member_ref, input, completion_tx, custody);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "governed input is not supported by this provisioner".to_string(),
        })
    }
    async fn admit_turn_for_operation(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        req: StartTurnRequest,
    ) -> Result<(), MobError> {
        let _ = operation_id;
        self.admit_turn(member_ref, req).await
    }
    async fn start_flow_step(
        &self,
        member_ref: &MemberRef,
        run_id: &crate::RunId,
        step_id: &crate::StepId,
        req: StartTurnRequest,
    ) -> Result<(), MobError> {
        let _ = (run_id, step_id);
        self.start_turn(member_ref, req).await
    }
    async fn interaction_event_injector(
        &self,
        bridge_session_id: &SessionId,
    ) -> Option<Arc<dyn SubscribableInjector>>;
    async fn is_member_active(&self, member_ref: &MemberRef) -> Result<Option<bool>, MobError>;
    /// Subscribe to the member session's turn activity before a stop
    /// interrupts it, so the stop can await the end of the turn as a typed
    /// signal. `None` means the member has no observable session activity
    /// (mirroring [`Self::is_member_active`]).
    async fn subscribe_member_activity(
        &self,
        member_ref: &MemberRef,
    ) -> Result<Option<super::session_service::MemberSessionActivity>, MobError>;
    /// Prepare one machine-owned local session for the explicit mob-resume
    /// seam. Returns `true` only when the caller must rebuild the live
    /// session: an exact attachment owned by another provisioner incarnation
    /// was retired, an unattached live actor was discarded, or this
    /// provisioner's exact attachment has lost its actor and must be replaced
    /// through the canonical materialization transaction. Returns `false`
    /// when this provisioner already owns the complete active incarnation (or
    /// when no runtime adapter participates).
    ///
    /// Implementations must never adopt or migrate attachment-local queued
    /// work. Any retirement must be fenced by the machine-minted exact
    /// attachment witness.
    async fn prepare_member_session_for_explicit_resume(
        &self,
        session_id: &SessionId,
        deadline: Instant,
        admission: Option<super::state::LifecycleAdmissionSignal>,
    ) -> Result<bool, MobError>;
    /// Retire this provisioner's own live exact attachment of `session_id`
    /// at the explicit mob-resume seam, because the member's live actor runs
    /// another auth binding than its resume spec names: a live actor is never
    /// reused on another binding. The attachment is retired as
    /// [`Self::prepare_member_session_for_explicit_resume`] retires one it
    /// does not own (same exact witness fence, attachment-local queued work
    /// never adopted), and the caller rebuilds the member on its spec at
    /// once. Because that rebuild follows at once, the eligible inputs queued
    /// on the retired registration stay durably queued for the rebuilt one (a
    /// requeue with the default max age, as a graceful process shutdown keeps
    /// them), so a run queued while the mob was stopped runs on the binding
    /// the spec names, never on the old one. The requeue applies only there:
    /// a retirement no rebuild follows ends them as stopped, since nothing
    /// would run them before the member's next wake.
    /// Returns `true` when the caller must rebuild, `false` when nothing was
    /// retired (no runtime adapter participates). Default: `false`.
    async fn retire_live_member_session_for_explicit_resume(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<bool, MobError> {
        let _ = (session_id, deadline);
        Ok(false)
    }
    async fn ensure_runtime_session_state(&self, member_ref: &MemberRef) -> Result<(), MobError> {
        let _ = member_ref;
        Ok(())
    }
    /// Quiesce and discard the member's durability-degraded runtime
    /// registration in place (#1102 section 5), retaining its bound operation
    /// identity for the cold successor. Returns `NotDegraded` without touching
    /// a healthy registration and `NotCurrent` when the session has none. The
    /// caller re-registers the executor for the same session afterwards.
    /// Default = typed reject: only runtime-backed provisioners own
    /// registrations.
    async fn reload_degraded_runtime_registration(
        &self,
        member_ref: &MemberRef,
        deadline: Instant,
    ) -> Result<MemberRegistrationReload, MobError> {
        let _ = (member_ref, deadline);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "runtime registration reload is not supported by this provisioner".to_string(),
        })
    }

    #[cfg(feature = "runtime-adapter")]
    async fn record_reload_publication(
        &self,
        _member_ref: &MemberRef,
        _successor: &meerkat_runtime::RuntimeSessionRegistrationWitness,
        _publication: ResumedMemberRollbackAuthority,
    ) -> Result<(), MobError> {
        Err(MobError::Internal(
            "provisioner cannot retain reload publication custody".to_string(),
        ))
    }

    #[cfg(feature = "runtime-adapter")]
    async fn finish_reload_restoration(
        &self,
        _member_ref: &MemberRef,
        _successor: &meerkat_runtime::RuntimeSessionRegistrationWitness,
    ) -> Result<(), MobError> {
        Err(MobError::Internal(
            "provisioner cannot settle reload restoration custody".to_string(),
        ))
    }
    async fn comms_runtime(&self, member_ref: &MemberRef) -> Option<Arc<dyn CoreCommsRuntime>>;
    async fn trusted_peer_spec(
        &self,
        member_ref: &MemberRef,
        fallback_name: &str,
        fallback_peer_id: &str,
    ) -> Result<TrustedPeerDescriptor, MobError>;
    async fn trusted_peer_spec_for_operation(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        fallback_name: &str,
        fallback_peer_id: &str,
    ) -> Result<TrustedPeerDescriptor, MobError> {
        let _ = operation_id;
        self.trusted_peer_spec(member_ref, fallback_name, fallback_peer_id)
            .await
    }
    /// Publish operation readiness for an exact endpoint that was already
    /// resolved and durably journaled by the mob spawn owner.
    ///
    /// Implementations must not re-resolve or substitute endpoint material.
    async fn publish_trusted_peer_spec_for_operation(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        trusted_peer: TrustedPeerDescriptor,
    ) -> Result<(), MobError>;
    async fn reconcile_peer_only_trust(
        &self,
        member_ref: &MemberRef,
        desired_trust: Option<&PeerOnlyTrustOverlay>,
        rebind_authority: Option<&PeerOnlyRebindAuthority>,
    ) -> Result<PeerOnlyTrustReconcileReport, MobError> {
        let _ = (member_ref, desired_trust, rebind_authority);
        Ok(PeerOnlyTrustReconcileReport::default())
    }
    /// Complete or replay the V5 direct-member bind ceremony for one exact
    /// Mob-owned semantic incarnation. The caller must durably reserve the
    /// DirectBindPending row before invoking this method.
    async fn adopt_peer_only_direct_member(
        &self,
        member_ref: &MemberRef,
        incarnation: super::bridge_protocol::BridgeDirectMemberIncarnation,
    ) -> Result<super::bridge_protocol::BridgeDirectMemberFence, MobError> {
        let _ = (member_ref, incarnation);
        Err(MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "provisioner does not implement V5 direct-member adoption".to_string(),
        })
    }
    /// Resolve the live canonical mob-child lifecycle operation for an
    /// existing member bridge.
    async fn active_operation_id_for_member(&self, member_ref: &MemberRef) -> Option<OperationId>;
    async fn bind_member_owner_context(
        &self,
        member_ref: &MemberRef,
        owner_bridge_session_id: SessionId,
        ops_registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<(), MobError>;

    /// Process delivery endpoint owned by this provisioner's mob actor.
    #[cfg(feature = "runtime-adapter")]
    fn composition_signal_dispatcher(
        &self,
    ) -> Option<meerkat_runtime::meerkat_machine::MeerkatCompositionSignalDispatcher> {
        None
    }

    /// The live mob operator authority of every member session this
    /// provisioner built in a local session, which the runtime's read of a
    /// member session's spawn grant reads (see `MemberSessionAuthorities`). A
    /// provisioner that builds no local member session has none.
    fn member_session_authorities(
        &self,
    ) -> Option<Arc<super::member_session_authority::MemberSessionAuthorities>> {
        None
    }

    /// Settle the adapter-local operation binding of the session an explicit
    /// resume just repointed a member away from (its snapshot was lost and a
    /// persisted successor session was selected).
    ///
    /// A parent-owned member moves to the successor under the same
    /// coordinator owner while that owner context is live, otherwise it is
    /// left to its generated self-owned bind; either way the coordinator's
    /// operation for the superseded session is settled and the superseded
    /// binding dropped. Provisioners that keep no adapter-local session
    /// operation bindings have nothing to settle.
    async fn settle_session_ops_binding_for_explicit_resume_repoint(
        &self,
        superseded_session_id: &SessionId,
        successor_session_id: &SessionId,
    ) -> Result<(), MobError> {
        let _ = (superseded_session_id, successor_session_id);
        Ok(())
    }

    /// Re-establish the generated owner binding MobMachine authorized for a
    /// committed member after an explicit same-handle resume commit.
    ///
    /// Unlike [`Self::bind_member_owner_context`], a session member that is
    /// still bound under a coordinator's spawn-time owner context keeps that
    /// published binding: resume never re-owns a parent-owned operation.
    /// Every other binding shape keeps the strict bind semantics. The default
    /// delegates to the strict bind.
    async fn restore_member_owner_context_for_explicit_resume(
        &self,
        member_ref: &MemberRef,
        owner_bridge_session_id: SessionId,
        ops_registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<(), MobError> {
        self.bind_member_owner_context(member_ref, owner_bridge_session_id, ops_registry)
            .await
    }

    /// Rebind a recovered committed placed member to its exact pre-minted
    /// operation.  Unlike the ordinary endpoint-source path this must never
    /// discover or create another operation.
    async fn bind_placed_member_owner_context_exact(
        &self,
        member_ref: &MemberRef,
        owner_bridge_session_id: SessionId,
        ops_registry: Arc<dyn OpsLifecycleRegistry>,
        display_name: String,
        provision_operation_id: OperationId,
        recovery_expectation: PlacedOperationRecoveryExpectation,
    ) -> Result<(), MobError> {
        let _ = (
            member_ref,
            owner_bridge_session_id,
            ops_registry,
            display_name,
            provision_operation_id,
            recovery_expectation,
        );
        Err(MobError::Internal(
            "this provisioner cannot bind an exact placed operation owner context".to_string(),
        ))
    }

    /// Materialize a member on a bound member host (multi-host §7.3): send
    /// `MaterializeMember` over the supervisor bridge and validate the
    /// transport facts of the typed ack. Default: typed unsupported — only
    /// the bridge-holding provisioner realizes it (DEC-P3-5).
    async fn materialize_member(
        &self,
        req: MaterializeMemberRequest,
    ) -> Result<MaterializedSpawnReceipt, MobError> {
        let _ = req;
        Err(MobError::Internal(
            "this provisioner cannot materialize members on a bound host (no supervisor bridge)"
                .to_string(),
        ))
    }

    /// §19.L3: full durable disposal of a host-materialized member on its
    /// owning host. The ONE disposal verb for placed members; also the
    /// orphan-reconciliation verb (same admission, same reply). Default:
    /// typed unsupported.
    async fn release_host_member(
        &self,
        request: HostMemberReleaseRequest,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError> {
        let _ = request;
        Err(MobError::Internal(
            "this provisioner cannot release host-materialized members (no supervisor bridge)"
                .to_string(),
        ))
    }

    /// Abort the exact pre-dispatch operation anchor after remote member
    /// absence has been certified and before its Pending carrier is deleted.
    /// The registry is re-derived from the carrier's owner session on cold
    /// recovery; `NotFound` and an already-terminal abort are idempotent.
    async fn abort_placed_provision_operation(
        &self,
        operation_owner_session_id: &SessionId,
        provision_operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        let _ = (
            operation_owner_session_id,
            provision_operation_id,
            display_name,
        );
        Err(MobError::Internal(
            "this provisioner cannot resolve a placed operation-owner registry".to_string(),
        ))
    }

    /// Ensure the exact operation named by a committed carrier is Running.
    /// Because nonterminal registry rows are not process-durable, absence is
    /// repaired by registering and starting the SAME id/full tuple;
    /// Provisioning is started and Running is accepted.  This never mints or
    /// discovers another id.
    async fn ensure_committed_placed_provision_operation(
        &self,
        operation_owner_session_id: &SessionId,
        provision_operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        let _ = (
            operation_owner_session_id,
            provision_operation_id,
            display_name,
        );
        Err(MobError::Internal(
            "this provisioner cannot ensure a committed placed operation-owner registry"
                .to_string(),
        ))
    }

    /// Drop the exact registry binding a placed materialization bound for its
    /// committed operation, without touching the operation itself. Used when a
    /// revived runtime's acknowledged endpoint is refused, so no registry row
    /// stays bound to an endpoint nothing durable vouches for. An absent
    /// binding is idempotent.
    async fn clear_placed_member_binding_exact(
        &self,
        operation_owner_session_id: &SessionId,
        provision_operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        let _ = (
            operation_owner_session_id,
            provision_operation_id,
            display_name,
        );
        Err(MobError::Internal(
            "this provisioner holds no placed operation bindings".to_string(),
        ))
    }

    /// Terminalize the exact committed placed operation after durable member
    /// retirement and before carrier deletion.  Missing is restart-idempotent;
    /// this must never reconstruct an active operation.
    async fn retire_committed_placed_provision_operation(
        &self,
        operation_owner_session_id: &SessionId,
        provision_operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        let _ = (
            operation_owner_session_id,
            provision_operation_id,
            display_name,
        );
        Err(MobError::Internal(
            "this provisioner cannot retire a committed placed operation-owner registry"
                .to_string(),
        ))
    }

    /// Re-enable checkpointer gates a host cancelled. Resume and Reset call
    /// this; the mob itself never cancels them.
    async fn rearm_all_checkpointers(&self) {}
}

#[cfg(feature = "runtime-adapter")]
#[derive(Clone)]
pub struct SessionBackend {
    session_service: Arc<dyn MobSessionService>,
    runtime_adapter: Option<Arc<MeerkatMachine>>,
    workgraph_service: Option<meerkat::WorkGraphService>,
    ops_adapter: Arc<super::ops_adapter::MobOpsAdapter>,
    // Capability index for runtime bridge sidecars keyed by registered runtime
    // session identity. This map is never lifecycle truth; canonical
    // registration/attachment truth stays in MeerkatMachine.
    runtime_sessions: Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
    explicit_resume_retirements:
        Arc<StdMutex<HashMap<SessionId, ExplicitResumeAttachmentRetirement>>>,
    reload_registrations: Arc<Mutex<HashMap<SessionId, Arc<Mutex<ReloadRegistrationCustody>>>>>,
    reload_materialization_claim: Option<Arc<Mutex<Option<PreparedSessionMaterialization>>>>,
    composition_signal_dispatcher:
        Option<meerkat_runtime::meerkat_machine::MeerkatCompositionSignalDispatcher>,
    // DEC-P3H-5: the extracted disposal arc, sharing this backend's
    // `runtime_sessions` sidecar map. The backend delegates its disposal
    // verbs here (one implementation, two instance owners).
    disposal: MemberSessionDisposalArc,
    // Per-attempt settlement ledger installed by `provision_member_settled`
    // on a cheap clone of this backend. `None` on the shared instance: the
    // ordinary `provision_member` contract records nothing.
    settlement_ledger: Option<Arc<ProvisionSettlementLedger>>,
    // Optional host selection of each member's scoped destination; the
    // backend installs it on the member's exact registration.
    member_runtime_registration_hook: Option<Arc<dyn super::MemberRuntimeRegistrationHook>>,
    // The routes of the surface gates this backend installed, shared by its
    // clones, so a later transaction on a registration that kept its gate
    // receives that gate's decision.
    member_surface_gate_routes: super::registration_hook::MemberSurfaceGateRoutes,
    // Optional host check before a durable worker's interrupted run resumes;
    // the backend binds it on the exact registration of each durable worker
    // it provisions (a host's placed-member materialization binds none).
    durable_resume: Option<super::durable_resume::DurableResumeBinding>,
    // The live mob operator authority of every member session this backend
    // provisions, shared by its clones: each member build carries a receiver
    // for its session (see `provision_member_until_created`).
    member_session_authorities: Arc<super::member_session_authority::MemberSessionAuthorities>,
    // The shared work guard of the mob actor this backend provisions for
    // (see `work_guard`), shared by its clones: every owner task this
    // backend detaches on that actor's side holds a guard from it. A backend
    // built with no actor behind it keeps a counter of its own.
    work_guards: super::work_guard::WorkGuardCounter,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Clone)]
struct ExplicitResumeAttachmentRetirement {
    completion: Arc<Mutex<oneshot::Receiver<Result<bool, MobError>>>>,
}

/// What the explicit-resume retirement does with this provisioner's own
/// exact attachment when its actor is live.
#[cfg(feature = "runtime-adapter")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum OwnLiveAttachment {
    /// Keep it: it is the complete active incarnation.
    Keep,
    /// Retire it for the member's rebuild, which follows at once: its actor
    /// runs another auth binding than the member's resume spec names.
    Retire,
    /// Retire it with no rebuild after it: the live materialization of a
    /// seat session a retryable wake keeps, released so that the member is
    /// Dormant until its next wake.
    Release,
}

#[cfg(feature = "runtime-adapter")]
impl OwnLiveAttachment {
    /// The disposition, for the inputs queued on the registration the
    /// retirement ends, of a retirement the member's rebuild on the binding
    /// its resume request names follows at once: the eligible ones are kept
    /// durably queued for the rebuilt registration, as a graceful process
    /// shutdown keeps them, so a run queued while the mob was stopped runs on
    /// that binding. The requeue applies only where that rebuild follows at
    /// once. `None`, which ends them as stopped as it always did, for a
    /// takeover and for a release no rebuild follows: a requeue there would
    /// leave a Dormant member holding queued work that nothing wakes it to
    /// run, its waiters told not to resubmit.
    fn requeue_for_rebuild(self) -> Option<meerkat_runtime::UnregisterQueuedInputs> {
        match self {
            Self::Keep | Self::Release => None,
            Self::Retire => Some(meerkat_runtime::UnregisterQueuedInputs::Requeue {
                max_age: meerkat_runtime::UnregisterQueuedInputs::DEFAULT_MAX_AGE,
            }),
        }
    }
}

/// Exact physical capabilities retained across retryable cold-recovery
/// failures, independently of the live sidecar index cleared by teardown.
#[cfg(feature = "runtime-adapter")]
struct ReloadRegistrationCustody {
    registration: meerkat_runtime::RuntimeSessionRegistrationWitness,
    attachment: RuntimeExecutorAttachmentWitness,
    actor: meerkat_session::LiveSessionActorWitness,
    ops_binding: Option<super::ops_adapter::ReloadRequiredSessionOpsBindingWitness>,
    phase: ReloadRegistrationPhase,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Clone)]
enum ReloadRegistrationPhase {
    Degraded,
    ColdSuccessor(meerkat_runtime::RuntimeSessionRegistrationWitness),
    Restoring(meerkat_runtime::RuntimeSessionRegistrationWitness),
    Published {
        successor: meerkat_runtime::RuntimeSessionRegistrationWitness,
        publication: ResumedMemberRollbackAuthority,
    },
    ClaimCleanup {
        successor: meerkat_runtime::RuntimeSessionRegistrationWitness,
        retained: Arc<Mutex<Option<RetainedReloadClaimCleanup>>>,
    },
}

#[cfg(feature = "runtime-adapter")]
struct RetainedReloadClaimCleanup {
    prepared: PreparedSessionMaterialization,
    failure: ProvisionAttemptFailure,
}

#[cfg(all(test, feature = "runtime-adapter"))]
type ReloadWarmClaimTestHook = (oneshot::Sender<()>, oneshot::Receiver<()>);

#[cfg(all(test, feature = "runtime-adapter"))]
static RELOAD_WARM_CLAIM_TEST_HOOKS: std::sync::LazyLock<
    StdMutex<HashMap<SessionId, ReloadWarmClaimTestHook>>,
> = std::sync::LazyLock::new(|| StdMutex::new(HashMap::new()));

/// Test seam: parks a held setup's owned create right before it awaits its
/// prepared registration witness, so a test can end the setup's bound during
/// that wait. Inert unless armed for the session.
#[cfg(all(test, feature = "runtime-adapter"))]
static OWNED_CREATE_REGISTRATION_WITNESS_TEST_HOOKS: std::sync::LazyLock<
    StdMutex<HashMap<SessionId, ReloadWarmClaimTestHook>>,
> = std::sync::LazyLock::new(|| StdMutex::new(HashMap::new()));

/// Test seam: the owned create's abort, after it ran, reports a failure for
/// the armed session, so a test can observe how a stopped create keeps an
/// unconfirmed cleanup. Inert unless armed for the session.
#[cfg(all(test, feature = "runtime-adapter"))]
static OWNED_CREATE_ABORT_FAILURE_TEST_HOOKS: std::sync::LazyLock<
    StdMutex<std::collections::HashSet<SessionId>>,
> = std::sync::LazyLock::new(|| StdMutex::new(std::collections::HashSet::new()));

#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) fn arm_owned_create_before_registration_witness_for_test(
    session_id: SessionId,
) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    assert!(
        OWNED_CREATE_REGISTRATION_WITNESS_TEST_HOOKS
            .lock()
            .expect("owned create registration witness hook")
            .insert(session_id, (entered_tx, release_rx))
            .is_none()
    );
    (entered_rx, release_tx)
}

#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) fn arm_owned_create_abort_failure_for_test(session_id: SessionId) {
    assert!(
        OWNED_CREATE_ABORT_FAILURE_TEST_HOOKS
            .lock()
            .expect("owned create abort failure hook")
            .insert(session_id)
    );
}

/// The channels of one armed [`STOP_MEMBER_CANCEL_TEST_HOOKS`] entry: the
/// stop reached its cancel, the test lets the cancel run, and the cancel
/// answered (signalled by dropping the sender when the stop returns).
#[cfg(all(test, feature = "runtime-adapter"))]
type StopMemberCancelTestHook = (
    oneshot::Sender<()>,
    oneshot::Receiver<()>,
    oneshot::Sender<()>,
);

/// Test seam: parks a member stop that holds the session's run starts and
/// found a run current, right before it cancels that run, so a test can
/// degrade the registration between the hold and the cancel. Inert unless
/// armed for the session.
#[cfg(all(test, feature = "runtime-adapter"))]
static STOP_MEMBER_CANCEL_TEST_HOOKS: std::sync::LazyLock<
    StdMutex<HashMap<SessionId, StopMemberCancelTestHook>>,
> = std::sync::LazyLock::new(|| StdMutex::new(HashMap::new()));

/// Arm [`STOP_MEMBER_CANCEL_TEST_HOOKS`] for `session_id`. Returns the
/// receiver that resolves once the stop reached its cancel, the sender that
/// lets the cancel run, and the receiver that resolves once the cancel
/// answered and the stop returned.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) fn arm_stop_member_cancel_for_test(
    session_id: SessionId,
) -> (
    oneshot::Receiver<()>,
    oneshot::Sender<()>,
    oneshot::Receiver<()>,
) {
    let (reached_tx, reached_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (answered_tx, answered_rx) = oneshot::channel();
    assert!(
        STOP_MEMBER_CANCEL_TEST_HOOKS
            .lock()
            .expect("stop member cancel hook")
            .insert(session_id, (reached_tx, release_rx, answered_tx))
            .is_none()
    );
    (reached_rx, release_tx, answered_rx)
}

/// Where a test pauses an owned actor transaction's cleanup.
#[cfg(all(any(test, feature = "test-support"), feature = "runtime-adapter"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum OwnedCleanupPause {
    /// Right after the exact live actor discard, still holding the
    /// turn-finalization boundary.
    ActorDiscardedUnderBoundary,
    /// Right after the boundary was released, before the prepared
    /// materialization is rolled back.
    BoundaryReleased,
}

/// Test seam: pauses an owned actor transaction's cleanup at one point
/// (entered, release). Inert unless armed for the session and point.
#[cfg(all(any(test, feature = "test-support"), feature = "runtime-adapter"))]
static OWNED_CLEANUP_PAUSES: std::sync::LazyLock<
    StdMutex<HashMap<(SessionId, OwnedCleanupPause), (oneshot::Sender<()>, oneshot::Receiver<()>)>>,
> = std::sync::LazyLock::new(|| StdMutex::new(HashMap::new()));

#[cfg(all(any(test, feature = "test-support"), feature = "runtime-adapter"))]
fn arm_owned_cleanup_pause(
    session_id: SessionId,
    point: OwnedCleanupPause,
) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
    let (paused_tx, paused_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let replaced = OWNED_CLEANUP_PAUSES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert((session_id, point), (paused_tx, release_rx));
    assert!(
        replaced.is_none(),
        "owned actor cleanup pause already armed"
    );
    (paused_rx, release_tx)
}

/// Pause the next owned actor cleanup of `session_id` after its actor
/// discard, while it still holds the turn-finalization boundary. Returns the
/// paused signal and the release sender; sending on or dropping it lets the
/// cleanup go on.
#[cfg(all(any(test, feature = "test-support"), feature = "runtime-adapter"))]
#[doc(hidden)]
pub fn arm_owned_actor_cleanup_rollback_pause_for_test(
    session_id: SessionId,
) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
    arm_owned_cleanup_pause(session_id, OwnedCleanupPause::ActorDiscardedUnderBoundary)
}

/// Pause the next owned actor cleanup of `session_id` after it released the
/// turn-finalization boundary, before it rolls back its prepared
/// materialization. Same signals as
/// [`arm_owned_actor_cleanup_rollback_pause_for_test`].
#[cfg(all(any(test, feature = "test-support"), feature = "runtime-adapter"))]
#[doc(hidden)]
pub fn arm_owned_actor_cleanup_released_boundary_pause_for_test(
    session_id: SessionId,
) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
    arm_owned_cleanup_pause(session_id, OwnedCleanupPause::BoundaryReleased)
}

#[cfg(all(any(test, feature = "test-support"), feature = "runtime-adapter"))]
async fn run_owned_cleanup_pause(session_id: &SessionId, point: OwnedCleanupPause) {
    let pause = OWNED_CLEANUP_PAUSES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(session_id.clone(), point));
    if let Some((paused_tx, release_rx)) = pause {
        let _ = paused_tx.send(());
        let _ = release_rx.await;
    }
}

/// Fault seam: runs in a held member's final serving commit, right after its
/// actor's liveness was read, so a test can complete a competing service
/// discard inside that interval.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) static HELD_FINAL_COMMIT_TEST_HOOKS: std::sync::LazyLock<
    StdMutex<HashMap<SessionId, Box<dyn FnOnce() + Send>>>,
> = std::sync::LazyLock::new(|| StdMutex::new(HashMap::new()));

#[cfg(all(test, feature = "runtime-adapter"))]
static RELOAD_UNUSED_CLAIM_TEST_HOOKS: std::sync::LazyLock<
    StdMutex<HashMap<SessionId, ReloadWarmClaimTestHook>>,
> = std::sync::LazyLock::new(|| StdMutex::new(HashMap::new()));

/// #1251 fault seam: what the next local materialization preparation of one
/// session meets.
#[cfg(all(test, feature = "runtime-adapter"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProvisionPrepareTestFault {
    /// Another owner occupies the session's runtime materialization claim
    /// (a `RetainedActor` registration), so the real unique prepare refuses.
    OccupiedClaim,
    /// Another owner holds an in-flight unique materialization transaction
    /// (a `Prepared` claim) for the session; the test releases it through the
    /// exact rollback captured in [`IN_FLIGHT_CLAIMS_FOR_TEST`].
    InFlightClaim,
    /// The attempt fails having recorded no settlement fact at all.
    UnrecordedFailure,
    /// The attempt leaves a claimed runtime registration behind (residue)
    /// and then fails with no recorded settlement fact.
    RegistrationResidueThenUnrecorded,
}

#[cfg(all(test, feature = "runtime-adapter"))]
static PROVISION_PREPARE_TEST_FAULTS: std::sync::LazyLock<
    StdMutex<HashMap<SessionId, ProvisionPrepareTestFault>>,
> = std::sync::LazyLock::new(|| StdMutex::new(HashMap::new()));

/// #1251 fault seam: the competing owner's in-flight unique materialization
/// transaction captured when `InFlightClaim` fires.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) static IN_FLIGHT_CLAIMS_FOR_TEST: std::sync::LazyLock<
    StdMutex<HashMap<SessionId, meerkat_runtime::PreparedSessionMaterialization>>,
> = std::sync::LazyLock::new(|| StdMutex::new(HashMap::new()));

/// #1251 fault seam: the competing owner's exact handles (its cloneable
/// bindings and registration witness) captured when `OccupiedClaim` fires, so
/// a test can drive that owner after the member reclaimed its claim.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) static OCCUPIED_CLAIM_COMPETITORS_FOR_TEST: std::sync::LazyLock<
    StdMutex<
        HashMap<
            SessionId,
            (
                meerkat_core::SessionRuntimeBindings,
                Option<meerkat_runtime::RuntimeSessionRegistrationWitness>,
            ),
        >,
    >,
> = std::sync::LazyLock::new(|| StdMutex::new(HashMap::new()));

#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) fn arm_provision_prepare_fault_for_test(
    session_id: SessionId,
    fault: ProvisionPrepareTestFault,
) {
    PROVISION_PREPARE_TEST_FAULTS
        .lock()
        .expect("provision prepare fault hook")
        .insert(session_id, fault);
}

#[cfg(all(test, feature = "runtime-adapter"))]
async fn apply_provision_prepare_test_fault(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> Result<(), MobError> {
    let fault = PROVISION_PREPARE_TEST_FAULTS
        .lock()
        .expect("provision prepare fault hook")
        .remove(session_id);
    match fault {
        None => Ok(()),
        Some(ProvisionPrepareTestFault::UnrecordedFailure) => Err(MobError::Internal(format!(
            "test-forced provisioning failure for '{session_id}' with no recorded settlement"
        ))),
        Some(ProvisionPrepareTestFault::RegistrationResidueThenUnrecorded) => {
            let bindings = adapter
                .prepare_bindings(session_id.clone())
                .await
                .map_err(|error| MobError::Internal(error.to_string()))?;
            meerkat_runtime::begin_session_runtime_actor_materialization(&bindings)
                .map_err(|error| MobError::Internal(error.to_string()))?
                .commit()
                .map_err(|error| MobError::Internal(error.to_string()))?;
            Err(MobError::Internal(format!(
                "test-forced provisioning failure for '{session_id}' after registration residue"
            )))
        }
        Some(ProvisionPrepareTestFault::InFlightClaim) => {
            let prepared = adapter
                .prepare_session_materialization(session_id.clone())
                .await
                .map_err(|error| MobError::Internal(error.to_string()))?;
            IN_FLIGHT_CLAIMS_FOR_TEST
                .lock()
                .expect("in-flight claim slot")
                .insert(session_id.clone(), prepared);
            Ok(())
        }
        Some(ProvisionPrepareTestFault::OccupiedClaim) => {
            let bindings = adapter
                .prepare_bindings(session_id.clone())
                .await
                .map_err(|error| MobError::Internal(error.to_string()))?;
            meerkat_runtime::begin_session_runtime_actor_materialization(&bindings)
                .map_err(|error| MobError::Internal(error.to_string()))?
                .commit()
                .map_err(|error| MobError::Internal(error.to_string()))?;
            let registration = adapter
                .session_registration_witness_for_bindings(&bindings)
                .await;
            OCCUPIED_CLAIM_COMPETITORS_FOR_TEST
                .lock()
                .expect("occupied claim competitor slot")
                .insert(session_id.clone(), (bindings, registration));
            Ok(())
        }
    }
}

#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) fn arm_reload_unused_claim_cleanup_for_test(
    session_id: SessionId,
) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    assert!(
        RELOAD_UNUSED_CLAIM_TEST_HOOKS
            .lock()
            .expect("unused claim hook")
            .insert(session_id, (entered_tx, release_rx))
            .is_none()
    );
    (entered_rx, release_tx)
}

#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) fn arm_reload_before_warm_claim_for_test(
    session_id: SessionId,
) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    assert!(
        RELOAD_WARM_CLAIM_TEST_HOOKS
            .lock()
            .expect("reload test hook")
            .insert(session_id, (entered_tx, release_rx))
            .is_none()
    );
    (entered_rx, release_tx)
}

#[cfg(all(test, feature = "runtime-adapter"))]
async fn pause_reload_before_warm_claim_for_test(session_id: &SessionId) {
    let hook = RELOAD_WARM_CLAIM_TEST_HOOKS
        .lock()
        .expect("reload test hook")
        .remove(session_id);
    if let Some((entered, release)) = hook {
        let _ = entered.send(());
        let _ = release.await;
    }
}

#[cfg(feature = "runtime-adapter")]
fn stamp_eager_session_owned_initial_turn_metadata(req: &mut CreateSessionRequest) {
    if req.initial_turn != meerkat_core::service::InitialTurnPolicy::RunImmediately {
        return;
    }
    let build = req
        .build
        .get_or_insert_with(meerkat_core::service::SessionBuildOptions::default);
    build.initial_turn_metadata = Some(meerkat_runtime::runtime_stamped_prompt_turn_metadata(
        build.initial_turn_metadata.take(),
    ));
}

/// Typed outcome of one full member-session disposal through
/// [`MemberSessionDisposalArc::dispose`] (DEC-P3H-6, first-serve column).
///
/// `AlreadyArchived` is a SUCCESS-class fact (the durable terminal already
/// holds); machine-side records fold it into `Archived` while the wire keeps
/// the distinction.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberSessionDisposalVerdict {
    /// Fresh durable archive through the mob lifecycle authority.
    Archived,
    /// Fresh durable archive whose reload-recovered MobOps operation was
    /// terminalized before the successor registry was unregistered.
    ArchivedWithRecoveredOpsRetired,
    /// The archive authority already holds the terminal (or never had a
    /// record and no live runtime remained) — idempotent success.
    AlreadyArchived,
    /// The session's durable record belongs to another host; only the
    /// runtime session and its binding were released.
    RuntimeReleasedOnlyHostOwned,
}

#[cfg(feature = "runtime-adapter")]
struct ArchiveDisposalOutcome {
    disposal: crate::machines::mob_machine::MemberSessionDisposal,
    recovered_ops_retired: bool,
}

#[cfg(feature = "runtime-adapter")]
struct RecoveredSessionOpsRebind {
    session_id: SessionId,
    machine: Arc<MeerkatMachine>,
    ops_adapter: Arc<super::ops_adapter::MobOpsAdapter>,
    successor: RuntimeSessionRegistrationWitness,
    binding: super::ops_adapter::ReloadRequiredSessionOpsBindingWitness,
    registry: Arc<meerkat_runtime::RuntimeOpsLifecycleRegistry>,
    retired: std::sync::atomic::AtomicBool,
}

#[cfg(feature = "runtime-adapter")]
struct QuiescentRuntimeTurnFinalizationBoundary {
    boundary: RuntimeTurnFinalizationBoundaryLease,
    recovered_ops_rebind: Option<Arc<RecoveredSessionOpsRebind>>,
}

/// Per-session holds around the exact cancellation of a queued input during
/// retire: (entered, release, returned).
#[cfg(all(test, feature = "runtime-adapter"))]
type QueuedCancelTestGate = (
    oneshot::Sender<()>,
    oneshot::Receiver<()>,
    oneshot::Sender<()>,
);

#[cfg(all(test, feature = "runtime-adapter"))]
fn queued_cancel_test_gates() -> &'static std::sync::Mutex<HashMap<SessionId, QueuedCancelTestGate>>
{
    static GATES: std::sync::OnceLock<std::sync::Mutex<HashMap<SessionId, QueuedCancelTestGate>>> =
        std::sync::OnceLock::new();
    GATES.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// Hold the next retire of `session_id` after its snapshot found a queued
/// input and before it cancels that input exactly. Returns the entered
/// signal, the release sender, and the signal that the cancellation returned.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) fn arm_queued_cancel_test_gate(
    session_id: SessionId,
) -> (
    oneshot::Receiver<()>,
    oneshot::Sender<()>,
    oneshot::Receiver<()>,
) {
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (returned_tx, returned_rx) = oneshot::channel();
    let replaced = queued_cancel_test_gates()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id, (entered_tx, release_rx, returned_tx));
    assert!(replaced.is_none(), "queued-cancel test gate already armed");
    (entered_rx, release_tx, returned_rx)
}

#[cfg(all(test, feature = "runtime-adapter"))]
async fn enter_queued_cancel_test_gate(session_id: &SessionId) -> Option<oneshot::Sender<()>> {
    let gate = queued_cancel_test_gates()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(session_id);
    let (entered_tx, release_rx, returned_tx) = gate?;
    let _ = entered_tx.send(());
    let _ = release_rx.await;
    Some(returned_tx)
}

/// Per-session holds between retire's pre-boundary step and its
/// turn-finalization boundary acquisition (entered, release).
#[cfg(all(test, feature = "runtime-adapter"))]
fn pre_boundary_step_test_gates()
-> &'static std::sync::Mutex<HashMap<SessionId, (oneshot::Sender<()>, oneshot::Receiver<()>)>> {
    static GATES: std::sync::OnceLock<
        std::sync::Mutex<HashMap<SessionId, (oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    > = std::sync::OnceLock::new();
    GATES.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// Hold the next archive-time retire of `session_id` after its pre-boundary
/// step returned and before it requests the turn-finalization boundary.
/// Returns the entered signal and the release sender.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) fn arm_pre_boundary_step_test_gate(
    session_id: SessionId,
) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let replaced = pre_boundary_step_test_gates()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id, (entered_tx, release_rx));
    assert!(
        replaced.is_none(),
        "pre-boundary step test gate already armed"
    );
    (entered_rx, release_tx)
}

#[cfg(all(test, feature = "runtime-adapter"))]
async fn run_pre_boundary_step_test_gate(session_id: &SessionId) {
    let gate = pre_boundary_step_test_gates()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(session_id);
    if let Some((entered_tx, release_rx)) = gate {
        let _ = entered_tx.send(());
        let _ = release_rx.await;
    }
}

/// Test hook: the next durability reload the turn-finalization boundary of a
/// session's disposal asks for answers the runtime's repair-blocked refusal,
/// once.
#[cfg(test)]
pub(crate) mod disposal_reload_test_hooks {
    use meerkat_core::types::SessionId;
    use std::sync::{Mutex, PoisonError};

    static REFUSED_BOUNDARY_RELOADS: Mutex<Vec<SessionId>> = Mutex::new(Vec::new());

    /// The reason of the refusal [`refuse_next_boundary_reload`] arms.
    pub(crate) const INJECTED_REFUSAL: &str =
        "injected repair-blocked refusal of the disposal's reload";

    /// The next reload the disposal of `session` asks for at its
    /// turn-finalization boundary is refused as repair-blocked, once.
    pub(crate) fn refuse_next_boundary_reload(session: &SessionId) {
        REFUSED_BOUNDARY_RELOADS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(session.clone());
    }

    pub(super) fn take_boundary_reload_refusal(session: &SessionId) -> bool {
        let mut armed = REFUSED_BOUNDARY_RELOADS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match armed.iter().position(|candidate| candidate == session) {
            Some(index) => {
                armed.remove(index);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
fn recovered_ops_after_hook_test_gates()
-> &'static std::sync::Mutex<HashMap<SessionId, (oneshot::Sender<()>, oneshot::Receiver<()>)>> {
    static GATES: std::sync::OnceLock<
        std::sync::Mutex<HashMap<SessionId, (oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    > = std::sync::OnceLock::new();
    GATES.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

#[cfg(feature = "runtime-adapter")]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl meerkat_runtime::MachineSessionArchivePostCommitHook for RecoveredSessionOpsRebind {
    async fn after_runtime_retire_commit(
        &self,
    ) -> Result<(), meerkat_runtime::RuntimeControlPlaneError> {
        let current_registry = self
            .machine
            .ops_lifecycle_registry_if_current_registration(&self.successor)
            .await
            .ok_or_else(|| {
                meerkat_runtime::RuntimeControlPlaneError::Internal(format!(
                    "recovered operation handoff for {} changed before terminalization",
                    self.session_id
                ))
            })?;
        if !Arc::ptr_eq(&current_registry, &self.registry) {
            return Err(meerkat_runtime::RuntimeControlPlaneError::Internal(
                format!(
                    "recovered operation registry for {} changed before terminalization",
                    self.session_id
                ),
            ));
        }
        self.ops_adapter
            .mark_recovered_session_binding_retired_exact(
                &self.session_id,
                &self.binding,
                &(Arc::clone(&self.registry) as Arc<dyn OpsLifecycleRegistry>),
            )
            .map_err(|error| {
                meerkat_runtime::RuntimeControlPlaneError::Internal(error.to_string())
            })?;
        self.retired
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }
}

/// The reusable quiesce → ownership-discriminated archive → runtime
/// unregister disposal arc (DEC-P3H-5), extracted from `SessionBackend` so
/// the member-host materializer can drive the SAME implementation against
/// the daemon's session service. One implementation, two instance owners:
/// `SessionBackend` delegates (behavior byte-identical), and
/// `HostMemberMaterializer` holds its own instance over the daemon's
/// `(service, runtime_adapter)`.
#[cfg(feature = "runtime-adapter")]
#[derive(Clone)]
pub struct MemberSessionDisposalArc {
    session_service: Arc<dyn MobSessionService>,
    runtime_adapter: Option<Arc<MeerkatMachine>>,
    /// Present for the in-process SessionBackend, whose session-operation
    /// binding must follow a recovered cold registration. Host materializers
    /// do not own this adapter-local binding map.
    ops_adapter: Option<Arc<super::ops_adapter::MobOpsAdapter>>,
    /// Capability index for runtime bridge sidecars (never lifecycle truth).
    /// `SessionBackend` shares its own map; the host materializer shares its
    /// executor-residency sidecar map (ADJ-23) so disposal clears the same
    /// entries the materializer registered.
    runtime_sessions: Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
    /// The shared work guard the detached owners of this arc's disposal
    /// steps hold: the mob actor's when a `SessionBackend` of that actor
    /// owns this arc, otherwise a counter of its own that nobody reads (a
    /// host's materializer is not the mob actor's side).
    work_guards: super::work_guard::WorkGuardCounter,
}

/// What a durability-degraded registration became ahead of its exact
/// unregister ([`MemberSessionDisposalArc::discard_degraded_registration_first`]).
#[cfg(feature = "runtime-adapter")]
pub(super) enum DegradedUnregisterStep {
    /// Not degraded, or no longer this exact registration: its exact
    /// unregister proceeds unchanged. Also when the runtime refuses the
    /// discard until a repair (`RecoveryRepairBlocked`), which it does for
    /// reasons it does not type apart: another owner still holds the
    /// registration's teardown (an unregister, stop-cleanup or unregister
    /// finalization coordinator), a user-interrupt dispatch on it has not
    /// settled, its cold recovery cannot run yet, or a boundary commit or run
    /// terminalization on it passed its commit deadline and the store has not
    /// answered it yet. It also refuses an attachment without a teardown
    /// slot, which only guards the invariant that every attachment has one.
    /// The exact unregister then joins that owner, waits within its own
    /// deadline, or is refused until the repair too (behind a commit past its
    /// deadline, its wait for the session's mutation gate ends typed), and a
    /// settlement retries the discard on its next call. A registration whose
    /// runtime loop is still attached keeps its fence until that loop hands
    /// it back: the discard hands off the session's degraded settlement,
    /// which detaches the loop once the fence is free (hard-cancelling the
    /// loop's exact current run), and then claims that handoff. A
    /// registration that no runtime loop holds (none was ever attached, or
    /// its teardown completed) is not refused for a missing handoff: nothing
    /// retains its mutation fence, and the discard takes it.
    Unchanged,
    /// The discard replaced the degraded process shell with `successor`, the
    /// exact cold registration it published, whose use starts at
    /// `successor_use`. The successor's exact unregister follows.
    Replaced {
        successor: RuntimeSessionRegistrationWitness,
        successor_use: meerkat_runtime::RuntimeSessionRegistrationUse,
    },
    /// The registration was handed to another user after its expected use
    /// was read. Nothing was discarded, and the registration is not the
    /// caller's to unregister.
    HandedOver,
    /// The deadline passed before the discard settled.
    TimedOut,
    /// The discard failed.
    Failed(String),
}

/// Why a durability reload
/// ([`MemberSessionDisposalArc::reload_durability_degraded_registration_until`])
/// did not settle.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug)]
pub(super) enum DurabilityReloadFailure {
    /// The runtime answered the reload with this refusal.
    Refused(meerkat_runtime::RuntimeDriverError),
    /// The reload was not asked, or not answered within the deadline.
    Session(SessionError),
}

#[cfg(feature = "runtime-adapter")]
impl From<SessionError> for DurabilityReloadFailure {
    fn from(error: SessionError) -> Self {
        Self::Session(error)
    }
}

#[cfg(feature = "runtime-adapter")]
impl DurabilityReloadFailure {
    /// The runtime's refusal, when it refused the reload.
    pub(super) fn runtime_refusal(&self) -> Option<&meerkat_runtime::RuntimeDriverError> {
        match self {
            Self::Refused(error) => Some(error),
            Self::Session(_) => None,
        }
    }

    /// The session error a retirement reports for this failure of
    /// `session_id`'s reload.
    pub(super) fn into_session_error(self, session_id: &SessionId) -> SessionError {
        match self {
            Self::Refused(error) => MemberSessionDisposalArc::runtime_archive_error(format!(
                "durability-reload disposal failed for {session_id}: {error}"
            )),
            Self::Session(error) => error,
        }
    }

    /// The session error a retirement stage reports for this failure of
    /// `session_id`'s reload: a repair-blocked refusal carries
    /// [`MobError::MemberReloadRepairBlocked`]'s data, which
    /// [`MemberSessionDisposalArc::map_runtime_retirement_error`] maps back to
    /// that variant; any other failure is [`Self::into_session_error`].
    pub(super) fn into_retire_error(self, session_id: &SessionId) -> SessionError {
        let refusal = self
            .runtime_refusal()
            .and_then(super::handle::MemberReloadRefusal::from_runtime_refusal);
        match (self, refusal) {
            (
                Self::Refused(error),
                Some(super::handle::MemberReloadRefusal::RepairBlocked {
                    reason,
                    evidence_digest,
                }),
            ) => SessionError::FailedWithData {
                message: format!("durability-reload disposal failed for {session_id}: {error}"),
                data: MobError::member_reload_repair_blocked_data(
                    session_id,
                    &reason,
                    evidence_digest.as_deref(),
                ),
            },
            (failure, _) => failure.into_session_error(session_id),
        }
    }
}

#[cfg(feature = "runtime-adapter")]
struct PendingTurnFinalizationBoundary {
    completed: Arc<tokio::sync::Notify>,
    followers: std::sync::atomic::AtomicU64,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Clone, PartialEq, Eq, Hash)]
struct PendingTurnFinalizationBoundaryKey {
    session_service_identity: usize,
    session_id: SessionId,
}

#[cfg(feature = "runtime-adapter")]
/// Process-wide coordination only, never lifecycle authority. Keying by the
/// exact service allocation plus session lets a replacement Mob actor or
/// provisioner join a predecessor's still-running cleanup task without
/// queueing another custom B acquisition. Cold restart needs no persisted
/// slot because the process-owned task cannot survive the process.
fn pending_turn_finalization_boundaries()
-> &'static Mutex<HashMap<PendingTurnFinalizationBoundaryKey, Arc<PendingTurnFinalizationBoundary>>>
{
    static PENDING: std::sync::OnceLock<
        Mutex<HashMap<PendingTurnFinalizationBoundaryKey, Arc<PendingTurnFinalizationBoundary>>>,
    > = std::sync::OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(feature = "runtime-adapter")]
#[derive(Clone)]
enum RuntimeSessionDisposalTarget {
    Absent,
    ExactAttachment {
        witness: RuntimeExecutorAttachmentWitness,
        registration: RuntimeSessionRegistrationWitness,
        sidecar: Option<Arc<RuntimeSessionState>>,
    },
    ExactRegistration(RuntimeSessionRegistrationWitness),
}

#[cfg(feature = "runtime-adapter")]
impl MemberSessionDisposalArc {
    #[cfg(test)]
    fn arm_recovered_ops_after_hook_test_gate(
        &self,
        session_id: SessionId,
    ) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let replaced = recovered_ops_after_hook_test_gates()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id, (entered_tx, release_rx));
        assert!(
            replaced.is_none(),
            "recovered-ops hook test gate already armed"
        );
        (entered_rx, release_tx)
    }

    #[cfg(test)]
    async fn run_recovered_ops_after_hook_test_gate(&self, session_id: &SessionId) {
        let gate = recovered_ops_after_hook_test_gates()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(session_id);
        if let Some((entered_tx, release_rx)) = gate {
            let _ = entered_tx.send(());
            let _ = release_rx.await;
        }
    }

    pub fn new(
        session_service: Arc<dyn MobSessionService>,
        runtime_adapter: Option<Arc<MeerkatMachine>>,
    ) -> Self {
        Self {
            session_service,
            runtime_adapter,
            ops_adapter: None,
            runtime_sessions: Arc::new(RwLock::new(HashMap::new())),
            work_guards: super::work_guard::WorkGuardCounter::new(),
        }
    }

    /// Count this arc's detached owners into `work_guards`.
    fn with_work_guards(mut self, work_guards: super::work_guard::WorkGuardCounter) -> Self {
        self.work_guards = work_guards;
        self
    }

    pub(super) fn with_runtime_sessions(
        session_service: Arc<dyn MobSessionService>,
        runtime_adapter: Option<Arc<MeerkatMachine>>,
        runtime_sessions: Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
    ) -> Self {
        Self {
            session_service,
            runtime_adapter,
            ops_adapter: None,
            runtime_sessions,
            work_guards: super::work_guard::WorkGuardCounter::new(),
        }
    }

    fn with_runtime_sessions_and_ops_adapter(
        session_service: Arc<dyn MobSessionService>,
        runtime_adapter: Option<Arc<MeerkatMachine>>,
        runtime_sessions: Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
        ops_adapter: Arc<super::ops_adapter::MobOpsAdapter>,
    ) -> Self {
        Self {
            session_service,
            runtime_adapter,
            ops_adapter: Some(ops_adapter),
            runtime_sessions,
            work_guards: super::work_guard::WorkGuardCounter::new(),
        }
    }

    /// Full member-session disposal with the typed first-serve verdict
    /// (DEC-P3H-6): an archive-authority-owned
    /// `SessionError::NotFound` out of the archive walk means the durable
    /// terminal already holds and no live runtime remained — idempotent
    /// `AlreadyArchived`, never an error. Host-owned absence stays the typed
    /// `RuntimeReleasedOnlyHostOwned` verdict across every retry.
    pub async fn dispose(
        &self,
        session_id: &SessionId,
    ) -> Result<MemberSessionDisposalVerdict, SessionError> {
        self.dispose_until(session_id, Instant::now() + MEMBER_RETIRE_TOTAL_TIMEOUT)
            .await
    }

    pub async fn dispose_until(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<MemberSessionDisposalVerdict, SessionError> {
        // The member's comms runtime can outlive its archived session: any
        // task still holding it keeps its inproc participant route published
        // until that task drops it. A successor for the same identity (respawn,
        // or retire then spawn) registers under the same participant name, and
        // registration never displaces a live route. Capture the exact
        // generation now and release it explicitly once the archive verdict is
        // in, so disposal completes only after the retired generation gave up
        // its name. Release is generation-exact and idempotent with `Drop`.
        let retiring_comms = self.session_service.comms_runtime(session_id).await;
        let verdict = self.dispose_until_inner(session_id, deadline).await?;
        if matches!(
            verdict,
            MemberSessionDisposalVerdict::Archived
                | MemberSessionDisposalVerdict::ArchivedWithRecoveredOpsRetired
                | MemberSessionDisposalVerdict::AlreadyArchived
        ) && let Some(comms) = retiring_comms
            && comms.retire_inproc_route()
        {
            tracing::debug!(
                %session_id,
                "released the archived member session's inproc participant route"
            );
        }
        // A host-owned session stays live in its host's service, so its
        // runtime and route are the host's to keep.
        Ok(verdict)
    }

    async fn dispose_until_inner(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<MemberSessionDisposalVerdict, SessionError> {
        match self
            .archive_with_authority_then_unregister_until(session_id, deadline)
            .await
        {
            Ok(ArchiveDisposalOutcome {
                disposal: crate::machines::mob_machine::MemberSessionDisposal::Archived,
                recovered_ops_retired,
            }) => {
                Ok(if recovered_ops_retired {
                    MemberSessionDisposalVerdict::ArchivedWithRecoveredOpsRetired
                } else {
                    MemberSessionDisposalVerdict::Archived
                })
            }
            Ok(ArchiveDisposalOutcome {
                disposal: crate::machines::mob_machine::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned,
                ..
            }) => Ok(MemberSessionDisposalVerdict::RuntimeReleasedOnlyHostOwned),
            // The archive walk never reports the non-persistent-backend
            // disposal (that is `release_runtime_only`'s arm) nor a
            // same-session rotation's kept session (that is
            // `retirement_release_kept_session`'s); reaching either here is
            // an invariant fault, surfaced typed with the reported disposal.
            Ok(ArchiveDisposalOutcome {
                disposal:
                    disposal @ (crate::machines::mob_machine::MemberSessionDisposal::RuntimeReleasedOnlyNoDurableSessions
                    | crate::machines::mob_machine::MemberSessionDisposal::KeptForSuccessor),
                ..
            }) => Err(Self::runtime_archive_error(format!(
                "member session disposal for {session_id} reported {disposal:?} \
                 from the durable archive walk"
            ))),
            Err(SessionError::NotFound { .. }) => Ok(MemberSessionDisposalVerdict::AlreadyArchived),
            Err(error) => Err(error),
        }
    }

    /// Runtime-retire-only disposal (DEC-P3H-6 non-persistent backend arm):
    /// outer quiesce, durable runtime retire, binding release. No durable
    /// archive exists to write.
    pub async fn release_runtime_only(&self, session_id: &SessionId) -> Result<(), SessionError> {
        self.release_runtime_only_until(session_id, Instant::now() + MEMBER_RETIRE_TOTAL_TIMEOUT)
            .await
    }

    pub async fn release_runtime_only_until(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<(), SessionError> {
        // As in `dispose_until`: the member's comms runtime can outlive the
        // released runtime in any task still holding it, so the exact
        // generation's inproc route is released once the release succeeded,
        // before a successor claims the participant name.
        let retiring_comms = self.session_service.comms_runtime(session_id).await;
        self.release_runtime_only_until_inner(session_id, deadline)
            .await?;
        if let Some(comms) = retiring_comms
            && comms.retire_inproc_route()
        {
            tracing::debug!(
                %session_id,
                "released the released member runtime's inproc participant route"
            );
        }
        Ok(())
    }

    async fn release_runtime_only_until_inner(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<(), SessionError> {
        // Fence admission before the boundary, as member retire's saga does
        // through the member bridge. This path otherwise reaches the
        // turn-finalization boundary with a live runtime, so an input
        // admitted after the pre-boundary step could open a run whose turn
        // holds the boundary until the release deadline. Resolve what is
        // already admitted first (a retire drains queued inputs as runs),
        // then retire: once Retired, every generated admission transition
        // refuses. The quiescent acquisition below repeats the pre-boundary
        // step for anything that slipped in between, then takes the boundary.
        self.cancel_active_runtime_turn_before_retire_until(session_id, deadline)
            .await?;
        self.fence_live_runtime_admission_before_boundary(session_id, deadline)
            .await?;
        let quiescent = self
            .acquire_quiescent_runtime_turn_finalization_boundary(session_id, deadline)
            .await?;
        if quiescent.recovered_ops_rebind.is_some() {
            return Err(Self::runtime_archive_error(format!(
                "runtime-only release for {session_id} cannot consume a durable reload-recovery operation handoff"
            )));
        }
        let boundary = quiescent.boundary;
        let remaining =
            Self::retirement_remaining(session_id, deadline, "runtime_binding_unregister")?;
        let cleanup_spawner = meerkat_runtime::RuntimeCleanupTaskSpawner::acquire()
            .map_err(|error| Self::runtime_archive_error(error.to_string()))?;
        let task_owner = self.clone();
        let task_session_id = session_id.clone();
        let (result_tx, result_rx) = oneshot::channel();
        cleanup_spawner.spawn_detached(async move {
            let result = std::panic::AssertUnwindSafe(async {
                let expected_state = task_owner
                    .capture_exact_runtime_state_for_disposal(&task_session_id)
                    .await?;
                let boundary = task_owner
                    .retire_runtime_after_turn_boundary(&task_session_id, boundary, deadline)
                    .await?;
                task_owner
                    .unregister_runtime_session_binding(&task_session_id, &expected_state, boundary)
                    .await
            })
            .catch_unwind()
            .await
            .unwrap_or_else(|_| {
                Err(Self::runtime_archive_error(format!(
                    "process-owned runtime-only disposal panicked for session {task_session_id}"
                )))
            });
            let _ = result_tx.send(result);
        });
        tokio::time::timeout(remaining, result_rx)
            .await
            .map_err(|_| {
                Self::runtime_retirement_in_progress(session_id, "runtime_binding_unregister")
            })?
            .map_err(|error| {
                Self::runtime_archive_error(format!(
                    "process-owned runtime-only disposal ended without a result for {session_id}: {error}"
                ))
            })?
    }

    async fn remove_runtime_session_state(
        &self,
        session_id: &SessionId,
        expected: Option<&Arc<RuntimeSessionState>>,
    ) {
        let removed = if let Some(expected) = expected {
            let mut runtime_sessions = self.runtime_sessions.write().await;
            let still_exact = runtime_sessions
                .get(session_id)
                .is_some_and(|current| same_runtime_attachment(current, expected));
            still_exact
                .then(|| runtime_sessions.remove(session_id))
                .flatten()
        } else {
            None
        };
        if let Some(state) = removed {
            state.clear_queued_turns().await;
        }
    }

    async fn capture_exact_runtime_state_for_disposal(
        &self,
        session_id: &SessionId,
    ) -> Result<RuntimeSessionDisposalTarget, SessionError> {
        let Some(adapter) = &self.runtime_adapter else {
            return Ok(RuntimeSessionDisposalTarget::Absent);
        };
        Self::capture_exact_runtime_state_for_disposal_with_adapter(
            adapter,
            &self.runtime_sessions,
            session_id,
        )
        .await
    }

    async fn capture_exact_runtime_state_for_disposal_with_adapter(
        adapter: &Arc<MeerkatMachine>,
        runtime_sessions: &Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
        session_id: &SessionId,
    ) -> Result<RuntimeSessionDisposalTarget, SessionError> {
        let registration_before = adapter
            .current_session_registration_witness(session_id)
            .await;
        let current = adapter
            .current_executor_attachment_witness(session_id)
            .await;
        let state = runtime_sessions.read().await.get(session_id).cloned();
        let registration = adapter
            .current_session_registration_witness(session_id)
            .await;
        if registration_before != registration {
            return Err(Self::runtime_archive_error(format!(
                "runtime disposal for {session_id} observed a registration replacement while capturing exact attachment state"
            )));
        }
        let retained_cleanup_is_exact = match (&current, &state, &registration) {
            (None, Some(state), Some(registration)) => {
                adapter
                    .executor_attachment_cleanup_is_current_for_registration(
                        state.witness(),
                        registration,
                    )
                    .await
            }
            _ => false,
        };
        match (current, state, registration, retained_cleanup_is_exact) {
            (Some(witness), Some(state), Some(registration), _) if state.witness() == &witness => {
                Ok(RuntimeSessionDisposalTarget::ExactAttachment {
                    witness,
                    registration,
                    sidecar: Some(state),
                })
            }
            // The machine attachment is lifecycle authority. A reconstructed
            // surface can legitimately have no entry in its mechanical
            // sidecar index (for example after a cold backend rebuild or when
            // the attachment was created through another shared surface).
            // Preserve the exact machine witness and retire by compare-and-
            // remove; never require the optional index to manufacture proof.
            (Some(witness), None, Some(registration), _) => {
                Ok(RuntimeSessionDisposalTarget::ExactAttachment {
                    witness,
                    registration,
                    sidecar: None,
                })
            }
            // Canonical unregister hides the serving projection as soon as it
            // enters Draining.  If post-stop cleanup then fails transiently,
            // the exact sidecar remains the retry anchor.  Re-admit it only
            // after the machine proves that both opaque witnesses still name
            // the same registration and retained cleanup attachment.
            (None, Some(state), Some(registration), true) => {
                Ok(RuntimeSessionDisposalTarget::ExactAttachment {
                    witness: state.witness().clone(),
                    registration,
                    sidecar: Some(state),
                })
            }
            (None, None, Some(registration), _) => Ok(
                RuntimeSessionDisposalTarget::ExactRegistration(registration),
            ),
            (None, None, None, _) => Ok(RuntimeSessionDisposalTarget::Absent),
            (current, state, registration, _) => Err(Self::runtime_archive_error(format!(
                "runtime disposal for {session_id} cannot capture an exact machine/sidecar pair: attachment={current:?}, registration={registration:?}, sidecar={:?}",
                state.as_ref().map(|state| state.witness()),
            ))),
        }
    }

    async fn unregister_runtime_session_binding(
        &self,
        session_id: &SessionId,
        target: &RuntimeSessionDisposalTarget,
        boundary: RuntimeTurnFinalizationBoundaryLease,
    ) -> Result<(), SessionError> {
        boundary
            .require_session(session_id)
            .map_err(|error| Self::runtime_archive_error(error.to_string()))?;
        if let Some(adapter) = &self.runtime_adapter {
            match target {
                RuntimeSessionDisposalTarget::Absent => {
                    if adapter.contains_session(session_id).await {
                        return Err(Self::runtime_archive_error(format!(
                            "runtime session {session_id} appeared after its exact absence capture"
                        )));
                    }
                    return Ok(());
                }
                RuntimeSessionDisposalTarget::ExactRegistration(registration) => {
                    let sidecar_present =
                        self.runtime_sessions.read().await.contains_key(session_id);
                    if sidecar_present
                        || adapter
                            .current_executor_attachment_witness(session_id)
                            .await
                            .is_some()
                    {
                        return Err(Self::runtime_archive_error(format!(
                            "runtime session {session_id} acquired attachment-local state before exact registration disposal"
                        )));
                    }
                    // Canonical unregister may enter the service cleanup path.
                    // Release the service boundary before the machine-owned
                    // coordinator acquires its exact registration transaction
                    // and mutation gates.
                    drop(boundary);
                    // Retirement is a lifecycle owner: it must observe the
                    // exact registration's terminal teardown, not the 2 s
                    // caller grace that surfaces `UnregisterInProgress` while
                    // the coordinator-owned saga is still completing (#1104).
                    let removed = adapter
                        .unregister_terminal_session_registration_until_terminal_if_current(
                            registration,
                        )
                        .await
                        .map_err(|error| {
                            Self::runtime_archive_error(format!(
                                "failed exact terminal registration disposal for {session_id}: {error}"
                            ))
                        })?;
                    if !removed {
                        return Err(Self::runtime_archive_error(format!(
                            "terminal runtime registration for {session_id} changed before exact disposal"
                        )));
                    }
                    return Ok(());
                }
                RuntimeSessionDisposalTarget::ExactAttachment {
                    witness,
                    registration,
                    sidecar,
                } => {
                    let retirement = adapter
                        .prepare_executor_attachment_retirement_under_runtime_turn_boundary(witness)
                        .await
                        .map_err(|error| {
                            Self::runtime_archive_error(format!(
                                "failed to prepare exact runtime disposal for {session_id}: {error}"
                            ))
                        })?;
                    if let Some(retirement) = retirement {
                        if let Some(expected_state) = sidecar {
                            let exact_sidecar = self
                                .runtime_sessions
                                .read()
                                .await
                                .get(session_id)
                                .is_some_and(|current| {
                                    same_runtime_attachment(current, expected_state)
                                });
                            if !exact_sidecar {
                                return Err(Self::runtime_archive_error(format!(
                                    "runtime sidecar for {session_id} changed before exact disposal"
                                )));
                            }
                            let operation_guard = expected_state.operation_guard().await;
                            expected_state.mark_cleanup_scheduled();
                            expected_state.clear_queued_turns().await;
                            drop(operation_guard);
                        } else if self.runtime_sessions.read().await.contains_key(session_id) {
                            return Err(Self::runtime_archive_error(format!(
                                "runtime sidecar for {session_id} appeared after exact sidecar absence capture"
                            )));
                        }

                        drop(boundary);
                        let removed = retirement
                            .commit()
                            .map_err(|error| {
                                Self::runtime_archive_error(format!(
                                    "failed to start exact runtime disposal for {session_id}: {error}"
                                ))
                            })?
                            .wait()
                            .await
                            .map_err(|error| {
                                Self::runtime_archive_error(format!(
                                    "failed to complete exact runtime disposal for {session_id}: {error}"
                                ))
                            })?;
                        if !removed {
                            return Err(Self::runtime_archive_error(format!(
                                "exact runtime disposal for {session_id} lost its attachment incarnation"
                            )));
                        }
                    } else {
                        // `current_executor_attachment_witness` deliberately
                        // hides an attachment after it enters Draining. Join
                        // the same machine-owned teardown by exact witness
                        // instead of misclassifying that state as replacement.
                        drop(boundary);
                        let removed = adapter
                            .unregister_executor_attachment_if_current(witness)
                            .await
                            .map_err(|error| {
                                Self::runtime_archive_error(format!(
                                    "failed to join exact runtime disposal for {session_id}: {error}"
                                ))
                            })?;
                        if !removed {
                            match adapter
                                .current_session_registration_witness(session_id)
                                .await
                            {
                                None => {}
                                Some(current) if &current == registration => {
                                    let removed = adapter
                                        .unregister_terminal_session_registration_until_terminal_if_current(
                                            registration,
                                        )
                                        .await
                                        .map_err(|error| {
                                            Self::runtime_archive_error(format!(
                                                "failed exact terminal registration disposal for {session_id}: {error}"
                                            ))
                                        })?;
                                    if !removed {
                                        match adapter
                                            .current_session_registration_witness(session_id)
                                            .await
                                        {
                                            None => {}
                                            Some(current) if &current != registration => {
                                                return Err(Self::runtime_archive_error(format!(
                                                    "runtime registration for {session_id} changed before exact disposal"
                                                )));
                                            }
                                            Some(_) => {
                                                return Err(Self::runtime_archive_error(format!(
                                                    "exact terminal runtime registration for {session_id} could not be disposed"
                                                )));
                                            }
                                        }
                                    }
                                }
                                Some(_) => {
                                    return Err(Self::runtime_archive_error(format!(
                                        "runtime registration for {session_id} changed before exact disposal"
                                    )));
                                }
                            }
                        }
                    }
                    if let Some(expected_state) = sidecar {
                        self.remove_runtime_session_state(session_id, Some(expected_state))
                            .await;
                    }
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    fn runtime_archive_error(message: impl Into<String>) -> SessionError {
        SessionError::Agent(meerkat_core::error::AgentError::InternalError(
            message.into(),
        ))
    }

    fn runtime_retirement_in_progress(session_id: &SessionId, stage: &'static str) -> SessionError {
        SessionError::FailedWithData {
            message: format!(
                "runtime retirement for session '{session_id}' remains in progress at {stage}; exact teardown authority is retained for retry"
            ),
            data: serde_json::json!({
                "kind": MEMBER_RETIRE_IN_PROGRESS_KIND,
                "session_id": session_id.to_string(),
                "stage": stage,
                "deadline_reached": true,
                "retryable": true,
                "authority_retained": true,
            }),
        }
    }

    pub(super) fn map_runtime_retirement_error(
        session_id: &SessionId,
        error: SessionError,
    ) -> MobError {
        if let Some(stage) = Self::runtime_retirement_progress_stage(&error) {
            MobError::RetirementInProgress {
                session_id: session_id.clone(),
                stage,
            }
        } else if let Some(refused) = Self::runtime_member_reload_repair_blocked(session_id, &error)
        {
            refused
        } else {
            MobError::from(error)
        }
    }

    /// Read back the repair-blocked reload refusal
    /// [`DurabilityReloadFailure::into_retire_error`] carries for
    /// `session_id`, from its stable data fields.
    fn runtime_member_reload_repair_blocked(
        session_id: &SessionId,
        error: &SessionError,
    ) -> Option<MobError> {
        let SessionError::FailedWithData { data, .. } = error else {
            return None;
        };
        if data.get("kind").and_then(serde_json::Value::as_str)
            != Some(MobError::MEMBER_RELOAD_REPAIR_BLOCKED_KIND)
            || data.get("session_id").and_then(serde_json::Value::as_str)
                != Some(session_id.to_string().as_str())
        {
            return None;
        }
        let reason = data.get("reason")?.as_str()?.to_string();
        let evidence_digest = match data.get("evidence_digest") {
            Some(digest) => Some(digest.as_str()?.to_string()),
            None => None,
        };
        Some(MobError::MemberReloadRepairBlocked {
            session_id: session_id.clone(),
            reason,
            evidence_digest,
        })
    }

    /// Classify the session owner's structured retained-retirement outcome.
    /// Consumers must branch on these stable data fields, never Display text.
    pub(super) fn runtime_retirement_progress_stage(error: &SessionError) -> Option<String> {
        let SessionError::FailedWithData { data, .. } = error else {
            return None;
        };
        let kind = data.get("kind").and_then(serde_json::Value::as_str)?;
        if kind != MEMBER_RETIRE_IN_PROGRESS_KIND && kind != "runtime_retirement_in_progress" {
            return None;
        }
        if data.get("retryable").and_then(serde_json::Value::as_bool) != Some(true)
            || data
                .get("authority_retained")
                .and_then(serde_json::Value::as_bool)
                != Some(true)
        {
            return None;
        }
        Some(
            data.get("stage")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("runtime_teardown")
                .to_string(),
        )
    }

    fn retirement_remaining(
        session_id: &SessionId,
        deadline: Instant,
        stage: &'static str,
    ) -> Result<Duration, SessionError> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            Err(Self::runtime_retirement_in_progress(session_id, stage))
        } else {
            Ok(remaining)
        }
    }

    /// Retire a live runtime through the control plane ahead of the
    /// turn-finalization boundary so generated admission refuses every later
    /// input. A runtime that is absent, already terminal, or not owned by a
    /// live attachment (a cold or reload-required registration) is left to
    /// the existing under-boundary retire, which owns those cases.
    async fn fence_live_runtime_admission_before_boundary(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<(), SessionError> {
        let Some(adapter) = &self.runtime_adapter else {
            return Ok(());
        };
        let Some(registration) = adapter
            .current_session_registration_witness(session_id)
            .await
        else {
            return Ok(());
        };
        if adapter
            .registration_is_current_without_runtime_owner(&registration)
            .await
        {
            return Ok(());
        }
        let admitting = adapter
            .meerkat_machine_archive_snapshot(session_id)
            .await
            .is_some_and(|snapshot| {
                matches!(
                    snapshot.control.phase,
                    meerkat_runtime::RuntimeState::Idle
                        | meerkat_runtime::RuntimeState::Attached
                        | meerkat_runtime::RuntimeState::Running
                )
            });
        if !admitting {
            return Ok(());
        }
        let remaining =
            Self::retirement_remaining(session_id, deadline, "runtime_admission_fence")?;
        let cleanup_spawner = meerkat_runtime::RuntimeCleanupTaskSpawner::acquire()
            .map_err(|error| Self::runtime_archive_error(error.to_string()))?;
        let task_adapter = Arc::clone(adapter);
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(session_id);
        let (retire_result_tx, retire_result_rx) = oneshot::channel();
        cleanup_spawner.spawn_detached(async move {
            let result = task_adapter
                .retire_runtime_control_plane_before(&runtime_id, deadline)
                .await;
            let _ = retire_result_tx.send(result);
        });
        let result = tokio::time::timeout(remaining, retire_result_rx)
            .await
            .map_err(|_| Self::runtime_retirement_in_progress(session_id, "runtime_admission_fence"))?
            .map_err(|error| {
                Self::runtime_archive_error(format!(
                    "process-owned runtime admission fence ended without a result for {session_id}: {error}"
                ))
            })?;
        match result {
            Ok(_) | Err(meerkat_runtime::RuntimeControlPlaneError::NotFound(_)) => Ok(()),
            Err(meerkat_runtime::RuntimeControlPlaneError::RetirementInProgress { .. }) => Err(
                Self::runtime_retirement_in_progress(session_id, "runtime_admission_fence"),
            ),
            Err(error) => Err(Self::runtime_archive_error(format!(
                "runtime admission fence before the disposal boundary failed for {session_id}: {error}"
            ))),
        }
    }

    async fn retire_runtime_after_turn_boundary(
        &self,
        session_id: &SessionId,
        boundary: RuntimeTurnFinalizationBoundaryLease,
        deadline: Instant,
    ) -> Result<RuntimeTurnFinalizationBoundaryLease, SessionError> {
        boundary
            .require_session(session_id)
            .map_err(|error| Self::runtime_archive_error(error.to_string()))?;
        let Some(adapter) = &self.runtime_adapter else {
            return Ok(boundary);
        };
        if !adapter.contains_session(session_id).await {
            return Ok(boundary);
        }
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(session_id);
        let already_terminal = match adapter.meerkat_machine_archive_snapshot(session_id).await {
            Some(snapshot) => matches!(
                snapshot.control.phase,
                meerkat_runtime::RuntimeState::Retired | meerkat_runtime::RuntimeState::Stopped
            ),
            None => return Ok(boundary),
        };
        let boundary = if !already_terminal {
            let cleanup_spawner = meerkat_runtime::RuntimeCleanupTaskSpawner::acquire()
                .map_err(|error| Self::runtime_archive_error(error.to_string()))?;
            let remaining =
                Self::retirement_remaining(session_id, deadline, "runtime_control_retire")?;
            let task_adapter = Arc::clone(adapter);
            let (retire_result_tx, retire_result_rx) = oneshot::channel();
            // The owner outlives a caller past its deadline: it holds a work
            // guard from here to its end.
            let work_guard = self.work_guards.take("runtime_control_retire_owner");
            cleanup_spawner.spawn_detached(work_guard.settled_after(async move {
                let result = task_adapter
                    .retire_runtime_control_plane_before(&runtime_id, deadline)
                    .await;
                let _ = retire_result_tx.send((boundary, result));
            }));
            let (boundary, result) = tokio::time::timeout(remaining, retire_result_rx)
                .await
                .map_err(|_| {
                    Self::runtime_retirement_in_progress(session_id, "runtime_control_retire")
                })?
                .map_err(|error| {
                    Self::runtime_archive_error(format!(
                        "process-owned runtime retire ended without a result for {session_id}: {error}"
                    ))
                })?;
            match result {
                Ok(_) => {}
                Err(meerkat_runtime::RuntimeControlPlaneError::NotFound(_)) => {
                    return Ok(boundary);
                }
                Err(meerkat_runtime::RuntimeControlPlaneError::RetirementInProgress { .. }) => {
                    return Err(Self::runtime_retirement_in_progress(
                        session_id,
                        "runtime_control_retire",
                    ));
                }
                Err(error) => {
                    return Err(Self::runtime_archive_error(format!(
                        "runtime retire under exact disposal boundary failed for {session_id}: {error}"
                    )));
                }
            }
            boundary
        } else {
            boundary
        };
        self.wait_for_runtime_retire_drain(session_id, deadline)
            .await?;
        Ok(boundary)
    }

    fn runtime_run_bound(snapshot: &meerkat_runtime::MeerkatArchiveSnapshot) -> bool {
        snapshot.control.current_run_id.is_some()
    }

    fn runtime_turn_cancellable(snapshot: &meerkat_runtime::MeerkatArchiveSnapshot) -> bool {
        // Visible Retired with a bound run is the canonical projection of
        // generated Running + pre_run(Retired) while a retire drain executes.
        // The exact run witness, not the visible lifecycle projection, is the
        // cancellation authority. The generated CancelAfterBoundary input
        // still validates the underlying Running lifecycle and exact run id.
        Self::runtime_run_bound(snapshot)
    }

    async fn acquire_runtime_turn_finalization_boundary_until(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<RuntimeTurnFinalizationBoundaryLease, SessionError> {
        let cleanup_spawner = meerkat_runtime::RuntimeCleanupTaskSpawner::acquire()
            .map_err(|error| Self::runtime_archive_error(error.to_string()))?;
        let pending_key = PendingTurnFinalizationBoundaryKey {
            session_service_identity: Arc::as_ptr(&self.session_service).cast::<()>() as usize,
            session_id: session_id.clone(),
        };
        loop {
            let remaining =
                Self::retirement_remaining(session_id, deadline, "turn_finalization_boundary")?;
            let (pending, leader, follower_completion) = {
                let mut acquisitions = pending_turn_finalization_boundaries().lock().await;
                if let Some(pending) = acquisitions.get(&pending_key) {
                    let pending = Arc::clone(pending);
                    pending
                        .followers
                        .fetch_add(1, std::sync::atomic::Ordering::Release);
                    let completion = Arc::clone(&pending.completed).notified_owned();
                    (pending, None, Some(completion))
                } else {
                    let pending = Arc::new(PendingTurnFinalizationBoundary {
                        completed: Arc::new(tokio::sync::Notify::new()),
                        followers: std::sync::atomic::AtomicU64::new(0),
                    });
                    let (result_tx, result_rx) = oneshot::channel();
                    acquisitions.insert(pending_key.clone(), Arc::clone(&pending));
                    (pending, Some((result_tx, result_rx)), None)
                }
            };

            let Some((result_tx, result_rx)) = leader else {
                let Some(completion) = follower_completion else {
                    return Err(Self::runtime_archive_error(format!(
                        "turn-finalization boundary election for {session_id} produced neither leader nor follower"
                    )));
                };
                tokio::time::timeout(remaining, completion)
                    .await
                    .map_err(|_| {
                        Self::runtime_retirement_in_progress(
                            session_id,
                            "turn_finalization_boundary",
                        )
                    })?;
                continue;
            };

            let task_session_service = Arc::clone(&self.session_service);
            let task_session_id = session_id.clone();
            let task_pending_key = pending_key.clone();
            let task_pending = Arc::clone(&pending);
            // The owner outlives a caller past its deadline, and lives until
            // the boundary it acquired is consumed: it holds a work guard
            // from here to its end.
            let work_guard = self.work_guards.take("turn_finalization_boundary_owner");
            cleanup_spawner.spawn_detached(work_guard.settled_after(async move {
                let result = std::panic::AssertUnwindSafe(
                    RuntimeTurnFinalizationBoundaryLease::acquire(
                        &task_session_service,
                        &task_session_id,
                    ),
                )
                .catch_unwind()
                .await
                .unwrap_or_else(|_| {
                    Err(MobError::Internal(format!(
                        "turn-finalization boundary acquisition panicked for session '{task_session_id}'"
                    )))
                });
                let (consumed_tx, consumed_rx) = oneshot::channel();
                if result_tx.send((result, consumed_tx)).is_ok() {
                    // The exact lease keeps this acknowledgement until its
                    // owner drops B. If the caller disappears, dropping the
                    // channel payload closes the acknowledgement instead.
                    let _ = consumed_rx.await;
                }
                let mut acquisitions = pending_turn_finalization_boundaries().lock().await;
                if acquisitions
                    .get(&task_pending_key)
                    .is_some_and(|current| Arc::ptr_eq(current, &task_pending))
                {
                    acquisitions.remove(&task_pending_key);
                }
                drop(acquisitions);
                task_pending.completed.notify_waiters();
            }));

            let (result, consumed_tx) = tokio::time::timeout(remaining, result_rx)
                .await
                .map_err(|_| {
                    Self::runtime_retirement_in_progress(
                        session_id,
                        "turn_finalization_boundary",
                    )
                })?
                .map_err(|error| {
                    Self::runtime_archive_error(format!(
                        "process-owned turn-finalization boundary acquisition ended without a result for {session_id}: {error}"
                    ))
                })?;
            match result {
                Ok(mut boundary) => {
                    boundary.pending_acquire_completion = Some(consumed_tx);
                    return Ok(boundary);
                }
                Err(error) => {
                    let _ = consumed_tx.send(());
                    return Err(Self::runtime_archive_error(error.to_string()));
                }
            }
        }
    }

    /// Map the typed binding capture to the optional recovery witness that
    /// retirement flows may rebind. Never-bound and operation-free bindings
    /// carry no recovered operation identity, so retirement proceeds through
    /// normal archive disposal. This never masks a dropped recovered
    /// operation: an intentionally retired recovered binding stays observable
    /// as a terminal-operation receipt until its successor registration is
    /// unregistered, so retry always recaptures it as `Witnessed`.
    fn recoverable_ops_binding_witness(
        ops_adapter: Option<&Arc<super::ops_adapter::MobOpsAdapter>>,
        session_id: &SessionId,
    ) -> Result<Option<super::ops_adapter::ReloadRequiredSessionOpsBindingWitness>, SessionError>
    {
        let Some(ops_adapter) = ops_adapter else {
            return Ok(None);
        };
        match ops_adapter
            .capture_reload_required_session_binding_witness(session_id)
            .map_err(|error| Self::runtime_archive_error(error.to_string()))?
        {
            super::ops_adapter::ReloadRequiredSessionBindingCapture::Witnessed(witness) => {
                Ok(Some(witness))
            }
            super::ops_adapter::ReloadRequiredSessionBindingCapture::NeverBound
            | super::ops_adapter::ReloadRequiredSessionBindingCapture::OperationFree => Ok(None),
        }
    }

    async fn acquire_quiescent_runtime_turn_finalization_boundary(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<QuiescentRuntimeTurnFinalizationBoundary, SessionError> {
        loop {
            let mut recovered_cold_successor = None;
            if let Some(adapter) = &self.runtime_adapter
                && let Some(registration) = adapter
                    .current_session_registration_witness(session_id)
                    .await
            {
                if adapter
                    .registration_is_current_without_runtime_owner(&registration)
                    .await
                {
                    let existing_ops_binding = Self::recoverable_ops_binding_witness(
                        self.ops_adapter.as_ref(),
                        session_id,
                    )?;
                    recovered_cold_successor = Some((registration, existing_ops_binding));
                } else {
                    #[cfg(test)]
                    if disposal_reload_test_hooks::take_boundary_reload_refusal(session_id) {
                        return Err(DurabilityReloadFailure::Refused(
                            meerkat_runtime::RuntimeDriverError::RecoveryRepairBlocked {
                                evidence_digest: None,
                                reason: disposal_reload_test_hooks::INJECTED_REFUSAL.to_string(),
                            },
                        )
                        .into_retire_error(session_id));
                    }
                    let prior_ops_binding = Self::recoverable_ops_binding_witness(
                        self.ops_adapter.as_ref(),
                        session_id,
                    )?;
                    let remaining = Self::retirement_remaining(
                        session_id,
                        deadline,
                        "durability_reload_discard",
                    )?;
                    let disposition = tokio::time::timeout(
                        remaining,
                        adapter.recover_or_discard_reload_required_registration_with_operation_if_current(
                            &registration,
                            prior_ops_binding
                                .as_ref()
                                .map(|witness| witness.retention_request()),
                        ),
                    )
                    .await
                    .map_err(|_| {
                        Self::runtime_retirement_in_progress(
                            session_id,
                            "durability_reload_discard",
                        )
                    })?
                    .map_err(|error| {
                        DurabilityReloadFailure::Refused(error).into_retire_error(session_id)
                    })?;
                    if matches!(
                        disposition,
                        meerkat_runtime::ReloadRequiredRegistrationDisposition::Discarded
                    ) {
                        recovered_cold_successor = Some((
                            adapter
                                .current_session_registration_witness(session_id)
                                .await
                                .ok_or_else(|| {
                                    Self::runtime_archive_error(format!(
                                        "durability-reload cold successor registration for {session_id} published no exact registration witness"
                                    ))
                                })?,
                            prior_ops_binding,
                        ));
                    }
                }
            }
            if recovered_cold_successor.is_none() {
                self.cancel_active_runtime_turn_before_retire_until(session_id, deadline)
                    .await?;
            }
            #[cfg(test)]
            run_pre_boundary_step_test_gate(session_id).await;
            let boundary = self
                .acquire_runtime_turn_finalization_boundary_until(session_id, deadline)
                .await?;
            let Some(adapter) = &self.runtime_adapter else {
                return Ok(QuiescentRuntimeTurnFinalizationBoundary {
                    boundary,
                    recovered_ops_rebind: None,
                });
            };
            if let Some((expected_successor, prior_ops_binding)) = recovered_cold_successor.as_ref()
            {
                if let Some(prior_ops_binding) = prior_ops_binding {
                    let successor_registry = adapter
                        .ops_lifecycle_registry_if_current_registration(expected_successor)
                        .await
                        .ok_or_else(|| {
                            Self::runtime_archive_error(format!(
                                "durability-reload cold successor registration for {session_id} changed before its operation registry could be rebound"
                            ))
                        })?;
                    let successor_registry_dyn: Arc<dyn OpsLifecycleRegistry> =
                        successor_registry.clone();
                    let prepared_ops_rebind = self
                        .ops_adapter
                        .as_ref()
                        .ok_or_else(|| {
                            Self::runtime_archive_error(format!(
                                "durability-reload runtime for {session_id} lost its MobOps binding owner"
                            ))
                        })?
                        .prepare_session_registry_rebind_after_reload_discard(
                            session_id,
                            prior_ops_binding,
                            successor_registry_dyn,
                        )
                        .map_err(|error| Self::runtime_archive_error(error.to_string()))?;
                    if adapter
                        .current_session_registration_witness(session_id)
                        .await
                        .as_ref()
                        != Some(expected_successor)
                    {
                        return Err(Self::runtime_archive_error(format!(
                            "durability-reload cold successor registration for {session_id} changed during operation-registry rebinding"
                        )));
                    }
                    prepared_ops_rebind.commit();
                    let exact_successor_has_no_runtime_owner = adapter
                        .registration_is_current_without_runtime_owner(expected_successor)
                        .await;
                    if exact_successor_has_no_runtime_owner {
                        return Ok(QuiescentRuntimeTurnFinalizationBoundary {
                            boundary,
                            recovered_ops_rebind: Some(Arc::new(RecoveredSessionOpsRebind {
                                session_id: session_id.clone(),
                                machine: Arc::clone(adapter),
                                ops_adapter: Arc::clone(self.ops_adapter.as_ref().ok_or_else(|| {
                                    Self::runtime_archive_error(format!(
                                        "durability-reload runtime for {session_id} lost its MobOps owner"
                                    ))
                                })?),
                                successor: expected_successor.clone(),
                                binding: prior_ops_binding.clone(),
                                registry: successor_registry,
                                retired: std::sync::atomic::AtomicBool::new(false),
                            })),
                        });
                    }
                    drop(boundary);
                    continue;
                }
                let exact_successor_has_no_runtime_owner = adapter
                    .registration_is_current_without_runtime_owner(expected_successor)
                    .await;
                if exact_successor_has_no_runtime_owner {
                    // The exact degraded actor, loop, and sidecar were already
                    // disposed before this cold registration. Its recovered run
                    // binding is durable diagnostic authority, not a live owner
                    // that can acknowledge cancel. B now fences session-service
                    // replacement, so normal retirement may publish Retired and
                    // archive without routing through an impossible attachment
                    // callback.
                    return Ok(QuiescentRuntimeTurnFinalizationBoundary {
                        boundary,
                        recovered_ops_rebind: None,
                    });
                }

                // A replacement registration or attachment raced the cold
                // successor before B was acquired. Do not transfer the
                // no-owner exemption to that incarnation. Release B and retry
                // through the ordinary active-run cancellation path.
                drop(boundary);
                continue;
            }
            let active_run = adapter
                .meerkat_machine_archive_snapshot(session_id)
                .await
                .is_some_and(|snapshot| Self::runtime_run_bound(&snapshot));
            if !active_run {
                return Ok(QuiescentRuntimeTurnFinalizationBoundary {
                    boundary,
                    recovered_ops_rebind: None,
                });
            }

            // A queued retire-drain run may bind after the pre-boundary
            // cancellation observation but before B is acquired. Drop B so
            // that exact run can reach a generated cancellation terminal,
            // then repeat. MobMachine's durable Retiring state has already
            // fenced new member admission, so this loop drains a finite set
            // of already-admitted runs rather than racing an open producer.
            drop(boundary);
            tracing::debug!(
                session_id = %session_id,
                "runtime run bound while acquiring mob retire boundary; cancelling exact run before retry"
            );
        }
    }

    async fn cancel_active_runtime_turn_before_retire(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.cancel_active_runtime_turn_before_retire_until(
            session_id,
            Instant::now() + MEMBER_RETIRE_TOTAL_TIMEOUT,
        )
        .await
    }

    async fn cancel_active_runtime_turn_before_retire_until(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<(), SessionError> {
        Self::cancel_active_runtime_turn_before_retire_with_adapter_until(
            self.runtime_adapter.as_ref(),
            self.ops_adapter.as_ref(),
            &self.work_guards,
            session_id,
            deadline,
        )
        .await
    }

    pub(super) async fn cancel_active_runtime_turn_before_retire_with_adapter(
        runtime_adapter: Option<&Arc<MeerkatMachine>>,
        ops_adapter: Option<&Arc<super::ops_adapter::MobOpsAdapter>>,
        work_guards: &super::work_guard::WorkGuardCounter,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        Self::cancel_active_runtime_turn_before_retire_with_adapter_until(
            runtime_adapter,
            ops_adapter,
            work_guards,
            session_id,
            Instant::now() + MEMBER_RETIRE_TOTAL_TIMEOUT,
        )
        .await
    }

    /// Reload `registration`, `session_id`'s current registration, from
    /// durable authority when its persistent shell is durability-degraded,
    /// bounded by `deadline`.
    ///
    /// The reload-required discard replaces the degraded process shell, and
    /// the mutation fence its exited runtime loop retained, with a cold
    /// successor recovered from the durable store. Input that a failed
    /// boundary commit consumed only in memory is pending there again, so the
    /// retirement that follows records its fate instead of losing it with
    /// the in-memory run. A registration that is not degraded, or no longer
    /// current, is left untouched (`NotDegraded`, `NotCurrent`). A refusal
    /// from the runtime stays typed ([`DurabilityReloadFailure::Refused`]).
    pub(super) async fn reload_durability_degraded_registration_until(
        adapter: &Arc<MeerkatMachine>,
        ops_adapter: Option<&Arc<super::ops_adapter::MobOpsAdapter>>,
        registration: &RuntimeSessionRegistrationWitness,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<meerkat_runtime::ReloadRequiredRegistrationDisposition, DurabilityReloadFailure>
    {
        Self::reload_durability_degraded_registration_settlement_until(
            adapter,
            ops_adapter,
            registration,
            session_id,
            deadline,
        )
        .await
        .map(|settlement| settlement.disposition())
    }

    /// [`Self::reload_durability_degraded_registration_until`], answering
    /// with the reload's settlement: `Discarded` carries the exact successor
    /// the reload published. A caller that acts on the successor follows
    /// that witness, never the session's registration read after the reload
    /// returned, which can already be a later owner's.
    pub(super) async fn reload_durability_degraded_registration_settlement_until(
        adapter: &Arc<MeerkatMachine>,
        ops_adapter: Option<&Arc<super::ops_adapter::MobOpsAdapter>>,
        registration: &RuntimeSessionRegistrationWitness,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<meerkat_runtime::ReloadRequiredRegistrationSettlement, DurabilityReloadFailure>
    {
        use meerkat_runtime::{
            ReloadRequiredRegistrationSettlement as Settlement,
            ReloadRequiredRegistrationUseSettlement as UseSettlement,
        };
        // A reload-required discard atomically replaces the registration
        // with a cold successor. The exact bound operation identity must
        // ride that replacement as a durable retention request so the
        // later finalization-boundary rebind finds it in the successor
        // registry instead of failing closed on a stripped operation.
        let prior_ops_binding = Self::recoverable_ops_binding_witness(ops_adapter, session_id)?;
        let remaining =
            Self::retirement_remaining(session_id, deadline, "durability_reload_discard")?;
        let settlement = tokio::time::timeout(
            remaining,
            adapter.reload_required_registration_settlement_if_current(
                registration,
                None,
                prior_ops_binding
                    .as_ref()
                    .map(|witness| witness.retention_request()),
            ),
        )
        .await
        .map_err(|_| Self::runtime_retirement_in_progress(session_id, "durability_reload_discard"))?
        .map_err(DurabilityReloadFailure::Refused)?;
        match settlement {
            UseSettlement::NotCurrent => Ok(Settlement::NotCurrent),
            UseSettlement::NotDegraded => Ok(Settlement::NotDegraded),
            UseSettlement::Discarded { successor, .. } => Ok(Settlement::Discarded { successor }),
            // A reload asked without an expected use is never `Changed`.
            other => Err(DurabilityReloadFailure::Session(
                Self::runtime_archive_error(format!(
                    "durability reload of {session_id}, asked without an expected use, answered {other:?}"
                )),
            )),
        }
    }

    /// Before an exact unregister: discard `registration` first when its
    /// session is durability-degraded, bounded by `deadline`.
    ///
    /// A failed boundary commit leaves the session `ReloadRequired`, and its
    /// exited runtime loop can keep the session's mutation fence in its
    /// published handoff. Only the reload-required discard releases that
    /// fence; an exact unregister admitted first waits on it for good. The
    /// discard replaces the degraded process shell with a cold successor
    /// recovered from durable authority, retaining the member's bound
    /// operation as retire's discard does, and the caller unregisters that
    /// successor: the exact registration the discard returns as published,
    /// never the session's registration read after the discard returned,
    /// which can already be a later owner's.
    ///
    /// With `expected_use`, the discard runs only while the registration's
    /// use is still that one: a caller that handed the registration back
    /// passes the use it had then. Any other use means a later owner took the
    /// registration over, which is reported as
    /// [`DegradedUnregisterStep::HandedOver`] without discarding.
    pub(super) async fn discard_degraded_registration_first(
        adapter: &Arc<MeerkatMachine>,
        ops_adapter: Option<&Arc<super::ops_adapter::MobOpsAdapter>>,
        registration: &RuntimeSessionRegistrationWitness,
        expected_use: Option<meerkat_runtime::RuntimeSessionRegistrationUse>,
        deadline: Instant,
    ) -> DegradedUnregisterStep {
        let session_id = registration.session_id();
        if adapter
            .durability_reload_required(session_id)
            .await
            .is_none()
        {
            return DegradedUnregisterStep::Unchanged;
        }
        let prior_ops_binding = match Self::recoverable_ops_binding_witness(ops_adapter, session_id)
        {
            Ok(binding) => binding,
            Err(error) => {
                return DegradedUnregisterStep::Failed(format!(
                    "durability-reload discard of runtime session {session_id} could not capture its bound operation: {error}"
                ));
            }
        };
        let discarded = tokio::time::timeout(
            deadline.saturating_duration_since(Instant::now()),
            adapter.reload_required_registration_settlement_if_current(
                registration,
                expected_use,
                prior_ops_binding
                    .as_ref()
                    .map(|witness| witness.retention_request()),
            ),
        )
        .await;
        match discarded {
            Err(_) => DegradedUnregisterStep::TimedOut,
            Ok(Ok(meerkat_runtime::ReloadRequiredRegistrationUseSettlement::Discarded {
                successor,
                successor_use,
            })) => DegradedUnregisterStep::Replaced {
                successor,
                successor_use,
            },
            Ok(Ok(meerkat_runtime::ReloadRequiredRegistrationUseSettlement::Changed)) => {
                DegradedUnregisterStep::HandedOver
            }
            Ok(
                Ok(
                    meerkat_runtime::ReloadRequiredRegistrationUseSettlement::NotDegraded
                    | meerkat_runtime::ReloadRequiredRegistrationUseSettlement::NotCurrent,
                )
                | Err(meerkat_runtime::RuntimeDriverError::RecoveryRepairBlocked { .. }),
            ) => DegradedUnregisterStep::Unchanged,
            Ok(Ok(settlement)) => DegradedUnregisterStep::Failed(format!(
                "durability-reload discard of runtime session {session_id} answered an unknown settlement: {settlement:?}"
            )),
            Ok(Err(error)) => DegradedUnregisterStep::Failed(format!(
                "durability-reload discard of runtime session {session_id} failed: {error}"
            )),
        }
    }

    /// `work_guards` is the shared work guard of the caller's side (the mob
    /// actor's for a member retirement): each cancel owner this call
    /// detaches holds a guard from it to its end.
    pub(super) async fn cancel_active_runtime_turn_before_retire_with_adapter_until(
        runtime_adapter: Option<&Arc<MeerkatMachine>>,
        ops_adapter: Option<&Arc<super::ops_adapter::MobOpsAdapter>>,
        work_guards: &super::work_guard::WorkGuardCounter,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<(), SessionError> {
        let Some(adapter) = runtime_adapter else {
            return Ok(());
        };
        if let Some(registration) = adapter
            .current_session_registration_witness(session_id)
            .await
        {
            if adapter
                .registration_is_current_without_runtime_owner(&registration)
                .await
            {
                return Ok(());
            }
            let disposition = Self::reload_durability_degraded_registration_until(
                adapter,
                ops_adapter,
                &registration,
                session_id,
                deadline,
            )
            .await
            .map_err(|failure| failure.into_retire_error(session_id))?;
            if matches!(
                disposition,
                meerkat_runtime::ReloadRequiredRegistrationDisposition::Discarded
            ) {
                let successor = adapter
                    .current_session_registration_witness(session_id)
                    .await
                    .ok_or_else(|| {
                        Self::runtime_archive_error(format!(
                            "durability-reload replacement for {session_id} published no exact successor witness"
                        ))
                    })?;
                if adapter
                    .registration_is_current_without_runtime_owner(&successor)
                    .await
                {
                    return Ok(());
                }
            }
        }
        let cleanup_spawner = meerkat_runtime::RuntimeCleanupTaskSpawner::acquire()
            .map_err(|error| Self::runtime_archive_error(error.to_string()))?;
        // Cooperative grace: a boundary cancel ends well-behaved turns; a
        // turn parked INSIDE a provider stream never reaches a boundary, so
        // retire/release (which owns the runtime teardown) escalates to the
        // machine-admitted hard cancel — the same user-interrupt authority
        // the explicit `HardCancelMember` verb rides (DEC-P6E-7).
        let mut escalate_at = Instant::now() + MEMBER_RETIRE_COOPERATIVE_GRACE;
        let mut observed_run = None;
        let mut cancel_requested_for = None;
        let mut hard_cancel_requested_for = None;
        let mut pending_hard_cancel_result: Option<(
            CoreRunId,
            oneshot::Receiver<Result<bool, meerkat_runtime::RuntimeDriverError>>,
        )> = None;
        // Queued inputs this retirement already resolved through their exact
        // cancellation; one still queued afterwards fails closed instead of
        // being retried in a loop.
        let mut cancelled_queued_inputs = std::collections::HashSet::new();
        // A boundary cancel whose acknowledgement wait expired (its exact run's
        // control path was not deliverable). Its later settlement while the
        // same run is still current is the signal that the control path is
        // deliverable again: the exact-run cancel is then re-issued, so one
        // owned retirement never depends on its first cancel converging.
        let mut pending_cancel_result = None;

        loop {
            tracing::info!(
                session_id = %session_id,
                "SessionBackend::cancel_active_runtime_turn_before_retire checking registration"
            );
            if !adapter.contains_session(session_id).await {
                return Ok(());
            }
            tracing::info!(
                session_id = %session_id,
                "SessionBackend::cancel_active_runtime_turn_before_retire loading snapshot"
            );
            let Some(snapshot) = adapter.meerkat_machine_archive_snapshot(session_id).await else {
                return Ok(());
            };
            tracing::info!(
                session_id = %session_id,
                phase = ?snapshot.control.phase,
                control_run = ?snapshot.control.current_run_id,
                queue_len = snapshot.queue.len(),
                steer_queue_len = snapshot.steer_queue.len(),
                "SessionBackend::cancel_active_runtime_turn_before_retire observed snapshot"
            );
            if !Self::runtime_run_bound(&snapshot) {
                if snapshot.queue.is_empty() && snapshot.steer_queue.is_empty() {
                    return Ok(());
                }
                // An input admitted before retirement but not yet opened as a
                // run would open one mid-retire, and that turn would hold the
                // turn-finalization boundary this retirement acquires next.
                // New admission is already fenced (the durable Retiring state
                // and the member's ingress detach), so resolve every queued
                // input typed through its exact cancellation, then re-observe.
                let settled = Self::cancel_queued_runtime_inputs_before_retire(
                    adapter,
                    session_id,
                    &snapshot,
                    &mut cancelled_queued_inputs,
                    deadline,
                )
                .await?;
                if settled {
                    continue;
                }
                // A refused cancellation is retried on the next observation,
                // paced like every other unsettled observation below.
                if Instant::now() >= deadline {
                    return Err(Self::runtime_retirement_in_progress(
                        session_id,
                        "queued_input_cancel",
                    ));
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
            let Some(active_run_id) = snapshot.control.current_run_id.clone() else {
                return Err(Self::runtime_archive_error(format!(
                    "runtime snapshot for {session_id} lost its exact run witness during retire classification"
                )));
            };
            if observed_run.as_ref() != Some(&active_run_id) {
                observed_run = Some(active_run_id.clone());
                cancel_requested_for = None;
                hard_cancel_requested_for = None;
                // Any predecessor attempt remains process-owned and exact-run
                // fenced, but its result cannot authorize control of the
                // newly observed run. Drop only our observer.
                pending_hard_cancel_result = None;
                pending_cancel_result = None;
                escalate_at = Instant::now() + MEMBER_RETIRE_COOPERATIVE_GRACE;
            }

            if let Some((pending_run_id, pending_result)) = pending_hard_cancel_result.as_mut() {
                debug_assert_eq!(pending_run_id, &active_run_id);
                match pending_result.try_recv() {
                    Ok(Ok(true)) => {
                        // The exact process-owned attempt was accepted. Keep
                        // suppression in place while the machine converges.
                        pending_hard_cancel_result = None;
                    }
                    Ok(Ok(false)) => {
                        tracing::debug!(
                            session_id = %session_id,
                            run_id = %active_run_id,
                            "late exact hard-cancel reported stale while the run remained current; retaining escalation authority for retry"
                        );
                        pending_hard_cancel_result = None;
                        hard_cancel_requested_for = None;
                    }
                    Ok(Err(error)) => {
                        tracing::debug!(
                            session_id = %session_id,
                            run_id = %active_run_id,
                            error = %error,
                            "late exact hard-cancel rejected while the run remained current; retaining escalation authority for retry"
                        );
                        pending_hard_cancel_result = None;
                        hard_cancel_requested_for = None;
                    }
                    Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
                    Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                        return Err(Self::runtime_archive_error(format!(
                            "process-owned exact hard-cancel task ended without a result for {session_id} run {active_run_id}"
                        )));
                    }
                }
            }

            if let Some(pending) = pending_cancel_result.as_mut() {
                let pending: &mut oneshot::Receiver<_> = pending;
                if !matches!(
                    pending.try_recv(),
                    Err(tokio::sync::oneshot::error::TryRecvError::Empty)
                ) {
                    tracing::info!(
                        session_id = %session_id,
                        run_id = %active_run_id,
                        "blocked boundary cancel settled while its run is still current; re-issuing the exact-run cancel"
                    );
                    pending_cancel_result = None;
                    cancel_requested_for = None;
                }
            }
            if cancel_requested_for.as_ref() != Some(&active_run_id) {
                tracing::info!(
                    session_id = %session_id,
                    run_id = %active_run_id,
                    "SessionBackend::cancel_active_runtime_turn_before_retire requesting boundary cancel"
                );
                let remaining =
                    Self::retirement_remaining(session_id, deadline, "cooperative_cancel")?;
                let callback_wait = remaining.min(MEMBER_RETIRE_CALLBACK_WAIT);
                let task_adapter = Arc::clone(adapter);
                let task_session_id = session_id.clone();
                let task_run_id = active_run_id.clone();
                let (cancel_result_tx, mut cancel_result_rx) = oneshot::channel();
                let work_guard = work_guards.take("cooperative_run_cancel_owner");
                cleanup_spawner.spawn_detached(work_guard.settled_after(async move {
                    let result = task_adapter
                        .cancel_after_boundary_run_if_current(&task_session_id, &task_run_id)
                        .await;
                    let _ = cancel_result_tx.send(result);
                }));
                match tokio::time::timeout(callback_wait, &mut cancel_result_rx).await {
                    Ok(Ok(Ok(_))) => {}
                    Ok(Ok(Err(error))) => {
                        let still_exact = adapter
                            .meerkat_machine_archive_snapshot(session_id)
                            .await
                            .is_some_and(|snapshot| {
                                snapshot.control.current_run_id.as_ref() == Some(&active_run_id)
                                    && Self::runtime_turn_cancellable(&snapshot)
                            });
                        if still_exact {
                            // Cooperative cancellation is best-effort. A live
                            // session actor can already be ShuttingDown while
                            // the runtime machine still owns this exact
                            // Running run, so its boundary hook may reject.
                            // Preserve the exact observation and continue the
                            // documented escalation ladder instead of turning
                            // that rejection into a fatal retirement result.
                            tracing::debug!(
                                session_id = %session_id,
                                run_id = %active_run_id,
                                %error,
                                "cooperative exact-run cancellation rejected while the run remained current; retaining witness for hard-cancel escalation"
                            );
                        } else {
                            continue;
                        }
                    }
                    Ok(Err(receive_error)) => {
                        return Err(Self::runtime_archive_error(format!(
                            "process-owned exact-run cancel-before-retire task ended without a result for {session_id} run {active_run_id}: {receive_error}"
                        )));
                    }
                    Err(_) => {
                        // The process-owned exact-run task retains its machine
                        // authority after this acknowledgement wait expires.
                        // It will either converge this run or revalidate stale.
                        tracing::warn!(
                            session_id = %session_id,
                            run_id = %active_run_id,
                            "cooperative retire cancellation callback exceeded grace; exact task retained while escalation proceeds"
                        );
                        pending_cancel_result = Some(cancel_result_rx);
                    }
                }
                cancel_requested_for = Some(active_run_id.clone());
            }

            if hard_cancel_requested_for.as_ref() != Some(&active_run_id)
                && Instant::now() >= escalate_at
            {
                let remaining = Self::retirement_remaining(session_id, deadline, "hard_cancel")?;
                let callback_wait = remaining.min(MEMBER_RETIRE_CALLBACK_WAIT);
                let task_adapter = Arc::clone(adapter);
                let task_session_id = session_id.clone();
                let task_run_id = active_run_id.clone();
                let (hard_cancel_result_tx, mut hard_cancel_result_rx) = oneshot::channel();
                let work_guard = work_guards.take("hard_run_cancel_owner");
                cleanup_spawner.spawn_detached(work_guard.settled_after(async move {
                    let result = task_adapter
                        .hard_cancel_run_if_current(
                            &task_session_id,
                            &task_run_id,
                            "member retire requires runtime teardown",
                        )
                        .await;
                    let _ = hard_cancel_result_tx.send(result);
                }));
                let retain_hard_cancel_attempt = match tokio::time::timeout(
                    callback_wait,
                    &mut hard_cancel_result_rx,
                )
                .await
                {
                    Ok(Ok(Ok(true))) => true,
                    Ok(Ok(Ok(false))) => {
                        // `false` is a level-triggered stale observation, not
                        // proof that the run seen by this retirement owner is
                        // terminal. Reobserve under the exact run witness and
                        // leave escalation eligible when the same run remains
                        // current. This covers projection races without ever
                        // redirecting the retry onto a successor run.
                        let still_exact = adapter
                            .meerkat_machine_archive_snapshot(session_id)
                            .await
                            .is_some_and(|snapshot| {
                                snapshot.control.current_run_id.as_ref() == Some(&active_run_id)
                                    && Self::runtime_turn_cancellable(&snapshot)
                            });
                        if still_exact {
                            tracing::debug!(
                                session_id = %session_id,
                                run_id = %active_run_id,
                                "exact hard-cancel reported stale while the run remained current; retaining escalation authority for retry"
                            );
                        }
                        false
                    }
                    Ok(Ok(Err(error))) => {
                        tracing::debug!(
                            session_id = %session_id,
                            run_id = %active_run_id,
                            error = %error,
                            "exact hard-cancel escalation before retire rejected; retaining escalation authority for exact retry"
                        );
                        // The process-owned attempt has completed with a
                        // typed error, so no callback remains in flight. Keep
                        // the same run eligible for another exact attempt;
                        // the next snapshot either proves convergence/stale
                        // or reissues without ever targeting a successor.
                        false
                    }
                    Ok(Err(receive_error)) => {
                        return Err(Self::runtime_archive_error(format!(
                            "process-owned exact hard-cancel task ended without a result for {session_id} run {active_run_id}: {receive_error}"
                        )));
                    }
                    Err(_) => {
                        tracing::warn!(
                            session_id = %session_id,
                            run_id = %active_run_id,
                            "hard-cancel callback exceeded bounded wait; exact task retained until it converges or revalidates stale"
                        );
                        pending_hard_cancel_result =
                            Some((active_run_id.clone(), hard_cancel_result_rx));
                        true
                    }
                };
                if retain_hard_cancel_attempt {
                    hard_cancel_requested_for = Some(active_run_id.clone());
                }
            }

            if Instant::now() >= deadline {
                return Err(Self::runtime_retirement_in_progress(
                    session_id,
                    "active_runtime_turn",
                ));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Resolve the snapshot's queued-but-unopened inputs through the exact
    /// input cancellation authority: a still-queued input is abandoned typed
    /// (`Cancelled`) and its waiter resolved; one that a run already staged is
    /// cancelled on that exact run. Returns whether every cancellation
    /// settled; `cancelled` records the inputs whose cancellation settled.
    async fn cancel_queued_runtime_inputs_before_retire(
        adapter: &Arc<MeerkatMachine>,
        session_id: &SessionId,
        snapshot: &meerkat_runtime::MeerkatArchiveSnapshot,
        cancelled: &mut std::collections::HashSet<meerkat_core::lifecycle::InputId>,
        deadline: Instant,
    ) -> Result<bool, SessionError> {
        let mut settled = true;
        for input_id in snapshot.queue.iter().chain(snapshot.steer_queue.iter()) {
            if cancelled.contains(input_id) {
                return Err(Self::runtime_archive_error(format!(
                    "queued input {input_id} of {session_id} stayed queued after its exact cancellation settled during retire"
                )));
            }
            let remaining =
                Self::retirement_remaining(session_id, deadline, "queued_input_cancel")?;
            tracing::info!(
                session_id = %session_id,
                input_id = %input_id,
                "SessionBackend::cancel_active_runtime_turn_before_retire cancelling queued input"
            );
            #[cfg(test)]
            let returned = enter_queued_cancel_test_gate(session_id).await;
            let outcome = tokio::time::timeout(
                remaining,
                adapter.cancel_input_if_present(session_id, input_id, "member retire"),
            )
            .await
            .map_err(|_| Self::runtime_retirement_in_progress(session_id, "queued_input_cancel"))?;
            #[cfg(test)]
            if let Some(returned) = returned {
                let _ = returned.send(());
            }
            match outcome {
                Ok(_) => {
                    cancelled.insert(input_id.clone());
                }
                Err(error) => {
                    // The snapshot is an observation, not a hold: the runtime
                    // loop can stage the input before this call, and the exact
                    // cancellation then targets its run through the session's
                    // interrupt authority, which a session service may not
                    // implement; that run can also end and requeue the input.
                    // Not fatal: the caller re-observes, a bound run goes
                    // through the cancel ladder (which tolerates a refused
                    // hard cancel), and a still-queued input is cancelled
                    // again.
                    settled = false;
                    tracing::debug!(
                        session_id = %session_id,
                        input_id = %input_id,
                        %error,
                        "exact queued-input cancellation before retire did not settle; re-observing"
                    );
                }
            }
        }
        Ok(settled)
    }

    async fn wait_for_runtime_retire_drain(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<(), SessionError> {
        let Some(adapter) = &self.runtime_adapter else {
            return Ok(());
        };
        let mut terminal_abandon_requested = false;

        loop {
            if !adapter.contains_session(session_id).await {
                return Ok(());
            }
            let Some(snapshot) = adapter.meerkat_machine_archive_snapshot(session_id).await else {
                return Ok(());
            };
            let ingress_quiescent = snapshot.queue.is_empty() && snapshot.steer_queue.is_empty();
            // Retired is machine-owned terminal lifecycle truth for archive
            // purposes. The spine may preserve diagnostic run ids after retire,
            // so unregister must not wait on those ids once ingress is empty.
            let lifecycle_retired = matches!(
                snapshot.control.phase,
                meerkat_runtime::RuntimeState::Retired | meerkat_runtime::RuntimeState::Stopped
            );
            let no_run_bound = snapshot.control.current_run_id.is_none();
            let no_completion_waiters = snapshot.completion_waiters.input_count == 0
                && snapshot.completion_waiters.waiter_count == 0;
            if (ingress_quiescent && (lifecycle_retired || no_run_bound))
                || (lifecycle_retired && no_run_bound && no_completion_waiters)
            {
                return Ok(());
            }
            if lifecycle_retired && no_run_bound && !terminal_abandon_requested {
                terminal_abandon_requested = true;
                let result = adapter
                    .abandon_retired_pending_inputs_before(
                        session_id,
                        "mob archive terminal retire drain cleanup".to_string(),
                        deadline,
                    )
                    .await;
                match result {
                    Ok(_) => {}
                    Err(
                        meerkat_runtime::RuntimeDriverError::RuntimeTerminalPublicationInProgress {
                            ..
                        },
                    ) => {
                        return Err(Self::runtime_retirement_in_progress(
                            session_id,
                            "retire_terminal_publication",
                        ));
                    }
                    Err(error) => {
                        return Err(Self::runtime_archive_error(format!(
                            "runtime stop after terminal retire before mob archive failed for {session_id}: {error}"
                        )));
                    }
                }
                continue;
            }
            if Instant::now() >= deadline {
                return Err(Self::runtime_retirement_in_progress(
                    session_id,
                    "retire_drain",
                ));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn archive_with_authority_then_unregister<'a>(
        &'a self,
        session_id: &'a SessionId,
    ) -> ArchiveDisposalFuture<'a> {
        self.archive_with_authority_then_unregister_until(
            session_id,
            Instant::now() + MEMBER_RETIRE_TOTAL_TIMEOUT,
        )
    }

    fn archive_with_authority_then_unregister_until<'a>(
        &'a self,
        session_id: &'a SessionId,
        deadline: Instant,
    ) -> ArchiveDisposalFuture<'a> {
        Box::pin(async move {
            let quiescent = self
                .acquire_quiescent_runtime_turn_finalization_boundary(session_id, deadline)
                .await?;
            let boundary = quiescent.boundary;
            let recovered_ops_rebind = quiescent.recovered_ops_rebind;
            let remaining =
                Self::retirement_remaining(session_id, deadline, "session_archive_and_unregister")?;
            let cleanup_spawner = meerkat_runtime::RuntimeCleanupTaskSpawner::acquire()
                .map_err(|error| Self::runtime_archive_error(error.to_string()))?;
            let task_owner = self.clone();
            let task_session_id = session_id.clone();
            let (result_tx, result_rx) = oneshot::channel();
            // The owner outlives a caller past its deadline: it holds a work
            // guard from here to its end.
            let work_guard = self.work_guards.take("archive_then_unregister_owner");
            cleanup_spawner.spawn_detached(work_guard.settled_after(async move {
                let result = std::panic::AssertUnwindSafe(
                    task_owner.archive_with_authority_then_unregister_under_boundary(
                        &task_session_id,
                        deadline,
                        boundary,
                        recovered_ops_rebind,
                    ),
                )
                .catch_unwind()
                .await
                .unwrap_or_else(|_| {
                    Err(Self::runtime_archive_error(format!(
                        "process-owned archive disposal panicked for session {task_session_id}"
                    )))
                });
                let _ = result_tx.send(result);
            }));
            tokio::time::timeout(remaining, result_rx)
                .await
                .map_err(|_| {
                    Self::runtime_retirement_in_progress(
                        session_id,
                        "session_archive_and_unregister",
                    )
                })?
                .map_err(|error| {
                    Self::runtime_archive_error(format!(
                        "process-owned archive disposal ended without a result for {session_id}: {error}"
                    ))
                })?
        })
    }

    fn archive_with_authority_then_unregister_under_boundary<'a>(
        &'a self,
        session_id: &'a SessionId,
        deadline: Instant,
        boundary: RuntimeTurnFinalizationBoundaryLease,
        recovered_ops_rebind: Option<Arc<RecoveredSessionOpsRebind>>,
    ) -> ArchiveDisposalFuture<'a> {
        Box::pin(async move {
            tracing::info!(
                session_id = %session_id,
                "SessionBackend::archive_with_authority_then_unregister start"
            );

            // Capture durable ownership before retiring the runtime. For a
            // runtime-backed persistent service, retirement deliberately
            // changes the authoritative read source from the runtime
            // snapshot to the durable session-store projection. A freshly
            // materialized deferred member can have an authoritative runtime
            // snapshot before that projection is populated; probing only
            // after Retire therefore misclassifies an owned member as a
            // host-owned session and skips its required archive.
            let archive_authority_owned = self
                .session_service
                .session_known_to_archive_authority(session_id)
                .await?;
            let expected_state = self
                .capture_exact_runtime_state_for_disposal(session_id)
                .await?;
            // Ownership read on the owning authority BEFORE retirement and
            // archiving: a member adopted from a host-owned session service
            // (`MemberLaunchMode::Resume` over a store the mob does not own,
            // e.g. an embedder's console sessions) legitimately has no
            // durable record here. For those, disposal means retiring the
            // runtime session and releasing the binding — the durable
            // session's lifecycle belongs to its host, and archiving through
            // the mob authority is not this mob's to perform. The
            // NotFound-with-registered-runtime escalation below stays fully
            // fail-closed for sessions the authority DOES own (a mid-archive
            // record loss is a genuine split-state, never tolerated).
            // Ownership is unchanged when a prior cleanup already removed
            // the registration, or a broken member has no remaining runtime.
            // Keep the same disposal classification without asking an
            // authority that does not own the record to create an archive.
            if !archive_authority_owned && self.runtime_adapter.is_some() {
                if recovered_ops_rebind.is_some() {
                    return Err(Self::runtime_archive_error(format!(
                        "durability-reload operation handoff for {session_id} cannot be downgraded to host-owned disposal"
                    )));
                }
                tracing::info!(
                    session_id = %session_id,
                    "mob archive authority does not own this session's durable record; completing host-owned disposal (runtime retire + binding release)"
                );
                let boundary = self
                    .retire_runtime_after_turn_boundary(session_id, boundary, deadline)
                    .await?;
                self.unregister_runtime_session_binding(session_id, &expected_state, boundary)
                    .await?;
                return Ok(ArchiveDisposalOutcome {
                    disposal: crate::machines::mob_machine::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned,
                    recovered_ops_retired: false,
                });
            }

            tracing::info!(
                session_id = %session_id,
                "SessionBackend::archive_with_authority_then_unregister archiving session service"
            );
            // Persistent runtime-backed services own the commit-first archive
            // protocol themselves: durable document terminal first, runtime
            // retire second. Quiesce any active turn before entering that
            // protocol, but do not pre-retire the owned session here: doing so
            // destroys the very snapshot that protocol must archive and lets
            // an in-flight RunCompleted race a Retired machine.
            // Only a recovered operation handoff rides the hook-bearing
            // archive lane; ordinary retirement keeps the plain boundary
            // protocol, whose retry classification already tolerates a
            // Draining/retired retry anchor left by failed cleanup.
            let archive_result = match recovered_ops_rebind.as_ref() {
                Some(hook) => {
                    let post_commit_hook = Arc::clone(hook)
                        as Arc<dyn meerkat_runtime::MachineSessionArchivePostCommitHook>;
                    self.session_service
                        .archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_and_hook_before(
                            session_id,
                            deadline,
                            Some(post_commit_hook),
                        )
                        .await
                }
                None => {
                    self.session_service
                        .archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_before(
                            session_id, deadline,
                        )
                        .await
                }
            };
            match archive_result {
                Ok(()) => {
                    let recovered_ops_retired = recovered_ops_rebind.as_ref().is_some_and(|hook| {
                        hook.retired.load(std::sync::atomic::Ordering::Acquire)
                    });
                    if recovered_ops_rebind.is_some() && !recovered_ops_retired {
                        return Err(Self::runtime_archive_error(format!(
                            "archive for {session_id} skipped its recovered operation pre-retire hook"
                        )));
                    }
                    #[cfg(test)]
                    self.run_recovered_ops_after_hook_test_gate(session_id)
                        .await;
                    tracing::info!(
                        session_id = %session_id,
                        "SessionBackend::archive_with_authority_then_unregister unregistering runtime binding"
                    );
                    self.unregister_runtime_session_binding(session_id, &expected_state, boundary)
                        .await?;
                    if let Some(receipt) = recovered_ops_rebind.as_ref() {
                        receipt
                            .ops_adapter
                            .clear_recovered_session_binding_retired_receipt_exact(
                                session_id,
                                &receipt.binding,
                                &(Arc::clone(&receipt.registry) as Arc<dyn OpsLifecycleRegistry>),
                            )
                            .map_err(|error| Self::runtime_archive_error(error.to_string()))?;
                    }
                    tracing::info!(
                        session_id = %session_id,
                        "SessionBackend::archive_with_authority_then_unregister complete"
                    );
                    Ok(ArchiveDisposalOutcome {
                        disposal: crate::machines::mob_machine::MemberSessionDisposal::Archived,
                        recovered_ops_retired,
                    })
                }
                Err(SessionError::NotFound { id }) => {
                    if let Some(adapter) = &self.runtime_adapter
                        && adapter.contains_session(session_id).await
                    {
                        // Ask 21d: the escalation below exists to protect a
                        // LIVE runtime the archive authority cannot see (a
                        // genuine split-state). A runtime in a TERMINAL
                        // lifecycle phase — either an earlier retry retired
                        // it or the service's commit-first archive protocol
                        // reached its runtime-retire step — has no live
                        // obligations left to protect: registration is
                        // un-unregistered residue, and failing here strands
                        // the member in `retiring` on wirings whose archive
                        // authority genuinely never owned the session
                        // (identity-first gateway mob-plane workers).
                        // Complete the disposal instead.
                        use meerkat_runtime::service_ext::SessionServiceRuntimeExt as _;
                        let runtime_state = adapter.runtime_state(session_id).await;
                        // Retired and Stopped both complete disposal: the
                        // machine's Retire input admits Stopped, so the
                        // durable-retire helper retires a stopped runtime
                        // durably as a machine transition instead of the
                        // former silent early-return. LIVE phases keep the
                        // fail-closed escalation below.
                        if matches!(
                            runtime_state,
                            Ok(meerkat_runtime::RuntimeState::Retired
                                | meerkat_runtime::RuntimeState::Stopped)
                        ) {
                            tracing::info!(
                                session_id = %session_id,
                                state = ?runtime_state,
                                "mob archive authority returned NotFound for a terminal-phase registered runtime; completing disposal"
                            );
                            let boundary = self
                                .retire_runtime_after_turn_boundary(session_id, boundary, deadline)
                                .await?;
                            self.unregister_runtime_session_binding(
                                session_id,
                                &expected_state,
                                boundary,
                            )
                            .await?;
                            if let Some(receipt) = recovered_ops_rebind.as_ref() {
                                receipt
                                    .ops_adapter
                                    .clear_recovered_session_binding_retired_receipt_exact(
                                        session_id,
                                        &receipt.binding,
                                        &(Arc::clone(&receipt.registry)
                                            as Arc<dyn OpsLifecycleRegistry>),
                                    )
                                    .map_err(|error| {
                                        Self::runtime_archive_error(error.to_string())
                                    })?;
                            }
                            if archive_authority_owned {
                                // Owned AlreadyArchived is represented by the
                                // service's public NotFound contract. Preserve
                                // that success-class distinction for the
                                // caller instead of laundering it into the
                                // host-owned degradation.
                                return Err(SessionError::NotFound { id });
                            }
                            // No archived document exists (the authority
                            // NotFound'd): the durable session belongs to its
                            // host — the same host-owned disposal fact as the
                            // pre-archive ownership-probe arm above.
                            return Ok(ArchiveDisposalOutcome {
                                disposal: crate::machines::mob_machine::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned,
                                recovered_ops_retired: false,
                            });
                        }
                        return Err(SessionError::Agent(
                            meerkat_core::error::AgentError::InternalError(format!(
                                "mob archive authority returned NotFound for registered runtime session {session_id}"
                            )),
                        ));
                    }
                    self.unregister_runtime_session_binding(session_id, &expected_state, boundary)
                        .await?;
                    if let Some(receipt) = recovered_ops_rebind.as_ref() {
                        receipt
                            .ops_adapter
                            .clear_recovered_session_binding_retired_receipt_exact(
                                session_id,
                                &receipt.binding,
                                &(Arc::clone(&receipt.registry) as Arc<dyn OpsLifecycleRegistry>),
                            )
                            .map_err(|error| Self::runtime_archive_error(error.to_string()))?;
                    }
                    if archive_authority_owned {
                        // Preserve the owned authority's public NotFound
                        // contract. `dispose` maps it to the idempotent
                        // AlreadyArchived success class.
                        Err(SessionError::NotFound { id })
                    } else {
                        // A first host-owned disposal unregisters the runtime,
                        // so every retry reaches this no-registration branch.
                        // Durable ownership has not changed: retain the exact
                        // runtime-only verdict instead of laundering the retry
                        // into AlreadyArchived merely because cleanup already
                        // removed the adapter binding.
                        Ok(ArchiveDisposalOutcome {
                            disposal: crate::machines::mob_machine::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned,
                            recovered_ops_retired: false,
                        })
                    }
                }
                Err(error) => Err(error),
            }
        })
    }
}

/// Project an exact trusted-peer descriptor from a live comms runtime.
///
/// This helper is independent of the optional runtime adapter. Resume and
/// peer-recovery code must remain compilable when that adapter is disabled.
pub(super) fn trusted_peer_spec_from_runtime(
    fallback_name: &str,
    runtime: &dyn CoreCommsRuntime,
) -> Result<Option<TrustedPeerDescriptor>, MobError> {
    let Some(peer_id) = runtime.peer_id() else {
        return Ok(None);
    };
    let Some(pubkey) = runtime.public_key_bytes() else {
        return Ok(None);
    };
    TrustedPeerDescriptor::validate_pubkey_for_peer_id(peer_id, &pubkey).map_err(|error| {
        MobError::WiringError(format!("invalid peer spec for '{fallback_name}': {error}"))
    })?;
    let name = runtime
        .comms_name()
        .unwrap_or_else(|| fallback_name.to_string());
    let name = PeerName::new(name).map_err(|error| {
        MobError::WiringError(format!(
            "invalid peer spec for '{fallback_name}': invalid peer name: {error}"
        ))
    })?;
    let address = runtime
        .advertised_address()
        .unwrap_or_else(|| format!("inproc://{fallback_name}"));
    let address = PeerAddress::parse(&address).map_err(|error| {
        MobError::WiringError(format!(
            "invalid peer spec for '{fallback_name}': invalid peer address: {error}"
        ))
    })?;
    Ok(Some(TrustedPeerDescriptor {
        peer_id,
        name,
        address,
        pubkey,
    }))
}

/// Project a detached registration's unregister stage into the mob's typed
/// detachment vocabulary.
#[cfg(feature = "runtime-adapter")]
fn member_runtime_detachment(
    unregister: &meerkat_runtime::RuntimeDetachedUnregister,
) -> crate::MemberRuntimeDetachment {
    match unregister {
        meerkat_runtime::RuntimeDetachedUnregister::NotStarted => {
            crate::MemberRuntimeDetachment::UnregisterNotStarted
        }
        meerkat_runtime::RuntimeDetachedUnregister::InFlight => {
            crate::MemberRuntimeDetachment::UnregisterInFlight
        }
        meerkat_runtime::RuntimeDetachedUnregister::Failed(_) => {
            crate::MemberRuntimeDetachment::UnregisterFailed
        }
    }
}

/// Whether `session_id`'s registration refused a run-start hold or release
/// because it is leaving through its unregister
/// ([`meerkat_runtime::MeerkatMachine::unregister_owed`]), or was removed
/// after the refusal. Either way it has no run and starts none.
#[cfg(feature = "runtime-adapter")]
async fn registration_unregister_owed_or_gone(
    adapter: &meerkat_runtime::MeerkatMachine,
    session_id: &SessionId,
) -> bool {
    adapter.unregister_owed(session_id).await || !adapter.contains_session(session_id).await
}

#[cfg(feature = "runtime-adapter")]
impl SessionBackend {
    /// Hold the member's run starts (#1500) and treat the run the hold found
    /// current as `cancel` says.
    async fn stop_member_runtime_with(
        &self,
        member_ref: &MemberRef,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
        cancel: MemberRunCancel,
    ) -> Result<super::stop_report::MemberStopOutcome, MobError> {
        use super::stop_report::{MemberRunStarts, MemberStopOutcome, MemberStopRun};
        let session_id = Self::require_session(member_ref, "stop")?;
        let Some(adapter) = &self.runtime_adapter else {
            // No runtime authority to hold: interrupt as before, and say so.
            if cancel != MemberRunCancel::Leave {
                self.interrupt_member(member_ref, expected_member).await?;
            }
            return Ok(MemberStopOutcome {
                run: MemberStopRun::Interrupted,
                starts: MemberRunStarts::NotHoldable {
                    reason: super::stop_report::NotHoldableReason::ProvisionerLacksCapability,
                },
            });
        };
        if !adapter.contains_session(&session_id).await {
            // An unregistered runtime has no queue and no run.
            return Ok(MemberStopOutcome {
                run: MemberStopRun::NoRun,
                starts: MemberRunStarts::Held,
            });
        }
        // A durability-degraded registration refuses the hold at its
        // durability gate. Confirmed by `durability_reload_required`, that
        // refusal is the member's typed outcome: the registration starts no
        // run until a reload replaces it, and a Shutdown's teardown discards
        // it. A refusal the read does not confirm means a concurrent reload
        // published a healthy registration meanwhile; that one is held, and
        // the hold is tried at most once more.
        let mut retried = false;
        let hold = loop {
            match adapter
                .hold_run_starts(&session_id, meerkat_runtime::RunStartHoldReason::MobStop)
                .await
            {
                Ok(hold) => break hold,
                Err(error @ meerkat_runtime::RuntimeDriverError::RecoveryRepairBlocked { .. }) => {
                    if adapter
                        .durability_reload_required(&session_id)
                        .await
                        .is_some()
                    {
                        return Ok(MemberStopOutcome {
                            run: MemberStopRun::ReloadRequired,
                            starts: MemberRunStarts::ReloadRequired,
                        });
                    }
                    if retried {
                        return Err(MobError::Internal(format!(
                            "holding run starts for '{session_id}' failed: {error}"
                        )));
                    }
                    retried = true;
                }
                // A registration whose unregister is owed refuses every
                // lifecycle mutation, this hold included: typed
                // `UnregisterFinalizationOutcomeUnknown` while the
                // unregister's final transition is staged (its store
                // finalization in flight, or its outcome unknown), and
                // `ValidationFailed` as the teardown-only anchor a failed
                // finalization leaves. Its runtime loop already exited, which
                // ended its last run, so the refusal is the member's typed
                // outcome too: it has no run, and it starts none until the
                // unregister removes it (a Shutdown's teardown joins or
                // retries that unregister); the `MobStop` a Stop staged before
                // the hold holds any registration that replaces it until
                // Resume. `unregister_owed` confirms the state, which lasts
                // until the registration is removed; one removed after the
                // refusal is answered as one absent before the hold.
                Err(_) if registration_unregister_owed_or_gone(adapter, &session_id).await => {
                    tracing::info!(
                        %session_id,
                        "member stop met a registration whose unregister is owed: no run, run starts held"
                    );
                    return Ok(MemberStopOutcome {
                        run: MemberStopRun::NoRun,
                        starts: MemberRunStarts::Held,
                    });
                }
                Err(error) => {
                    return Err(MobError::Internal(format!(
                        "holding run starts for '{session_id}' failed: {error}"
                    )));
                }
            }
        };
        // Test seam between the hold and the cancel
        // (`STOP_MEMBER_CANCEL_TEST_HOOKS`).
        #[cfg(test)]
        let _cancel_answered = if cancel != MemberRunCancel::Leave && hold.current_run.is_some() {
            let hook = STOP_MEMBER_CANCEL_TEST_HOOKS
                .lock()
                .expect("stop member cancel hook")
                .remove(&session_id);
            match hook {
                Some((reached_tx, release_rx, answered_tx)) => {
                    let _ = reached_tx.send(());
                    let _ = release_rx.await;
                    Some(answered_tx)
                }
                None => None,
            }
        } else {
            None
        };
        let run = match (hold.current_run, cancel) {
            (None, _) => MemberStopRun::NoRun,
            (Some(run_id), MemberRunCancel::Leave) => MemberStopRun::LeftRunning { run_id },
            // Shutdown: the exact-run hard cancel the runtime unregister would
            // otherwise deliver later. The run still ends through its typed
            // cancelled terminal.
            (Some(run_id), MemberRunCancel::Now) => match adapter
                .hard_cancel_run_if_current(&session_id, &run_id, "mob shutdown")
                .await
            {
                // Delivered, or delivered with its outcome still owned by
                // the runtime's reconciliation (the executor may already have
                // finished the run while the machine has not recorded it).
                // Either way the run's recorded terminal decides what the
                // Shutdown reports, once the member's stop sees it settle.
                Ok(true)
                | Err(meerkat_runtime::RuntimeDriverError::InterruptDispatchOutcomeUnknown {
                    ..
                }) => MemberStopRun::CancelDispatched { run_id },
                Ok(false)
                | Err(
                    meerkat_runtime::RuntimeDriverError::StaleAuthority { .. }
                    | meerkat_runtime::RuntimeDriverError::NotReady { .. },
                ) => MemberStopRun::RunEndedBeforeCancel { run_id },
                // Refused: `ReloadRequired` when the registration degraded
                // after the hold, a failed stop otherwise.
                Err(error) => {
                    stop_member_cancel_refusal(adapter, &session_id, error, || {
                        format!("cancelling a run of '{session_id}' for shutdown failed")
                    })
                    .await?
                }
            },
            (Some(run_id), MemberRunCancel::AtBoundary) => match classify_stop_member_cancel(
                adapter
                    .cancel_after_boundary_run_if_current(&session_id, &run_id)
                    .await,
                run_id,
            ) {
                Ok(run) => run,
                Err(error) => {
                    stop_member_cancel_refusal(adapter, &session_id, error, || {
                        format!("cancelling a run of '{session_id}' failed")
                    })
                    .await?
                }
            },
        };
        Ok(MemberStopOutcome {
            run,
            starts: MemberRunStarts::Held,
        })
    }

    /// Cancel the work the member had admitted at one cancel point, through
    /// the runtime. The runtime takes the cancel point under the session gate
    /// that stages runs: it abandons every queued input there and names the
    /// run current there, which is then cancelled exactly, at its next
    /// boundary. Input admitted after the cancel point, and any run it
    /// starts, is never touched: no ambient cancel that a later run could pick
    /// up. A member with no admitted work, or whose run ended first, has
    /// nothing left to cancel and succeeds.
    async fn cancel_member_admitted_work_exact(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "cancel")?;
        let Some(adapter) = &self.runtime_adapter else {
            return self.interrupt_member(member_ref, expected_member).await;
        };
        let admitted = adapter
            .abandon_queued_inputs_at_cancel_point(&session_id, "member work cancelled")
            .await
            .map_err(|error| {
                member_work_cancel_error(member_identity, error, || {
                    format!("abandoning the queued input of '{session_id}' failed")
                })
            })?;
        let Some(admitted) = admitted else {
            // An unregistered runtime has no queue and no run.
            return Ok(());
        };
        let run = match admitted.current_run {
            None => MemberRunCancelOutcome::NoRun,
            Some(run_id) => classify_member_run_cancel(
                adapter
                    .cancel_after_boundary_run_if_current(&session_id, &run_id)
                    .await,
                run_id,
            )
            .map_err(|error| {
                member_work_cancel_error(member_identity, error, || {
                    format!("cancelling the current run of '{session_id}' failed")
                })
            })?,
        };
        let outcome = MemberWorkCancelOutcome {
            run,
            abandoned_queued_inputs: admitted.queued_inputs,
        };
        tracing::debug!(
            session_id = %session_id,
            ?outcome,
            "member work cancel resolved"
        );
        Ok(())
    }

    #[cfg(test)]
    pub(super) async fn pending_turn_finalization_boundary_followers(
        &self,
        session_id: &SessionId,
    ) -> Option<u64> {
        let key = PendingTurnFinalizationBoundaryKey {
            session_service_identity: Arc::as_ptr(&self.session_service).cast::<()>() as usize,
            session_id: session_id.clone(),
        };
        pending_turn_finalization_boundaries()
            .lock()
            .await
            .get(&key)
            .map(|pending| pending.followers.load(std::sync::atomic::Ordering::Acquire))
    }

    /// Replace one retained serving attachment at the explicit mob-resume seam.
    ///
    /// A newly reconstructed mob owns a fresh attachment-local sidecar map, so
    /// it cannot adopt an executor minted for the prior mob actor. Retire that
    /// exact incarnation through the machine-owned teardown saga; its post-stop
    /// cleanup removes only the old actor/sidecar and clears only old queued
    /// work. The caller can then use the ordinary `ResumedDurable` provision
    /// path to mint a new actor, attachment, and sidecar.
    async fn retire_exact_attachment_for_explicit_resume(
        &self,
        session_id: &SessionId,
        deadline: Instant,
        admission: Option<super::state::LifecycleAdmissionSignal>,
    ) -> Result<bool, MobError> {
        let observer = {
            let mut retirements = self
                .explicit_resume_retirements
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(observer) = retirements.get(session_id) {
                observer.clone()
            } else {
                if Instant::now() >= deadline {
                    return Err(MobError::LifecycleOperationAdmissionPending {
                        intent: "explicit_resume".to_string(),
                        stage: "attachment_retirement_admission",
                    });
                }
                let (result_tx, result_rx) = oneshot::channel();
                let observer = ExplicitResumeAttachmentRetirement {
                    completion: Arc::new(Mutex::new(result_rx)),
                };
                retirements.insert(session_id.clone(), observer.clone());
                let backend = self.clone();
                let task_session_id = session_id.clone();
                // The shared owner runs to its end whoever still waits for
                // it: it holds a work guard from here to its end.
                let work_guard = self
                    .work_guards
                    .take("explicit_resume_exact_attachment_retirement");
                tokio::spawn(work_guard.settled_after(async move {
                    let result = backend
                        .retire_exact_attachment_for_explicit_resume_owned(
                            &task_session_id,
                            OwnLiveAttachment::Keep,
                        )
                        .await;
                    let _ = result_tx.send(result);
                }));
                observer
            }
        };
        if let Some(admission) = admission.as_ref() {
            admission.admit();
        }

        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| MobError::LifecycleOperationPending {
                intent: format!("explicit_resume_attachment_retirement:{session_id}"),
            })?;
        let mut completion = tokio::time::timeout(remaining, observer.completion.lock())
            .await
            .map_err(|_| MobError::LifecycleOperationPending {
                intent: format!("explicit_resume_attachment_retirement:{session_id}"),
            })?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| MobError::LifecycleOperationPending {
                intent: format!("explicit_resume_attachment_retirement:{session_id}"),
            })?;
        let result = tokio::time::timeout(remaining, &mut *completion)
            .await
            .map_err(|_| MobError::LifecycleOperationPending {
                intent: format!("explicit_resume_attachment_retirement:{session_id}"),
            })?
            .map_err(|error| {
                MobError::Internal(format!(
                    "owned explicit-resume takeover for '{session_id}' ended without a result: {error}"
                ))
            })?;
        drop(completion);

        let mut retirements = self
            .explicit_resume_retirements
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if retirements
            .get(session_id)
            .is_some_and(|current| Arc::ptr_eq(&current.completion, &observer.completion))
        {
            retirements.remove(session_id);
        }
        drop(retirements);
        result
    }

    /// Retire this provisioner's own live exact attachment of `session_id`,
    /// either for a rebuild on another auth binding that follows at once
    /// ([`OwnLiveAttachment::Retire`], see
    /// [`MobProvisioner::retire_live_member_session_for_explicit_resume`]) or
    /// with no rebuild after it ([`OwnLiveAttachment::Release`], see
    /// [`MultiBackendProvisioner::release_live_member_session_without_rebuild`]).
    /// The retirement runs to its end in its own task, as the takeover of an
    /// attachment this provisioner does not own does: a caller past
    /// `deadline` is answered pending, and its retry finds the attachment
    /// retired.
    async fn retire_live_attachment_for_explicit_resume(
        &self,
        session_id: &SessionId,
        deadline: Instant,
        own_live: OwnLiveAttachment,
    ) -> Result<bool, MobError> {
        let pending = || MobError::LifecycleOperationPending {
            intent: format!("explicit_resume_attachment_retirement:{session_id}"),
        };
        if Instant::now() >= deadline {
            return Err(pending());
        }
        let backend = self.clone();
        let task_session_id = session_id.clone();
        // The retirement runs to its end past the caller's deadline: it
        // holds a work guard from here to its end.
        let work_guard = self
            .work_guards
            .take("explicit_resume_live_attachment_retirement");
        let retirement = tokio::spawn(work_guard.settled_after(async move {
            backend
                .retire_exact_attachment_for_explicit_resume_owned(&task_session_id, own_live)
                .await
        }));
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(pending)?;
        tokio::time::timeout(remaining, retirement)
            .await
            .map_err(|_| pending())?
            .map_err(|error| {
                MobError::Internal(format!(
                    "the explicit-resume retirement of '{session_id}' ended without a result: {error}"
                ))
            })?
    }

    /// Release the member's session binding at the end of a resumed-provision
    /// rollback, as the caller's typed rollback origin requires: a seated
    /// member (revival or rebuild) keeps a coordinator-owned binding for its
    /// next revival, while a member a failed spawn removed from the roster
    /// leaves no binding behind and its coordinator's operation is settled.
    fn release_session_binding_for_resumed_rollback(
        &self,
        session_id: &SessionId,
        observed: Option<super::ops_adapter::SessionOpsBindingWitness>,
        rollback_origin: RollbackOrigin,
        operation_id: Option<&OperationId>,
    ) -> Result<(), MobError> {
        match rollback_origin {
            RollbackOrigin::RevivalOrRebuild => {
                Self::log_explicit_resume_binding_release(
                    session_id,
                    &self
                        .ops_adapter
                        .release_session_binding_for_explicit_resume(session_id, observed)?,
                );
            }
            RollbackOrigin::SpawnRollback => {
                let released = self.ops_adapter.clear_session_binding_for_spawn_rollback(
                    session_id,
                    observed,
                    operation_id,
                )?;
                if let super::ops_adapter::SpawnRollbackSessionBindingRelease::ClearedParentOwner {
                    owner_bridge_session_id,
                    settlement,
                } = &released
                {
                    tracing::info!(
                        member_session_id = %session_id,
                        owner_bridge_session_id = %owner_bridge_session_id,
                        settlement = ?settlement,
                        "resumed spawn rollback released the coordinator-owned operation binding of a member that left the roster"
                    );
                }
            }
        }
        Ok(())
    }

    fn log_explicit_resume_binding_release(
        session_id: &SessionId,
        release: &super::ops_adapter::ExplicitResumeSessionBindingRelease,
    ) {
        if let super::ops_adapter::ExplicitResumeSessionBindingRelease::RetainedParentOwner {
            owner_bridge_session_id,
        } = release
        {
            tracing::debug!(
                member_session_id = %session_id,
                owner_bridge_session_id = %owner_bridge_session_id,
                "attachment retirement kept the coordinator-owned operation binding of a parent-owned member"
            );
        }
    }

    async fn retire_exact_attachment_for_explicit_resume_owned(
        &self,
        session_id: &SessionId,
        own_live: OwnLiveAttachment,
    ) -> Result<bool, MobError> {
        let Some(adapter) = self.runtime_adapter.as_ref() else {
            // Runtime-less session services retain their existing live actor;
            // there is no attachment-local sidecar to replace.
            return Ok(false);
        };
        loop {
            let boundary =
                RuntimeTurnFinalizationBoundaryLease::acquire(&self.session_service, session_id)
                    .await?;
            let witness = adapter
                .current_executor_attachment_witness(session_id)
                .await;
            // B stabilizes the actor/attachment incarnation while the sidecar is
            // sampled. Do not retain R while acquiring M below.
            let observed_sidecar = self.runtime_sessions.read().await.get(session_id).cloned();
            if let (Some(witness), Some(sidecar)) = (&witness, &observed_sidecar)
                && sidecar.witness() == witness
            {
                if !sidecar.attachment_is_active(witness) || sidecar.cleanup_scheduled() {
                    return Err(MobError::Internal(format!(
                        "explicit resume found its exact attachment sidecar for '{session_id}' but that sidecar is not active and reusable"
                    )));
                }
                let exact_actor_live = sidecar
                    .actor_witness()
                    .is_some_and(|witness| witness.is_live())
                    && self
                        .session_service
                        .live_session_actor_registered(session_id)
                        .await?;
                if exact_actor_live && own_live == OwnLiveAttachment::Keep {
                    return Ok(false);
                }
            }
            let observed_ops_binding = self.ops_adapter.capture_session_binding_witness(session_id);

            let Some(witness) = witness else {
                // A registration that needs a durability reload is left to
                // that reload, which discards it and publishes the cold
                // successor. Its exact unregister refuses until that repair,
                // so releasing it here would fail the whole Resume, and the
                // member starts no run on it meanwhile. Nothing is discarded
                // or rebuilt for it here.
                if adapter
                    .durability_reload_required(session_id)
                    .await
                    .is_some()
                {
                    return Ok(false);
                }
                // Captured under B: the exact registration any discarded
                // unattached actor was built against. Discarding the actor
                // alone leaves that registration's materialization claim
                // occupied (`RetainedActor`, or a stranded `Aborting`), and the
                // unique prepare below would refuse it as "another owner"
                // (#1251). Mirror the reoccupation rule of stale live-session
                // discard: release that exact registration to terminal before
                // the rebuild. A clean ownerless registration is kept.
                let registration = adapter
                    .current_session_registration_witness(session_id)
                    .await;
                let discard_result = self
                    .session_service
                    .discard_live_session_under_runtime_turn_boundary(session_id)
                    .await;
                // The retained provisional cleanup handle reacquires B.
                drop(boundary);
                return match discard_result {
                    Ok(()) | Err(SessionError::NotFound { .. }) => {
                        if let Some(registration) = registration
                            && !adapter
                                .registration_is_current_without_runtime_owner(&registration)
                                .await
                        {
                            let released = match own_live.requeue_for_rebuild() {
                                None => {
                                    adapter
                                        .unregister_session_registration_until_terminal_if_current(
                                            &registration,
                                        )
                                        .await
                                }
                                Some(queued_inputs) => {
                                    adapter
                                        .unregister_session_registration_until_terminal_with_queued_inputs_if_current(
                                            &registration,
                                            queued_inputs,
                                        )
                                        .await
                                }
                            };
                            released.map_err(|error| {
                                MobError::Internal(format!(
                                    "explicit resume could not release the unattached runtime registration for '{session_id}': {error}"
                                ))
                            })?;
                        }
                        self.remove_runtime_session_state(session_id, observed_sidecar.as_ref())
                            .await;
                        Self::log_explicit_resume_binding_release(
                            session_id,
                            &self
                                .ops_adapter
                                .release_session_binding_for_explicit_resume(
                                    session_id,
                                    observed_ops_binding,
                                )?,
                        );
                        Ok(true)
                    }
                    Err(error) => Err(error.into()),
                };
            };
            let retirement = adapter
            .prepare_executor_attachment_retirement_under_runtime_turn_boundary(&witness)
            .await
            .map_err(|error| {
                MobError::Internal(format!(
                    "failed to prepare exact explicit-resume takeover for '{session_id}': {error}"
                ))
            })?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "exact attachment for '{session_id}' changed before explicit-resume takeover"
                ))
            })?;

            // The retirement lease retains exact M. Release B before the
            // process-owned teardown reacquires B for post-stop cleanup.
            drop(boundary);
            let committed = match own_live.requeue_for_rebuild() {
                None => retirement.commit(),
                Some(queued_inputs) => retirement.commit_with_queued_inputs(queued_inputs),
            };
            let retired = committed
            .map_err(|error| {
                MobError::Internal(format!(
                    "failed to start exact explicit-resume takeover for '{session_id}': {error}"
                ))
            })?
            .wait()
            .await
            .map_err(|error| {
                MobError::Internal(format!(
                    "failed to complete exact explicit-resume takeover for '{session_id}': {error}"
                ))
            })?;
            if !retired {
                return Err(MobError::Internal(format!(
                    "exact attachment for '{session_id}' changed during explicit-resume takeover"
                )));
            }

            self.remove_runtime_session_state(session_id, observed_sidecar.as_ref())
                .await;
            Self::log_explicit_resume_binding_release(
                session_id,
                &self
                    .ops_adapter
                    .release_session_binding_for_explicit_resume(
                        session_id,
                        observed_ops_binding,
                    )?,
            );
            match adapter
                .current_executor_attachment_witness(session_id)
                .await
            {
                None => return Ok(true),
                Some(current) if current == witness => {
                    return Err(MobError::Internal(format!(
                        "explicit-resume retirement for '{session_id}' reported success while its exact attachment remained current"
                    )));
                }
                Some(_) => continue,
            }
        }
    }

    /// Converge one retained exact resume attachment for a compensation retry.
    ///
    /// A retained effect is recorded precisely when the owned retirement did
    /// NOT settle, so the machine may already be inside its exact unregister
    /// saga — and Draining hides the serving projection. Requiring a current
    /// serving witness there made every retry fail closed even with no
    /// successor, so this classifies first and then runs the ordinary
    /// before-receipt cleanup, JOINS the exact in-flight retirement, or
    /// refuses. No operation id is invented, no SessionId-blind discard is
    /// performed, and a successor is never removed.
    async fn converge_retained_resume_attachment(
        &self,
        session_id: &SessionId,
        restore_retired: bool,
        expected_state: &Arc<RuntimeSessionState>,
    ) -> Result<(), MobError> {
        let adapter = self.runtime_adapter.as_ref().ok_or_else(|| {
            MobError::Internal(format!(
                "retained resume compensation for '{session_id}' requires runtime authority"
            ))
        })?;
        if !adapter.owns_executor_attachment_witness(expected_state.witness()) {
            return Err(MobError::Internal(format!(
                "retained resume compensation for '{session_id}' has a foreign runtime witness"
            )));
        }
        let sidecar = self.runtime_sessions.read().await.get(session_id).cloned();
        match sidecar {
            Some(current) if !same_runtime_attachment(&current, expected_state) => {
                return Err(MobError::Internal(format!(
                    "retained resume compensation for '{session_id}' found a successor sidecar"
                )));
            }
            None if !expected_state.actor_cleanup_completed() => {
                return Err(MobError::Internal(format!(
                    "retained resume compensation for '{session_id}' has no exact sidecar or owner cleanup receipt"
                )));
            }
            Some(_) | None => {}
        }
        let registration = adapter
            .current_session_registration_witness(session_id)
            .await;
        if let Some(registration) = registration.as_ref()
            && !adapter
                .executor_attachment_cleanup_is_current_for_registration(
                    expected_state.witness(),
                    registration,
                )
                .await
        {
            return Err(MobError::Internal(format!(
                "retained resume compensation for '{session_id}' found a replacement registration"
            )));
        }
        let current = adapter
            .current_executor_attachment_witness(session_id)
            .await;
        let convergence = classify_retained_attachment_convergence(
            current.as_ref(),
            expected_state.witness(),
            registration.is_some(),
        );
        match convergence {
            RetainedAttachmentConvergence::ServingExact => {
                let boundary = RuntimeTurnFinalizationBoundaryLease::acquire(
                    &self.session_service,
                    session_id,
                )
                .await?;
                boundary.require_session(session_id)?;
                let operation_guard = expected_state.operation_guard().await;
                let current = adapter
                    .current_executor_attachment_witness(session_id)
                    .await;
                let exact_sidecar = self
                    .runtime_sessions
                    .read()
                    .await
                    .get(session_id)
                    .is_some_and(|current| same_runtime_attachment(current, expected_state));
                if current.as_ref() != Some(expected_state.witness()) || !exact_sidecar {
                    return Err(MobError::Internal(format!(
                        "retained resume compensation for '{session_id}' lost its exact serving attachment under the boundary"
                    )));
                }
                expected_state.mark_cleanup_scheduled();
                expected_state.clear_queued_turns().await;
                drop(operation_guard);
                if restore_retired {
                    match self
                        .session_service
                        .archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(
                            session_id,
                        )
                        .await
                    {
                        Ok(()) | Err(SessionError::NotFound { .. }) => {}
                        Err(error) => return Err(MobError::SessionError(error)),
                    }
                    let restored = self
                        .session_service
                        .observe_session_resume_authority(session_id)
                        .await
                        .map_err(MobError::SessionError)?;
                    if !matches!(
                        restored.lifecycle(),
                        super::session_service::SessionResumeLifecycle::Archived {
                            runtime_state: Some(meerkat_runtime::RuntimeState::Retired),
                            ..
                        }
                    ) {
                        return Err(MobError::Internal(format!(
                            "retained resume compensation for '{session_id}' did not restore Archived+Retired authority"
                        )));
                    }
                }
                let retirement = adapter
                    .prepare_executor_attachment_retirement_under_runtime_turn_boundary(
                        expected_state.witness(),
                    )
                    .await
                    .map_err(|error| MobError::Internal(error.to_string()))?;
                // The executor loop itself may need B to hand off. Retaining
                // B while awaiting unregister deadlocks even if actor cleanup
                // was already performed under that boundary.
                drop(boundary);
                let retired = match retirement {
                    Some(retirement) => retirement.commit()
                        .map_err(|error| MobError::Internal(error.to_string()))?
                        .wait().await,
                    None => adapter.unregister_executor_attachment_if_current(expected_state.witness()).await,
                }
                .map_err(|error| MobError::Internal(format!(
                    "retained resume compensation for '{session_id}' left retirement pending: {error}"
                )))?;
                if !retired {
                    self.finish_retained_resume_durable_convergence(
                        session_id,
                        false,
                        expected_state,
                    )
                    .await?;
                }
                Ok(())
            }
            RetainedAttachmentConvergence::JoinInFlightRetirement => {
                expected_state.mark_cleanup_scheduled();
                expected_state.clear_queued_turns().await;
                // B is deliberately NOT held here: the machine-owned saga's
                // post-stop cleanup reacquires that boundary.
                match adapter
                    .unregister_executor_attachment_if_current(expected_state.witness())
                    .await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        if !expected_state.actor_cleanup_completed() {
                            return Err(MobError::Internal(format!(
                                "retained resume compensation for '{session_id}' could not join its exact in-progress retirement"
                            )));
                        }
                    }
                    Err(error) => {
                        return Err(MobError::Internal(format!(
                            "retained resume compensation for '{session_id}' left exact in-progress retirement uncertain: {error}"
                        )));
                    }
                }
                self.finish_retained_resume_durable_convergence(
                    session_id,
                    restore_retired,
                    expected_state,
                )
                .await
            }
            RetainedAttachmentConvergence::AlreadyRetired => {
                expected_state.mark_cleanup_scheduled();
                expected_state.clear_queued_turns().await;
                self.finish_retained_resume_durable_convergence(
                    session_id,
                    restore_retired,
                    expected_state,
                )
                .await
            }
            RetainedAttachmentConvergence::SupersededByNewerAttachment => {
                Err(MobError::Internal(format!(
                    "retained resume compensation for '{session_id}' found a successor attachment; the retained custody refuses rather than retire it"
                )))
            }
        }
    }

    /// Durable half of a retained resume compensation whose exact runtime
    /// attachment is already gone or was just joined to completion.
    ///
    /// Restore Archived+Retired for a revived attempt only after revalidating
    /// the retired predecessor under the service boundary.
    async fn finish_retained_resume_durable_convergence(
        &self,
        session_id: &SessionId,
        restore_retired: bool,
        expected_state: &Arc<RuntimeSessionState>,
    ) -> Result<(), MobError> {
        let boundary =
            RuntimeTurnFinalizationBoundaryLease::acquire(&self.session_service, session_id)
                .await?;
        boundary.require_session(session_id)?;
        let adapter = self.runtime_adapter.as_ref().ok_or_else(|| {
            MobError::Internal(format!(
                "retained resume compensation for '{session_id}' lost runtime authority"
            ))
        })?;
        // The join deliberately released B. Validate again under B before
        // any durable write: a successor may have published in that interval.
        if !adapter.owns_executor_attachment_witness(expected_state.witness())
            || !expected_state.actor_cleanup_completed()
            || adapter
                .current_session_registration_witness(session_id)
                .await
                .is_some()
            || self
                .runtime_sessions
                .read()
                .await
                .get(session_id)
                .is_some_and(|current| !same_runtime_attachment(current, expected_state))
        {
            return Err(MobError::Internal(format!(
                "retained resume compensation for '{session_id}' cannot prove its retired predecessor without touching a successor"
            )));
        }
        match self.session_service.has_live_session(session_id).await {
            Ok(false) | Err(SessionError::NotFound { .. }) => {}
            Ok(true) => {
                return Err(MobError::Internal(format!(
                    "retained resume compensation for '{session_id}' found a successor actor"
                )));
            }
            Err(error) => return Err(MobError::SessionError(error)),
        }
        if restore_retired {
            match self
                .session_service
                .archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(session_id)
                .await
            {
                Ok(()) | Err(SessionError::NotFound { .. }) => {}
                Err(error) => {
                    return Err(MobError::Internal(format!(
                        "failed to restore revived session '{session_id}' to Archived+Retired: {error}"
                    )));
                }
            }
        }
        self.remove_runtime_session_state(session_id, Some(expected_state))
            .await;
        if restore_retired {
            let restored = self
                .session_service
                .observe_session_resume_authority(session_id)
                .await
                .map_err(MobError::SessionError)?;
            if !matches!(
                restored.lifecycle(),
                super::session_service::SessionResumeLifecycle::Archived {
                    runtime_state: Some(meerkat_runtime::RuntimeState::Retired),
                    ..
                }
            ) {
                return Err(MobError::Internal(format!(
                    "retained resume compensation did not restore exact Archived+Retired authority for '{session_id}'"
                )));
            }
        }
        drop(boundary);
        Ok(())
    }

    pub fn new(
        session_service: Arc<dyn MobSessionService>,
        runtime_adapter: Option<Arc<MeerkatMachine>>,
        workgraph_service: Option<meerkat::WorkGraphService>,
    ) -> Self {
        let runtime_sessions = Arc::new(RwLock::new(HashMap::new()));
        let ops_adapter = Arc::new(super::ops_adapter::MobOpsAdapter::new());
        let disposal = MemberSessionDisposalArc::with_runtime_sessions_and_ops_adapter(
            Arc::clone(&session_service),
            runtime_adapter.clone(),
            Arc::clone(&runtime_sessions),
            Arc::clone(&ops_adapter),
        );
        Self {
            session_service,
            runtime_adapter,
            workgraph_service,
            ops_adapter,
            runtime_sessions,
            explicit_resume_retirements: Arc::new(StdMutex::new(HashMap::new())),
            reload_registrations: Arc::new(Mutex::new(HashMap::new())),
            reload_materialization_claim: None,
            composition_signal_dispatcher: None,
            disposal,
            settlement_ledger: None,
            member_runtime_registration_hook: None,
            member_surface_gate_routes: Default::default(),
            durable_resume: None,
            member_session_authorities: Arc::default(),
            work_guards: super::work_guard::WorkGuardCounter::new(),
        }
    }

    /// Count this backend's detached owners, and its disposal arc's, into
    /// the mob actor's shared work guard.
    pub(super) fn with_work_guards(
        mut self,
        work_guards: super::work_guard::WorkGuardCounter,
    ) -> Self {
        self.disposal = self.disposal.with_work_guards(work_guards.clone());
        self.work_guards = work_guards;
        self
    }

    /// Whether this backend still holds an operation binding for `session_id`.
    #[cfg(test)]
    pub(super) fn has_session_ops_binding_for_test(&self, session_id: &SessionId) -> bool {
        self.ops_adapter.has_session_binding_for_test(session_id)
    }

    pub fn with_member_runtime_registration_hook(
        mut self,
        hook: Arc<dyn super::MemberRuntimeRegistrationHook>,
    ) -> Self {
        self.member_runtime_registration_hook = Some(hook);
        self
    }

    pub fn with_durable_resume_gate(mut self, gate: Arc<dyn super::DurableResumeGate>) -> Self {
        self.durable_resume = Some(super::durable_resume::DurableResumeBinding::new(gate));
        self
    }

    /// The resume gate bind `req` owes its member: one for a durable worker
    /// when the mob has a gate and a runtime that can resume runs, none
    /// otherwise.
    fn durable_resume_bind(
        &self,
        req: &ProvisionMemberRequest,
    ) -> Result<Option<super::durable_resume::PendingDurableResumeBind>, MobError> {
        match (self.durable_resume.as_ref(), self.runtime_adapter.as_ref()) {
            (Some(binding), Some(machine)) => {
                binding.pending_bind(machine, &req.continuity_intent, &req.create_session)
            }
            _ => Ok(None),
        }
    }

    fn registration_composition(&self) -> super::registration_hook::MemberRegistrationComposition {
        self.runtime_adapter
            .as_ref()
            .zip(self.member_runtime_registration_hook.as_ref())
            .map(|(machine, hook)| {
                (
                    Arc::clone(machine),
                    Arc::clone(hook),
                    self.member_surface_gate_routes.clone(),
                )
            })
    }

    /// A cheap clone of this backend scoped to ONE provisioning attempt's
    /// settlement ledger. Every owner task that attempt spawns writes its
    /// exact cleanup outcome into the ledger, including after the observing
    /// caller has gone away.
    fn scoped_to_settlement_ledger(&self, ledger: Arc<ProvisionSettlementLedger>) -> Self {
        let mut scoped = self.clone();
        scoped.settlement_ledger = Some(ledger);
        scoped
    }

    /// Share the session-operation binding authority with the actor's
    /// pre-retire runtime quiesce path. Capability plumbing only, never
    /// lifecycle truth.
    pub(super) fn session_ops_adapter(&self) -> Arc<super::ops_adapter::MobOpsAdapter> {
        Arc::clone(&self.ops_adapter)
    }

    #[cfg(test)]
    pub(super) async fn dispose_inline_for_recovery_test(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        let deadline = Instant::now() + MEMBER_RETIRE_TOTAL_TIMEOUT;
        let quiescent = self
            .disposal
            .acquire_quiescent_runtime_turn_finalization_boundary(session_id, deadline)
            .await?;
        self.disposal
            .archive_with_authority_then_unregister_under_boundary(
                session_id,
                deadline,
                quiescent.boundary,
                quiescent.recovered_ops_rebind,
            )
            .await
            .map(|_| ())
    }

    #[cfg(test)]
    pub(super) fn arm_recovered_ops_after_hook_test_gate(
        &self,
        session_id: SessionId,
    ) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        self.disposal
            .arm_recovered_ops_after_hook_test_gate(session_id)
    }

    #[cfg(test)]
    pub(super) fn ops_binding_present_for_test(&self, session_id: &SessionId) -> bool {
        self.ops_adapter.has_session_binding_for_test(session_id)
    }

    #[cfg(test)]
    pub(super) fn ops_binding_registry_for_test(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn OpsLifecycleRegistry>> {
        self.ops_adapter.binding_registry_for_test(session_id)
    }

    #[cfg(test)]
    pub(super) fn ops_binding_operation_id_for_test(
        &self,
        session_id: &SessionId,
    ) -> Option<meerkat_core::ops_lifecycle::OperationId> {
        self.ops_adapter.reload_operation_id_for_test(session_id)
    }

    fn require_session(
        member_ref: &MemberRef,
        operation: &'static str,
    ) -> Result<SessionId, MobError> {
        member_ref.bridge_session_id().cloned().ok_or_else(|| {
            MobError::Internal(format!(
                "session-backed provisioner cannot {operation} member without session bridge: {member_ref:?}"
            ))
        })
    }

    /// Dispose a session-backed member's session under `deadline`, then
    /// project its retirement into its owner operation binding. A member
    /// whose retirement is archive-only may hold no such binding here (see
    /// [`MobProvisioner::retire_member_archive_only`]), so its projection
    /// runs only when one is bound.
    async fn retire_session_member_until(
        &self,
        member_ref: &MemberRef,
        deadline: Instant,
        archive_only: bool,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError> {
        tracing::debug!(
            member_ref = ?member_ref,
            archive_only,
            "SessionBackend::retire_member start"
        );
        let session_id = Self::require_session(member_ref, "retire")?;
        let disposal = match self.disposal.dispose_until(&session_id, deadline).await {
            Ok(disposal) => disposal,
            Err(error) => {
                return Err(MemberSessionDisposalArc::map_runtime_retirement_error(
                    &session_id,
                    error,
                ));
            }
        };
        if !matches!(
            disposal,
            MemberSessionDisposalVerdict::ArchivedWithRecoveredOpsRetired
        ) {
            if archive_only {
                self.ops_adapter
                    .mark_member_retired_if_bound(member_ref)
                    .await?;
            } else {
                self.ops_adapter
                    .mark_member_retired_after_disposal(member_ref, disposal)
                    .await?;
            }
        }
        Ok(match disposal {
            MemberSessionDisposalVerdict::Archived
            | MemberSessionDisposalVerdict::ArchivedWithRecoveredOpsRetired
            | MemberSessionDisposalVerdict::AlreadyArchived => {
                crate::machines::mob_machine::MemberSessionDisposal::Archived
            }
            MemberSessionDisposalVerdict::RuntimeReleasedOnlyHostOwned => {
                crate::machines::mob_machine::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned
            }
        })
    }

    fn trusted_peer_spec(
        fallback_name: &str,
        fallback_peer_id: &str,
    ) -> Result<TrustedPeerDescriptor, MobError> {
        let pubkey =
            meerkat_comms::PubKey::from_pubkey_string(fallback_peer_id).map_err(|err| {
                MobError::WiringError(format!(
                    "invalid peer spec for '{fallback_name}': ed25519 public key required: {err}"
                ))
            })?;
        let derived_peer_id = pubkey.to_peer_id().to_string();
        TrustedPeerDescriptor::unsigned_with_pubkey(
            fallback_name,
            derived_peer_id,
            *pubkey.as_bytes(),
            format!("inproc://{fallback_name}"),
        )
        .map_err(|error| MobError::WiringError(format!("invalid peer spec: {error}")))
    }

    pub(super) fn trusted_peer_spec_from_runtime(
        fallback_name: &str,
        runtime: &dyn CoreCommsRuntime,
    ) -> Result<Option<TrustedPeerDescriptor>, MobError> {
        trusted_peer_spec_from_runtime(fallback_name, runtime)
    }

    async fn runtime_session_state(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<Arc<RuntimeSessionState>>, MobError> {
        let Some(adapter) = self.runtime_adapter.as_ref() else {
            return Ok(None);
        };
        // The same typed fact the registration reload reads (#1248): only a
        // committed attachment serves; every other state refuses typed.
        let witness = match adapter.session_attachment_state(session_id).await {
            meerkat_runtime::RuntimeSessionAttachmentState::Attached(witness)
            | meerkat_runtime::RuntimeSessionAttachmentState::ReloadRequired {
                attachment: Some(witness),
                ..
            } => witness,
            meerkat_runtime::RuntimeSessionAttachmentState::Unregistered => {
                return Err(MobError::MemberRuntimeDetached {
                    session_id: session_id.clone(),
                    detachment: crate::MemberRuntimeDetachment::Unregistered,
                });
            }
            meerkat_runtime::RuntimeSessionAttachmentState::ReloadRequired {
                attachment: None,
                ..
            } => {
                return Err(MobError::MemberRuntimeDetached {
                    session_id: session_id.clone(),
                    detachment: crate::MemberRuntimeDetachment::ReloadRequired,
                });
            }
            meerkat_runtime::RuntimeSessionAttachmentState::Detached { unregister, .. } => {
                return Err(MobError::MemberRuntimeDetached {
                    session_id: session_id.clone(),
                    detachment: member_runtime_detachment(&unregister),
                });
            }
        };
        if let Some(existing) = self.runtime_sessions.read().await.get(session_id).cloned()
            && existing.attachment_is_active(&witness)
        {
            return Ok(Some(existing));
        }
        Err(MobError::Internal(format!(
            "session '{session_id}' has a committed runtime attachment without its exact mob sidecar; explicit resume is required"
        )))
    }

    #[cfg(test)]
    pub(super) async fn has_runtime_session_sidecar_for_test(
        &self,
        session_id: &SessionId,
    ) -> bool {
        self.runtime_sessions.read().await.contains_key(session_id)
    }

    async fn capture_runtime_session_state(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<RuntimeSessionState>> {
        self.runtime_sessions.read().await.get(session_id).cloned()
    }

    /// Release a detached registration (durability-ready, no committed
    /// executor attachment) so the member can be re-attached (#1248).
    ///
    /// A runtime-loop teardown (for example the execution-start bound) begins
    /// the machine-owned unregister and its watcher observes the result once:
    /// a failed saga is retained with generated `Draining` truth as
    /// [`meerkat_runtime::RuntimeDetachedUnregister::Failed`], and nothing
    /// retries it. This reload is the explicit resume that fact asks for: it
    /// starts or joins the exact registration's unregister coordinator (an
    /// explicit caller supersedes a retained failure) and awaits that
    /// coordinator's typed result. No timer or retry loop drives the
    /// teardown; the actor's reload deadline bounds only caller observation.
    /// Once the exact registration is gone, the explicit-resume discard
    /// retires any live materialization and sidecar left behind, and the
    /// actor revives the same session.
    async fn release_detached_runtime_registration(
        &self,
        adapter: &Arc<MeerkatMachine>,
        session_id: &SessionId,
        registration: meerkat_runtime::RuntimeSessionRegistrationWitness,
        unregister: &meerkat_runtime::RuntimeDetachedUnregister,
        deadline: Instant,
    ) -> Result<MemberRegistrationReload, MobError> {
        if deadline.saturating_duration_since(Instant::now()).is_zero() {
            return Err(MobError::MemberReloadTimedOut {
                session_id: session_id.clone(),
                stage: "detached_registration_unregister",
            });
        }
        tracing::warn!(
            session_id = %session_id,
            unregister = ?unregister,
            "member reload found a detached runtime registration; completing its unregister and re-attaching the session"
        );
        let admission = adapter
            .observe_unregister_session_registration_if_current(&registration)
            .await
            .map_err(|error| MobError::MemberReloadRefused {
                session_id: session_id.clone(),
                reason: format!("detached registration unregister could not be admitted: {error}"),
            })?;
        match admission {
            meerkat_runtime::RuntimeSessionUnregisterAdmission::Completed
            | meerkat_runtime::RuntimeSessionUnregisterAdmission::NotCurrent => {}
            meerkat_runtime::RuntimeSessionUnregisterAdmission::Pending(mut observer) => {
                observer.wait_for_result().await.map_err(|error| {
                    MobError::MemberReloadRefused {
                        session_id: session_id.clone(),
                        reason: format!(
                            "detached registration unregister failed and stays retained for the next reload: {error}"
                        ),
                    }
                })?;
            }
        }
        match adapter.session_attachment_state(session_id).await {
            meerkat_runtime::RuntimeSessionAttachmentState::Unregistered => {}
            meerkat_runtime::RuntimeSessionAttachmentState::Detached {
                registration: current,
                ..
            } if current == registration => {
                return Err(MobError::Internal(format!(
                    "unregister of the detached registration for '{session_id}' settled while that exact registration remained current"
                )));
            }
            // Another owner registered the session while the predecessor was
            // released. Never take over a successor.
            _ => return Ok(MemberRegistrationReload::NotCurrent),
        }
        self.retire_exact_attachment_for_explicit_resume(session_id, deadline, None)
            .await?;
        Ok(MemberRegistrationReload::Reattach)
    }

    async fn remove_reload_custody(
        &self,
        session_id: &SessionId,
        expected: &Arc<Mutex<ReloadRegistrationCustody>>,
    ) {
        let mut retained = self.reload_registrations.lock().await;
        if retained
            .get(session_id)
            .is_some_and(|current| Arc::ptr_eq(current, expected))
        {
            retained.remove(session_id);
        }
    }

    /// Record a typed pre-effect preparation refusal on this attempt's
    /// settlement ledger, so a failed attempt that created nothing settles as
    /// proven [`ProvisionEffectSettlement::NoEffect`] instead of `Unproven`
    /// (#1251).
    fn record_pre_effect_prepare_rejection(&self, error: &meerkat_runtime::RuntimeBindingsError) {
        if let Some(refusal) = PreEffectRefusal::from_bindings_error(error)
            && let Some(ledger) = self.settlement_ledger.as_ref()
        {
            ledger.record_rejected_before_effect(refusal);
        }
    }

    async fn prepare_member_materialization(
        &self,
        adapter: &Arc<MeerkatMachine>,
        session_id: SessionId,
        mode: meerkat_runtime::LocalSessionMaterializationMode,
    ) -> Result<PreparedSessionMaterialization, meerkat_runtime::RuntimeBindingsError> {
        let prepared = match self.reload_materialization_claim.as_ref() {
            Some(slot) => slot.lock().await.take().ok_or_else(|| {
                meerkat_runtime::RuntimeBindingsError::PrepareFailed(
                    session_id,
                    "reload materialization claim was already consumed".to_string(),
                )
            }),
            None => {
                adapter
                    .prepare_local_session_materialization_with_mode(session_id, mode)
                    .await
            }
        }?;
        if let Some(dispatcher) = self.composition_signal_dispatcher.as_ref() {
            prepared
                .install_composition_signal_dispatcher(Arc::clone(dispatcher))
                .await
                .map_err(|error| {
                    meerkat_runtime::RuntimeBindingsError::PrepareFailed(
                        prepared.session_id().clone(),
                        error.to_string(),
                    )
                })?;
        }
        Ok(prepared)
    }

    async fn admit_direct_session_turn(
        &self,
        session_id: SessionId,
        req: StartTurnRequest,
        completion_tx: Option<super::handle::ExactTurnCompletionSender>,
        llm_identity_applied_tx: Option<super::handle::MemberTurnLlmIdentityAppliedSender>,
    ) -> Result<(), MobError> {
        let (admitted_tx, admitted_rx) = oneshot::channel();
        let service = Arc::clone(&self.session_service);
        let task_session_id = session_id.clone();
        let task = tokio::spawn(async move {
            service
                .start_turn_with_admission_notification(&task_session_id, req, admitted_tx)
                .await
        });
        if admitted_rx.await.is_err() {
            return match task.await {
                Ok(Err(error)) => Err(session_turn_error_to_mob_error(&session_id, error)),
                Ok(Ok(_)) => Err(MobError::Internal(
                    "standalone turn completed without its required admission acknowledgment"
                        .to_string(),
                )),
                Err(error) => Err(MobError::Internal(format!(
                    "standalone admission owner exited before acknowledgment: {error}"
                ))),
            };
        }
        if let Some(applied_tx) = llm_identity_applied_tx {
            let _ = applied_tx.send(Ok(None));
        }
        // The tail of an admitted direct turn: nothing of the actor holds
        // it between the turn's terminal and the completion's answer.
        let work_guard = self.work_guards.take("direct_session_turn_tail");
        tokio::spawn(work_guard.settled_after(async move {
            let terminal = match task.await {
                Ok(Ok(result)) => Ok(super::handle::ExactTurnCompletion {
                    session_id: session_id.clone(),
                    terminal: super::handle::ExactTurnTerminal::Runtime(
                        meerkat_runtime::completion::CompletionOutcome::Completed(Box::new(result)),
                    ),
                }),
                Ok(Err(error)) => Ok(super::handle::ExactTurnCompletion {
                    session_id: session_id.clone(),
                    terminal: super::handle::ExactTurnTerminal::DirectSessionError(error),
                }),
                Err(error) => Err(MobError::Internal(format!(
                    "standalone admitted-turn owner failed: {error}"
                ))),
            };
            if let Some(completion_tx) = completion_tx {
                let _ = completion_tx.send(terminal);
            } else if let Err(error) = terminal.and_then(super::handle::legacy_exact_turn_result) {
                tracing::warn!(%session_id, %error, "standalone admitted turn failed");
            }
        }));
        Ok(())
    }

    async fn remove_runtime_session_state(
        &self,
        session_id: &SessionId,
        expected: Option<&Arc<RuntimeSessionState>>,
    ) {
        self.disposal
            .remove_runtime_session_state(session_id, expected)
            .await;
    }

    fn archive_with_authority_then_unregister<'a>(
        &'a self,
        session_id: &'a SessionId,
    ) -> ArchiveDisposalFuture<'a> {
        self.disposal
            .archive_with_authority_then_unregister(session_id)
    }

    async fn execute_runtime_input(
        &self,
        session_id: &SessionId,
        input: Input,
        event_tx: Option<TurnEventTx>,
    ) -> Result<(), MobError> {
        let adapter = self.runtime_adapter.as_ref().ok_or_else(|| {
            MobError::Internal(format!(
                "runtime-backed turn requested without runtime adapter: {session_id}"
            ))
        })?;
        let state = self
            .runtime_session_state(session_id)
            .await?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "runtime-backed turn has no attachment state: {session_id}"
                ))
            })?;
        let requested_input_id = input.id().clone();
        let (queued_event_tx, deferred_delivery) =
            defer_turn_events_until_machine_completion(session_id, event_tx);
        let operation_guard = state.exact_operation_guard(adapter, session_id).await?;
        // The registration is request-scoped: cancellation at any later await
        // synchronously removes the exact attachment-local context.
        let mut queued_context =
            state.register_turn_context(requested_input_id.clone(), queued_event_tx, None)?;

        let (outcome, handle) = match adapter
            .accept_input_with_completion_for_attachment(state.witness(), input)
            .await
        {
            Ok(result) => result,
            Err(err) => {
                drop(queued_context);
                drop(operation_guard);
                if let Some(delivery) = deferred_delivery {
                    delivery.release(DeferredTurnEventOutcome::Failed);
                }
                return Err(MobError::Internal(err.to_string()));
            }
        };
        tracing::debug!(
            session_id = %session_id,
            input_id = %requested_input_id,
            has_handle = handle.is_some(),
            "SessionBackend::admit_runtime_input accepted input with completion"
        );
        // Only the caller that obtained fresh acceptance owns the post-commit
        // parent-session projection. In-flight and terminal dedup followers
        // may observe the same completion but must never enqueue it again.
        let owns_committed_parent_projection = outcome.is_accepted();
        // For in-flight dedup, runtime primitives are keyed by the existing
        // canonical input id, not the newly attempted one.
        let canonical_input_id = match &outcome {
            meerkat_runtime::AcceptOutcome::Accepted { input_id, .. } => input_id.clone(),
            meerkat_runtime::AcceptOutcome::Deduplicated { existing_id, .. } => existing_id.clone(),
            _ => requested_input_id.clone(),
        };

        if let Some(queued_context) = queued_context.as_mut()
            && canonical_input_id != requested_input_id
        {
            let _ = queued_context.rekey(canonical_input_id.clone());
        }
        drop(operation_guard);

        // Terminal dedup: input already processed — idempotent success
        let Some(handle) = handle else {
            if let Some(queued_context) = queued_context.as_mut() {
                queued_context.resolve_without_execution(None);
            }
            drop(queued_context);
            if let Some(delivery) = deferred_delivery {
                delivery.release(DeferredTurnEventOutcome::Succeeded);
            }
            return Ok(());
        };

        // The turn's outcome is its input's terminal, not a failed attempt
        // the runtime still retries.
        let (completion, input_terminal) =
            match wait_for_runtime_input_terminal(adapter, session_id, &canonical_input_id, handle)
                .await
            {
                Ok((outcome, input_terminal)) => (Ok(outcome), input_terminal),
                Err(error) => (Err(error), None),
            };
        drop(queued_context);
        let delivery_outcome = deferred_turn_outcome_from_completion(&completion);
        let committed_projection = enqueue_committed_parent_projection_after_runtime_completion(
            self.session_service.as_ref(),
            adapter.as_ref(),
            session_id,
            owns_committed_parent_projection,
            &completion,
        )
        .await;
        observe_committed_parent_projection_result(session_id, &committed_projection);
        let result = runtime_completion_to_mob_result(
            session_id,
            &canonical_input_id,
            completion,
            input_terminal.as_ref(),
        );
        if let Some(delivery) = deferred_delivery {
            delivery.release(delivery_outcome);
        }
        result
    }

    fn runtime_input_from_turn_request(req: &StartTurnRequest) -> Result<Input, MobError> {
        // The canonical `RuntimeTurnMetadata` carrier owns render metadata and
        // skill references; only handling/overlay retain a flat fallback on
        // `StartTurnRuntimeSemantics`.
        let mut turn_metadata = req.runtime.turn_metadata.clone().unwrap_or_default();
        turn_metadata.handling_mode = Some(
            turn_metadata
                .handling_mode
                .unwrap_or(req.runtime.handling_mode),
        );
        if turn_metadata.turn_tool_overlay.is_none() {
            turn_metadata.turn_tool_overlay = req.runtime.turn_tool_overlay.clone();
        }
        turn_metadata
            .system_prompts
            .extend(req.system_prompt.iter().cloned());
        let prompt = req.prompt.clone();
        let (idempotency_key, correlation_id) = match &req.runtime.input_identity {
            Some(identity) => {
                let correlation_id =
                    uuid::Uuid::parse_str(&identity.correlation_id).map_err(|_| {
                        MobError::Internal(
                            "runtime turn correlation identity is not a canonical UUID".to_string(),
                        )
                    })?;
                if correlation_id.is_nil() || correlation_id.to_string() != identity.correlation_id
                {
                    return Err(MobError::Internal(
                        "runtime turn correlation identity must be a canonical non-nil UUID"
                            .to_string(),
                    ));
                }
                (
                    Some(meerkat_runtime::identifiers::IdempotencyKey::new(
                        identity.idempotency_key.clone(),
                    )),
                    Some(meerkat_runtime::identifiers::CorrelationId::from_uuid(
                        correlation_id,
                    )),
                )
            }
            None => (None, None),
        };
        Ok(Input::Prompt(PromptInput {
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: meerkat_core::InputId::new(),
                timestamp: chrono::Utc::now(),
                source: InputOrigin::Operator,
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key,
                supersession_key: None,
                correlation_id,
                requester: req.runtime.requester.clone(),
            },
            content: prompt,
            typed_turn_appends: req.runtime.typed_turn_appends.clone(),
            // Runtime-backed members lower injected context through the
            // prompt input's typed slot so the runtime batch places the
            // InjectedContext-role appends before the user append — the
            // request field must not also reach the runner (one lowering
            // owner per mode).
            injected_context: req.injected_context.clone(),
            turn_metadata: Some(turn_metadata),
        }))
    }

    /// Admit `input` to `session_id` and answer the session's canonical
    /// admission of it: `None` only when the accept outcome names no input.
    async fn admit_runtime_input(
        &self,
        session_id: &SessionId,
        input: Input,
        event_tx: Option<TurnEventTx>,
        completion_tx: Option<super::handle::ExactTurnCompletionSender>,
        llm_identity_applied_tx: Option<super::handle::MemberTurnLlmIdentityAppliedSender>,
    ) -> Result<Option<super::handle::MemberInputAdmission>, MobError> {
        self.admit_runtime_input_with_replay_policy(
            session_id,
            input,
            event_tx,
            completion_tx,
            llm_identity_applied_tx,
            meerkat_runtime::accept::InputReplayPolicy::KeyOnly,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn admit_runtime_input_with_replay_policy(
        &self,
        session_id: &SessionId,
        input: Input,
        event_tx: Option<TurnEventTx>,
        completion_tx: Option<super::handle::ExactTurnCompletionSender>,
        llm_identity_applied_tx: Option<super::handle::MemberTurnLlmIdentityAppliedSender>,
        replay_policy: meerkat_runtime::accept::InputReplayPolicy,
        custody: Option<super::handle::GovernedInputCustody>,
    ) -> Result<Option<super::handle::MemberInputAdmission>, MobError> {
        let adapter = self.runtime_adapter.as_ref().ok_or_else(|| {
            MobError::Internal(format!(
                "runtime-backed turn requested without runtime adapter: {session_id}"
            ))
        })?;
        let state = self
            .runtime_session_state(session_id)
            .await?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "runtime-backed turn has no attachment state: {session_id}"
                ))
            })?;
        let requested_input_id = input.id().clone();
        // A live Steer is admitted into the active run rather than lowered to
        // a serialized executor primitive. The actor rejects Steer requests
        // carrying an LLM identity override before admission, so the tracked
        // identity acknowledgement for this lane is authoritatively
        // `Ok(None)` as soon as runtime admission succeeds. Keep the rest of
        // the queued context alive for event/completion delivery.
        let (queued_event_tx, deferred_delivery) =
            defer_turn_events_until_machine_completion(session_id, event_tx);

        // Every runtime-backed target awaits this same authoritative
        // admission. Terminal observation remains detached below; the member
        // lane already runs off the actor loop, including on WASM.
        {
            let resolves_llm_identity_at_admission =
                input.handling_mode() == Some(meerkat_core::types::HandlingMode::Steer);
            let operation_guard = state.exact_operation_guard(adapter, session_id).await?;
            let mut queued_context = state.register_turn_context(
                requested_input_id.clone(),
                queued_event_tx,
                llm_identity_applied_tx,
            )?;
            // A host's custody is handed to native admission here, which
            // alone settles it from this point.
            let accept_result =
                match custody.and_then(super::handle::GovernedInputCustody::into_native) {
                    Some(custody) => adapter
                        .accept_input_with_completion_for_attachment_and_replay_policy_with_custody(
                            state.witness(),
                            input,
                            replay_policy,
                            custody,
                        )
                        .await,
                    None => {
                        adapter
                            .accept_input_with_completion_for_attachment_and_replay_policy(
                                state.witness(),
                                input,
                                replay_policy,
                            )
                            .await
                    }
                };

            let (outcome, handle) = match accept_result {
                Ok(result) => result,
                Err(err) => {
                    drop(queued_context);
                    drop(operation_guard);
                    if let Some(delivery) = deferred_delivery {
                        delivery.release(DeferredTurnEventOutcome::Failed);
                    }
                    return Err(match err {
                        meerkat_runtime::RuntimeDriverError::InputIdempotencyConflict {
                            existing_id,
                        } => MobError::WorkInputIdempotencyConflict {
                            session_id: session_id.clone(),
                            input_id: existing_id,
                        },
                        // The native owner's admission verdict on this input
                        // stays typed.
                        error @ (meerkat_runtime::RuntimeDriverError::InputRefused { .. }
                        | meerkat_runtime::RuntimeDriverError::ControllerReadinessUnavailable {
                            ..
                        }
                        | meerkat_runtime::RuntimeDriverError::ValidationFailed { .. }
                        | meerkat_runtime::RuntimeDriverError::RetainedResumeRefused {
                            ..
                        }) => MobError::MemberInputRefused {
                            session_id: session_id.clone(),
                            error,
                        },
                        other => MobError::Internal(other.to_string()),
                    });
                }
            };
            let owns_committed_parent_projection = outcome.is_accepted();
            // The session's canonical admission, forwarded unchanged to a
            // governed caller.
            let admission = match &outcome {
                meerkat_runtime::AcceptOutcome::Accepted { input_id, .. } => {
                    Some(super::handle::MemberInputAdmission {
                        session_id: session_id.clone(),
                        input_id: input_id.clone(),
                        deduplicated: false,
                    })
                }
                meerkat_runtime::AcceptOutcome::Deduplicated { existing_id, .. } => {
                    Some(super::handle::MemberInputAdmission {
                        session_id: session_id.clone(),
                        input_id: existing_id.clone(),
                        deduplicated: true,
                    })
                }
                _ => None,
            };

            if let Some(queued_context) = queued_context.as_mut() {
                let canonical_input_id = match &outcome {
                    meerkat_runtime::AcceptOutcome::Accepted { input_id, .. } => Some(input_id),
                    meerkat_runtime::AcceptOutcome::Deduplicated { existing_id, .. } => {
                        Some(existing_id)
                    }
                    _ => None,
                };
                if let Some(input_id) = canonical_input_id
                    && input_id != &requested_input_id
                {
                    let _ = queued_context.rekey(input_id.clone());
                }
                if resolves_llm_identity_at_admission {
                    queued_context.resolve_llm_identity_at_admission(None);
                }
            }
            drop(operation_guard);

            let Some(handle) = handle else {
                if let Some(queued_context) = queued_context.as_mut() {
                    queued_context.resolve_without_execution(None);
                }
                drop(queued_context);
                if replay_policy == meerkat_runtime::accept::InputReplayPolicy::ExactPrompt {
                    if completion_tx.is_none() && deferred_delivery.is_none() {
                        return Ok(admission);
                    }
                    let input_id = match &outcome {
                        meerkat_runtime::AcceptOutcome::Accepted { input_id, .. } => input_id,
                        meerkat_runtime::AcceptOutcome::Deduplicated { existing_id, .. } => {
                            existing_id
                        }
                        _ => {
                            return Err(MobError::Internal(
                                "strict prompt ingress returned neither admission nor replay"
                                    .to_string(),
                            ));
                        }
                    };
                    let result = adapter
                        .input_terminal_completion(session_id, input_id)
                        .await
                        .map_err(|error| MobError::Internal(error.to_string()))
                        .and_then(|completion| {
                            completion.ok_or_else(|| MobError::WorkInputCompletionUnavailable {
                                session_id: session_id.clone(),
                                input_id: input_id.clone(),
                            })
                        });
                    // A replay of an input the next start ended as an expired
                    // requeue is answered from its committed terminal, typed,
                    // whatever its public completion reads.
                    let requeue_expired = !matches!(
                        &result,
                        Ok(meerkat_runtime::completion::CompletionOutcome::Completed(_)
                            | meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult)
                    ) && replayed_input_requeue_expired(adapter, session_id, input_id).await;
                    if let Some(delivery) = deferred_delivery {
                        let outcome = match &result {
                            Ok(completion) if !requeue_expired => {
                                deferred_turn_outcome_from_completion(&Ok(completion.clone()))
                            }
                            Ok(_) | Err(_) => DeferredTurnEventOutcome::Failed,
                        };
                        delivery.release(outcome);
                    }
                    if let Some(completion_tx) = completion_tx {
                        let completion = if requeue_expired {
                            Ok(super::handle::ExactTurnCompletion {
                                session_id: session_id.clone(),
                                terminal: super::handle::ExactTurnTerminal::RequeueExpired {
                                    input_id: input_id.clone(),
                                },
                            })
                        } else {
                            result.map(|terminal| super::handle::ExactTurnCompletion {
                                session_id: session_id.clone(),
                                terminal: super::handle::ExactTurnTerminal::Runtime(terminal),
                            })
                        };
                        let _ = completion_tx.send(completion);
                    }
                    return Ok(admission);
                }
                if let Some(delivery) = deferred_delivery {
                    delivery.release(DeferredTurnEventOutcome::Succeeded);
                }
                if let Some(completion_tx) = completion_tx {
                    let _ = completion_tx.send(Ok(super::handle::ExactTurnCompletion {
                        session_id: session_id.clone(),
                        terminal: super::handle::ExactTurnTerminal::Runtime(
                            meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult,
                        ),
                    }));
                }
                return Ok(admission);
            };

            let completion_session_id = session_id.clone();
            let completion_input_id = admission.as_ref().map_or_else(
                || requested_input_id.clone(),
                |admitted| admitted.input_id.clone(),
            );
            let completion_adapter = Arc::clone(adapter);
            let completion_session_service = Arc::clone(&self.session_service);
            // The tail of an admitted member turn (the committed projection
            // to the parent, the deferred events, the completion's answer):
            // nothing of the actor holds it after the admission.
            let work_guard = self.work_guards.take("member_turn_tail");
            tokio::spawn(work_guard.settled_after(async move {
                // The committed terminal comes with the outcome, so a typed
                // terminal (an expired requeue) is answered from it.
                let (completion, input_terminal) =
                    match handle.try_wait_with_terminal_outcome().await {
                        Ok(observation) => {
                            let (outcome, input_terminal) = observation.into_parts();
                            (Ok(outcome), input_terminal)
                        }
                        Err(error) => (Err(error), None),
                    };
                drop(queued_context);
                let delivery_outcome = deferred_turn_outcome_from_completion(&completion);
                let committed_projection =
                    enqueue_committed_parent_projection_after_runtime_completion(
                        completion_session_service.as_ref(),
                        completion_adapter.as_ref(),
                        &completion_session_id,
                        owns_committed_parent_projection,
                        &completion,
                    )
                    .await;
                let result = runtime_completion_to_exact_turn(
                    &completion_session_id,
                    &completion_input_id,
                    completion,
                    input_terminal.as_ref(),
                );
                observe_committed_parent_projection_result(
                    &completion_session_id,
                    &committed_projection,
                );
                if let Some(delivery) = deferred_delivery {
                    delivery.release(delivery_outcome);
                }
                if let Some(completion_tx) = completion_tx {
                    let _ = completion_tx.send(result);
                }
            }));

            Ok(admission)
        }
    }
}

/// Wait for an admitted input's terminal outcome.
///
/// The runtime resolves a completion waiter at an execution attempt that
/// fails while it still owes the input a run: it requeues the input and
/// retries it within its bounded attempts. That resolution carries no
/// committed input terminal, and the failed attempt is not the input's
/// outcome, since a later attempt may still deliver it. The input's terminal
/// receipt is the outcome, so the wait continues to it while the runtime
/// still works the input (see [`RETRIED_INPUT_PROGRESS_BOUND`]). When no run
/// answered the input (a terminal without a receipt), when the runtime no
/// longer holds it or its live registration, or when it is parked, the
/// failed attempt stays the last outcome observed.
///
/// The input's committed terminal comes with the outcome when the wait
/// observed it, so a caller answers a typed terminal (an expired requeue)
/// from it rather than from the outcome's reason text.
#[cfg(feature = "runtime-adapter")]
async fn wait_for_runtime_input_terminal(
    adapter: &MeerkatMachine,
    session_id: &SessionId,
    input_id: &InputId,
    handle: meerkat_runtime::completion::CompletionHandle,
) -> Result<
    (
        meerkat_runtime::completion::CompletionOutcome,
        Option<meerkat_runtime::InputTerminalOutcome>,
    ),
    meerkat_runtime::completion::CompletionWaitError,
> {
    use meerkat_runtime::terminal_status::{
        InputTerminalReceiptRead, InputTerminalReceiptWait, InteractionSelector,
    };
    let (attempt, input_terminal) = handle.try_wait_with_terminal_outcome().await?.into_parts();
    if input_terminal.is_some() {
        return Ok((attempt, input_terminal));
    }
    let read_input = || {
        adapter.input_terminal_receipt(session_id, InteractionSelector::InputId(input_id.clone()))
    };
    // The attempts the input had when the failed one resolved.
    let mut progress = RetriedInputProgress::default();
    if let Ok(Some(read)) = read_input().await
        && let InputTerminalReceiptRead::Pending {
            phase,
            attempt_count,
            ..
        } = read.report
    {
        progress.still_worked(phase, attempt_count, false);
    }
    loop {
        match tokio::time::timeout(
            RETRIED_INPUT_PROGRESS_BOUND,
            adapter.wait_input_terminal_receipt(session_id, input_id),
        )
        .await
        {
            Ok(Ok(Some(InputTerminalReceiptWait::Resolved(read)))) => {
                return Ok(match read.report {
                    InputTerminalReceiptRead::Finalized(receipt) => {
                        let terminal = receipt.terminal().clone();
                        (receipt.into_outcome(), Some(terminal))
                    }
                    _ => (attempt, None),
                });
            }
            Ok(Ok(_)) => return Ok((attempt, None)),
            Ok(Err(error)) => {
                return retried_input_read_failure(input_id, error).map(|outcome| (outcome, None));
            }
            Err(_elapsed) => match read_input().await {
                Ok(Some(read)) => match read.report {
                    InputTerminalReceiptRead::Pending {
                        phase,
                        attempt_count,
                        ..
                    } => {
                        let session_runs = adapter.current_run(session_id).await.is_some();
                        if !progress.still_worked(phase, attempt_count, session_runs) {
                            tracing::warn!(
                                session_id = %session_id,
                                input_id = %input_id,
                                phase = ?phase,
                                attempt_count,
                                "retried input's session made no progress within its bound; reporting its failed attempt"
                            );
                            return Ok((attempt, None));
                        }
                    }
                    InputTerminalReceiptRead::Finalized(receipt) => {
                        let terminal = receipt.terminal().clone();
                        return Ok((receipt.into_outcome(), Some(terminal)));
                    }
                    _ => return Ok((attempt, None)),
                },
                Ok(None) => return Ok((attempt, None)),
                Err(error) => {
                    return retried_input_read_failure(input_id, error)
                        .map(|outcome| (outcome, None));
                }
            },
        }
    }
}

/// A retried input's execution progress between two reads of a bounded
/// terminal wait (see [`RETRIED_INPUT_PROGRESS_BOUND`]).
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct RetriedInputProgress {
    attempt_count: Option<u32>,
}

#[cfg(feature = "runtime-adapter")]
impl RetriedInputProgress {
    /// Record a pending read of the input, and say whether its session is
    /// still making progress: a run holds the input now, it gained an
    /// execution attempt since the last read, or the session has a running
    /// turn (`session_runs`) that the input may be queued behind.
    fn still_worked(
        &mut self,
        phase: meerkat_runtime::InputLifecycleState,
        attempt_count: u32,
        session_runs: bool,
    ) -> bool {
        use meerkat_runtime::InputLifecycleState as Phase;
        let gained_attempt = self.attempt_count.is_some_and(|seen| attempt_count > seen);
        self.attempt_count = Some(attempt_count);
        gained_attempt
            || session_runs
            || matches!(
                phase,
                Phase::Staged | Phase::Applied | Phase::AppliedPendingConsumption
            )
    }
}

/// A retried input's terminal could not be read. On a governed scoped host
/// the runtime withholds a result this reader may not receive (its scoped
/// destination is no longer the session's current binding); only a
/// result-carrying terminal is withheld, so the turn completed, without its
/// payload.
#[cfg(feature = "runtime-adapter")]
fn retried_input_read_failure(
    input_id: &InputId,
    error: meerkat_runtime::RuntimeDriverError,
) -> Result<
    meerkat_runtime::completion::CompletionOutcome,
    meerkat_runtime::completion::CompletionWaitError,
> {
    match error {
        meerkat_runtime::RuntimeDriverError::ScopedResultWithheld { .. } => {
            Ok(meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult)
        }
        error => Err(
            meerkat_runtime::completion::CompletionWaitError::AuthorityUnavailable(format!(
                "the terminal receipt of retried input '{input_id}' is unavailable: {error}"
            )),
        ),
    }
}

/// The typed requeue answer of an admitted input's wait, if it has one: a
/// graceful stop kept the input durably queued for the next start
/// ([`CompletionWaitError::RequeuedAcrossStop`](meerkat_runtime::completion::CompletionWaitError::RequeuedAcrossStop)),
/// or the next start ended it as kept longer than its requeue bound (its
/// committed terminal abandoned with
/// [`InputAbandonReason::RequeueExpired`](meerkat_runtime::InputAbandonReason::RequeueExpired)).
/// Neither is ever completion plumbing or an abandoned reason string.
#[cfg(feature = "runtime-adapter")]
fn requeue_terminal(
    input_id: &InputId,
    completion: &Result<
        meerkat_runtime::completion::CompletionOutcome,
        meerkat_runtime::completion::CompletionWaitError,
    >,
    input_terminal: Option<&meerkat_runtime::InputTerminalOutcome>,
) -> Option<super::handle::ExactTurnTerminal> {
    if let Err(meerkat_runtime::completion::CompletionWaitError::RequeuedAcrossStop { .. }) =
        completion
    {
        return Some(super::handle::ExactTurnTerminal::RequeuedAcrossStop {
            input_id: input_id.clone(),
        });
    }
    match input_terminal {
        Some(meerkat_runtime::InputTerminalOutcome::Abandoned {
            reason: meerkat_runtime::InputAbandonReason::RequeueExpired,
        }) => Some(super::handle::ExactTurnTerminal::RequeueExpired {
            input_id: input_id.clone(),
        }),
        _ => None,
    }
}

/// Whether `input_id`'s committed terminal is an expired requeue: the next
/// start ended an input a graceful stop had kept queued, as kept longer than
/// its requeue bound. Read from the input's typed terminal, never from a
/// reason string. A read that fails or finds no terminal says no.
#[cfg(feature = "runtime-adapter")]
async fn replayed_input_requeue_expired(
    adapter: &MeerkatMachine,
    session_id: &SessionId,
    input_id: &InputId,
) -> bool {
    use meerkat_runtime::terminal_status::{InputTerminalReceiptRead, InteractionSelector};
    let Ok(Some(read)) = adapter
        .input_terminal_receipt(session_id, InteractionSelector::InputId(input_id.clone()))
        .await
    else {
        return false;
    };
    let terminal = match &read.report {
        InputTerminalReceiptRead::Finalized(receipt) => Some(receipt.terminal()),
        InputTerminalReceiptRead::TerminalWithoutReceipt { terminal, .. } => Some(terminal),
        InputTerminalReceiptRead::Pending { terminal, .. } => terminal.as_ref(),
        // A read shape this crate does not know reports no terminal.
        _ => None,
    };
    matches!(
        terminal,
        Some(meerkat_runtime::InputTerminalOutcome::Abandoned {
            reason: meerkat_runtime::InputAbandonReason::RequeueExpired,
        })
    )
}

#[cfg(feature = "runtime-adapter")]
fn runtime_completion_to_exact_turn(
    session_id: &SessionId,
    input_id: &InputId,
    completion: Result<
        meerkat_runtime::completion::CompletionOutcome,
        meerkat_runtime::completion::CompletionWaitError,
    >,
    input_terminal: Option<&meerkat_runtime::InputTerminalOutcome>,
) -> Result<super::handle::ExactTurnCompletion, MobError> {
    if let Some(terminal) = requeue_terminal(input_id, &completion, input_terminal) {
        return Ok(super::handle::ExactTurnCompletion {
            session_id: session_id.clone(),
            terminal,
        });
    }
    let outcome = completion.map_err(|error| {
        MobError::Internal(format!("runtime completion waiter failed: {error}"))
    })?;
    Ok(super::handle::ExactTurnCompletion {
        session_id: session_id.clone(),
        terminal: super::handle::ExactTurnTerminal::Runtime(outcome),
    })
}

#[cfg(feature = "runtime-adapter")]
fn runtime_completion_to_mob_result(
    session_id: &SessionId,
    input_id: &InputId,
    completion: Result<
        meerkat_runtime::completion::CompletionOutcome,
        meerkat_runtime::completion::CompletionWaitError,
    >,
    input_terminal: Option<&meerkat_runtime::InputTerminalOutcome>,
) -> Result<(), MobError> {
    runtime_completion_to_exact_turn(session_id, input_id, completion, input_terminal)
        .and_then(super::handle::legacy_exact_turn_result)
        .map(drop)
}

#[cfg(feature = "runtime-adapter")]
fn should_enqueue_committed_parent_projection(
    owns_committed_parent_projection: bool,
    completion: &Result<
        meerkat_runtime::completion::CompletionOutcome,
        meerkat_runtime::completion::CompletionWaitError,
    >,
) -> bool {
    owns_committed_parent_projection
        && deferred_turn_outcome_from_completion(completion) == DeferredTurnEventOutcome::Succeeded
}

#[cfg(feature = "runtime-adapter")]
async fn enqueue_committed_parent_projection_after_runtime_completion(
    session_service: &dyn MobSessionService,
    runtime_adapter: &meerkat_runtime::MeerkatMachine,
    session_id: &SessionId,
    owns_committed_parent_projection: bool,
    completion: &Result<
        meerkat_runtime::completion::CompletionOutcome,
        meerkat_runtime::completion::CompletionWaitError,
    >,
) -> Result<(), MobError> {
    if !should_enqueue_committed_parent_projection(owns_committed_parent_projection, completion) {
        return Ok(());
    }
    #[cfg(feature = "openai-live")]
    {
        return session_service
            .enqueue_committed_parent_session_boundary_after_runtime_turn(
                session_id,
                runtime_adapter,
            )
            .await
            .map(drop)
            .map_err(|error| session_turn_error_to_mob_error(session_id, error));
    }
    #[cfg(not(feature = "openai-live"))]
    {
        let _ = (session_service, runtime_adapter, session_id);
        Ok(())
    }
}

#[cfg(feature = "runtime-adapter")]
fn observe_committed_parent_projection_result(
    session_id: &SessionId,
    projection: &Result<(), MobError>,
) {
    if let Err(error) = projection {
        tracing::warn!(
            %session_id,
            %error,
            "committed Mob turn preserved while live-context continuity failed independently"
        );
    }
}

#[cfg(feature = "runtime-adapter")]
fn deferred_turn_outcome_from_completion(
    completion: &Result<
        meerkat_runtime::completion::CompletionOutcome,
        meerkat_runtime::completion::CompletionWaitError,
    >,
) -> DeferredTurnEventOutcome {
    match completion {
        Ok(meerkat_runtime::completion::CompletionOutcome::Completed(result))
            if result.extraction_error.is_some() =>
        {
            DeferredTurnEventOutcome::ExtractionFailed
        }
        Ok(
            meerkat_runtime::completion::CompletionOutcome::Completed(_)
            | meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult,
        ) => DeferredTurnEventOutcome::Succeeded,
        Ok(
            meerkat_runtime::completion::CompletionOutcome::CallbackPending { .. }
            | meerkat_runtime::completion::CompletionOutcome::CallbackBatchPending { .. },
        ) => DeferredTurnEventOutcome::CallbackPending,
        // An outcome-unknown answer is no success: its terminal event is an
        // interaction failure, which releases the deferred events as failed.
        Ok(
            meerkat_runtime::completion::CompletionOutcome::Cancelled
            | meerkat_runtime::completion::CompletionOutcome::Abandoned { .. }
            | meerkat_runtime::completion::CompletionOutcome::AbandonedWithError { .. }
            | meerkat_runtime::completion::CompletionOutcome::CompletedWithFinalizationFailure {
                ..
            }
            | meerkat_runtime::completion::CompletionOutcome::RuntimeTerminated { .. }
            | meerkat_runtime::completion::CompletionOutcome::OutcomeUnknown { .. },
        )
        | Err(_) => DeferredTurnEventOutcome::Failed,
    }
}

fn session_turn_error_to_mob_error(bridge_session_id: &SessionId, error: SessionError) -> MobError {
    super::handle::legacy_direct_session_error(bridge_session_id, error)
}

#[cfg(feature = "runtime-adapter")]
pub(super) struct RuntimeSessionState {
    // Exact machine-owned attachment identity for this sidecar.
    attachment_witness: RuntimeExecutorAttachmentWitness,
    // Exact service-owned actor incarnation bound to this attachment. `None`
    // exists only for the fail-closed synthetic-service test constructor.
    actor_witness: StdMutex<Option<meerkat_session::LiveSessionActorWitness>>,
    // Mechanical attachment-local plumbing phase. This is deliberately not a
    // lifecycle authority: MeerkatMachine remains the authority for whether
    // the executor exists and may serve.
    attachment_phase: std::sync::atomic::AtomicU8,
    // Serializes exact-witness validation, request-context registration, and
    // machine admission against attachment-local retirement.
    operation_gate: Arc<Mutex<()>>,
    // Transport-only request context keyed by canonical runtime input identity.
    // This owner is minted with, and never outlives or transfers away from,
    // this exact attachment. Replacement attachments receive a fresh owner;
    // retirement of A drops A's queued request contexts instead of exposing
    // them to B. It remains mechanical plumbing, never lifecycle truth.
    queued_turn_owner: Arc<RuntimeQueuedTurnOwner>,
}

#[cfg(feature = "runtime-adapter")]
const RUNTIME_ATTACHMENT_PENDING: u8 = 0;
#[cfg(feature = "runtime-adapter")]
const RUNTIME_ATTACHMENT_ACTIVE: u8 = 1;
#[cfg(feature = "runtime-adapter")]
const RUNTIME_ATTACHMENT_RETIREMENT_UNCERTAIN: u8 = 2;
#[cfg(feature = "runtime-adapter")]
const RUNTIME_ATTACHMENT_RETIRING: u8 = 3;
#[cfg(feature = "runtime-adapter")]
const RUNTIME_ATTACHMENT_RETIRED: u8 = 4;

#[cfg(feature = "runtime-adapter")]
#[derive(Default)]
struct RuntimeSessionQueue {
    // Event delivery transport handles for runtime-backed turn dispatch.
    entries: HashMap<InputId, QueuedTurnContext>,
}

/// Attachment-bound owner of request-scoped turn delivery context.
///
/// The exact attachment witness is a compare-and-remove fence, not shadow
/// lifecycle truth. Registration and delivery require that same witness, and
/// cleanup for attachment A can clear only A's contexts. Replacement B is
/// minted with a distinct, initially empty owner; requests are never silently
/// transferred between attachments.
#[cfg(feature = "runtime-adapter")]
struct RuntimeQueuedTurnOwner {
    state: StdMutex<RuntimeQueuedTurnOwnerState>,
}

#[cfg(feature = "runtime-adapter")]
struct RuntimeQueuedTurnOwnerState {
    attachment_witness: RuntimeExecutorAttachmentWitness,
    queue: RuntimeSessionQueue,
}

#[cfg(feature = "runtime-adapter")]
struct QueuedTurnContext {
    event_txs: Vec<TurnEventTx>,
    llm_identity_application: PendingMemberTurnLlmIdentityApplication,
}

#[cfg(feature = "runtime-adapter")]
impl QueuedTurnContext {
    fn new(
        event_tx: Option<TurnEventTx>,
        llm_identity_applied_tx: Option<super::handle::MemberTurnLlmIdentityAppliedSender>,
    ) -> Self {
        Self {
            event_txs: event_tx.into_iter().collect(),
            llm_identity_application: PendingMemberTurnLlmIdentityApplication::new(
                llm_identity_applied_tx,
            ),
        }
    }

    fn append(&mut self, mut other: Self) {
        self.event_txs.append(&mut other.event_txs);
        self.llm_identity_application
            .append(&mut other.llm_identity_application);
    }

    fn into_executor_parts(self) -> (Option<TurnEventTx>, PendingMemberTurnLlmIdentityApplication) {
        (
            fan_out_turn_event_txs(self.event_txs),
            self.llm_identity_application,
        )
    }
}

#[cfg(feature = "runtime-adapter")]
#[derive(Default)]
struct PendingMemberTurnLlmIdentityApplication {
    senders: Vec<super::handle::MemberTurnLlmIdentityAppliedSender>,
}

#[cfg(feature = "runtime-adapter")]
impl PendingMemberTurnLlmIdentityApplication {
    fn new(sender: Option<super::handle::MemberTurnLlmIdentityAppliedSender>) -> Self {
        Self {
            senders: sender.into_iter().collect(),
        }
    }

    fn append(&mut self, other: &mut Self) {
        self.senders.append(&mut other.senders);
    }

    fn resolve_success(&mut self, identity: Option<meerkat_core::SessionLlmIdentity>) {
        for sender in self.senders.drain(..) {
            let _ = sender.send(Ok(identity.clone()));
        }
    }

    fn resolve_internal_failure(&mut self, reason: String) {
        for sender in self.senders.drain(..) {
            let _ = sender.send(Err(MobError::Internal(reason.clone())));
        }
    }
}

#[cfg(feature = "runtime-adapter")]
impl Drop for PendingMemberTurnLlmIdentityApplication {
    fn drop(&mut self) {
        for sender in self.senders.drain(..) {
            let _ = sender.send(Err(MobError::Internal(
                "member turn ended before reaching the LLM identity application boundary"
                    .to_string(),
            )));
        }
    }
}

#[cfg(feature = "runtime-adapter")]
struct RuntimeQueuedTurnRegistration {
    owner: Arc<RuntimeQueuedTurnOwner>,
    input_id: InputId,
    owns_context: bool,
}

#[cfg(feature = "runtime-adapter")]
impl RuntimeQueuedTurnRegistration {
    fn rekey(&mut self, input_id: InputId) -> bool {
        match self
            .owner
            .rekey_turn_context(&self.input_id, input_id.clone())
        {
            RuntimeTurnContextRekey::Moved => {
                self.input_id = input_id;
                true
            }
            RuntimeTurnContextRekey::DestinationAlreadyOwned | RuntimeTurnContextRekey::Missing => {
                // The attempted request no longer owns a map entry. In the
                // dedup case the destination belongs to another reservation;
                // Drop must never remove that request's canonical context.
                self.owns_context = false;
                false
            }
        }
    }

    fn resolve_without_execution(&mut self, identity: Option<meerkat_core::SessionLlmIdentity>) {
        if !self.owns_context {
            return;
        }
        if let Some(mut context) = self.owner.discard_turn_context(&self.input_id) {
            context.llm_identity_application.resolve_success(identity);
        }
        self.owns_context = false;
    }

    fn resolve_llm_identity_at_admission(
        &self,
        identity: Option<meerkat_core::SessionLlmIdentity>,
    ) {
        if self.owns_context {
            self.owner
                .resolve_turn_llm_identity(&self.input_id, identity);
        }
    }
}

#[cfg(feature = "runtime-adapter")]
impl Drop for RuntimeQueuedTurnRegistration {
    fn drop(&mut self) {
        if self.owns_context {
            let _ = self.owner.discard_turn_context(&self.input_id);
        }
    }
}

#[cfg(feature = "runtime-adapter")]
enum RuntimeTurnContextRekey {
    Moved,
    DestinationAlreadyOwned,
    Missing,
}

#[cfg(feature = "runtime-adapter")]
impl RuntimeQueuedTurnOwner {
    fn new(attachment_witness: RuntimeExecutorAttachmentWitness) -> Self {
        Self {
            state: StdMutex::new(RuntimeQueuedTurnOwnerState {
                attachment_witness,
                queue: RuntimeSessionQueue::default(),
            }),
        }
    }

    fn is_owned_by(&self, witness: &RuntimeExecutorAttachmentWitness) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .attachment_witness
            == *witness
    }

    fn register_turn_context(
        self: &Arc<Self>,
        attachment: &RuntimeExecutorAttachmentWitness,
        input_id: InputId,
        event_tx: Option<TurnEventTx>,
        llm_identity_applied_tx: Option<super::handle::MemberTurnLlmIdentityAppliedSender>,
    ) -> Result<RuntimeQueuedTurnRegistration, MobError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.attachment_witness != *attachment {
            return Err(MobError::Internal(format!(
                "runtime turn context owner changed before registration for input '{input_id}'"
            )));
        }
        if state.queue.entries.contains_key(&input_id) {
            return Err(MobError::Internal(format!(
                "runtime turn context for input '{input_id}' is already registered"
            )));
        }
        state.queue.entries.insert(
            input_id.clone(),
            QueuedTurnContext::new(event_tx, llm_identity_applied_tx),
        );
        Ok(RuntimeQueuedTurnRegistration {
            owner: Arc::clone(self),
            input_id,
            owns_context: true,
        })
    }

    fn take_turn_context_for_inputs(
        &self,
        attachment: &RuntimeExecutorAttachmentWitness,
        contributing_input_ids: &[InputId],
    ) -> Option<QueuedTurnContext> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.attachment_witness != *attachment {
            return None;
        }
        let mut selected: Option<QueuedTurnContext> = None;
        for input_id in contributing_input_ids {
            if let Some(context) = state.queue.entries.remove(input_id) {
                // A primitive may contribute multiple independently observed
                // inputs. Preserve every request-scoped observer in canonical
                // contribution order; last-wins selection would silently
                // abandon all earlier event streams and identity waiters.
                match selected.as_mut() {
                    Some(selected) => selected.append(context),
                    None => selected = Some(context),
                }
            }
        }
        selected
    }

    fn rekey_turn_context(
        &self,
        from_input_id: &InputId,
        to_input_id: InputId,
    ) -> RuntimeTurnContextRekey {
        if from_input_id == &to_input_id {
            return RuntimeTurnContextRekey::Moved;
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.queue.entries.contains_key(&to_input_id) {
            state.queue.entries.remove(from_input_id);
            return RuntimeTurnContextRekey::DestinationAlreadyOwned;
        }
        let Some(context) = state.queue.entries.remove(from_input_id) else {
            return RuntimeTurnContextRekey::Missing;
        };
        state.queue.entries.insert(to_input_id, context);
        RuntimeTurnContextRekey::Moved
    }

    fn discard_turn_context(&self, input_id: &InputId) -> Option<QueuedTurnContext> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .queue
            .entries
            .remove(input_id)
    }

    fn resolve_turn_llm_identity(
        &self,
        input_id: &InputId,
        identity: Option<meerkat_core::SessionLlmIdentity>,
    ) {
        if let Some(context) = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .queue
            .entries
            .get_mut(input_id)
        {
            context.llm_identity_application.resolve_success(identity);
        }
    }

    fn clear_if_owned_by(&self, attachment: &RuntimeExecutorAttachmentWitness) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.attachment_witness != *attachment {
            return false;
        }
        state.queue.entries.clear();
        true
    }
}

#[cfg(feature = "runtime-adapter")]
impl RuntimeSessionState {
    pub(super) fn for_attachment(
        witness: RuntimeExecutorAttachmentWitness,
        actor_witness: meerkat_session::LiveSessionActorWitness,
    ) -> Self {
        let queued_turn_owner = Arc::new(RuntimeQueuedTurnOwner::new(witness.clone()));
        Self {
            attachment_witness: witness,
            actor_witness: StdMutex::new(Some(actor_witness)),
            attachment_phase: std::sync::atomic::AtomicU8::new(RUNTIME_ATTACHMENT_PENDING),
            operation_gate: Arc::new(Mutex::new(())),
            queued_turn_owner,
        }
    }

    /// Test-only fail-closed sidecar for a synthetic service that has no
    /// actor-incarnation registry. Production attachment paths must always use
    /// `for_attachment` with a service-minted exact witness.
    #[cfg(test)]
    pub(super) fn for_attachment_without_actor_witness(
        witness: RuntimeExecutorAttachmentWitness,
    ) -> Self {
        let queued_turn_owner = Arc::new(RuntimeQueuedTurnOwner::new(witness.clone()));
        Self {
            attachment_witness: witness,
            actor_witness: StdMutex::new(None),
            attachment_phase: std::sync::atomic::AtomicU8::new(RUNTIME_ATTACHMENT_PENDING),
            operation_gate: Arc::new(Mutex::new(())),
            queued_turn_owner,
        }
    }

    pub(super) fn witness(&self) -> &RuntimeExecutorAttachmentWitness {
        &self.attachment_witness
    }

    pub(super) fn actor_witness(&self) -> Option<meerkat_session::LiveSessionActorWitness> {
        self.actor_witness
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Publish the exact replacement actor for this still-current attachment.
    /// Actor-only recovery retains the machine mutation gate while calling
    /// this, so the attachment cannot be replaced between validation and the
    /// synchronous witness swap. The executor cleanup handle owns this same
    /// state object and therefore observes the replacement actor thereafter.
    fn replace_actor_witness(
        &self,
        attachment: &RuntimeExecutorAttachmentWitness,
        actor_witness: meerkat_session::LiveSessionActorWitness,
    ) -> Result<(), MobError> {
        if !self.attachment_matches(attachment) {
            return Err(MobError::Internal(format!(
                "actor recovery for '{}' lost its exact executor attachment",
                attachment.session_id()
            )));
        }
        if actor_witness.session_id() != attachment.session_id() {
            return Err(MobError::Internal(format!(
                "actor recovery for '{}' produced actor witness for '{}'",
                attachment.session_id(),
                actor_witness.session_id()
            )));
        }
        *self
            .actor_witness
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(actor_witness);
        Ok(())
    }

    fn attachment_matches(&self, witness: &RuntimeExecutorAttachmentWitness) -> bool {
        &self.attachment_witness == witness
    }

    pub(super) fn attachment_is_pending(&self, witness: &RuntimeExecutorAttachmentWitness) -> bool {
        self.attachment_matches(witness)
            && self
                .attachment_phase
                .load(std::sync::atomic::Ordering::Acquire)
                == RUNTIME_ATTACHMENT_PENDING
    }

    fn activate_attachment(&self, witness: &RuntimeExecutorAttachmentWitness) -> bool {
        self.attachment_matches(witness)
            && self
                .attachment_phase
                .compare_exchange(
                    RUNTIME_ATTACHMENT_PENDING,
                    RUNTIME_ATTACHMENT_ACTIVE,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                )
                .is_ok()
    }

    pub(super) fn stage_attachment_activation(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
    ) -> Option<StagedRuntimeSessionActivation> {
        self.activate_attachment(witness)
            .then(|| StagedRuntimeSessionActivation {
                state: Arc::clone(self),
                witness: witness.clone(),
                armed: true,
            })
    }

    pub(super) fn attachment_is_active(&self, witness: &RuntimeExecutorAttachmentWitness) -> bool {
        self.attachment_matches(witness)
            && self
                .attachment_phase
                .load(std::sync::atomic::Ordering::Acquire)
                == RUNTIME_ATTACHMENT_ACTIVE
    }

    /// Recorded by this exact attachment's post-stop cleanup after its actor,
    /// sidecar slot, and queued contexts have been removed. This does not by
    /// itself certify the runtime registration's retirement.
    fn actor_cleanup_completed(&self) -> bool {
        self.attachment_phase
            .load(std::sync::atomic::Ordering::Acquire)
            == RUNTIME_ATTACHMENT_RETIRED
    }

    pub(super) fn mark_cleanup_scheduled(&self) -> bool {
        loop {
            let phase = self
                .attachment_phase
                .load(std::sync::atomic::Ordering::Acquire);
            if phase >= RUNTIME_ATTACHMENT_RETIRING {
                return false;
            }
            if self
                .attachment_phase
                .compare_exchange(
                    phase,
                    RUNTIME_ATTACHMENT_RETIRING,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                )
                .is_ok()
            {
                return true;
            }
        }
    }

    /// Fail closed while exact machine retirement is owned by an asynchronous
    /// saga whose outcome has not yet been observed. This is deliberately
    /// distinct from `Retiring`: the actor, sidecar, and queued request
    /// contexts remain intact until the machine has durably entered its drain
    /// path and invokes canonical post-stop cleanup.
    fn mark_retirement_uncertain(&self) -> bool {
        loop {
            let phase = self
                .attachment_phase
                .load(std::sync::atomic::Ordering::Acquire);
            if phase >= RUNTIME_ATTACHMENT_RETIREMENT_UNCERTAIN {
                return false;
            }
            if self
                .attachment_phase
                .compare_exchange(
                    phase,
                    RUNTIME_ATTACHMENT_RETIREMENT_UNCERTAIN,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                )
                .is_ok()
            {
                return true;
            }
        }
    }

    #[cfg(test)]
    pub(super) fn retirement_is_uncertain(&self) -> bool {
        self.attachment_phase
            .load(std::sync::atomic::Ordering::Acquire)
            == RUNTIME_ATTACHMENT_RETIREMENT_UNCERTAIN
    }

    pub(super) fn cleanup_scheduled(&self) -> bool {
        self.attachment_phase
            .load(std::sync::atomic::Ordering::Acquire)
            >= RUNTIME_ATTACHMENT_RETIRING
    }

    fn mark_retired(&self) {
        self.attachment_phase.store(
            RUNTIME_ATTACHMENT_RETIRED,
            std::sync::atomic::Ordering::Release,
        );
    }

    async fn operation_guard(&self) -> tokio::sync::OwnedMutexGuard<()> {
        Arc::clone(&self.operation_gate).lock_owned().await
    }

    async fn exact_operation_guard(
        &self,
        adapter: &Arc<MeerkatMachine>,
        session_id: &SessionId,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, MobError> {
        let guard = self.operation_guard().await;
        if !self.attachment_is_active(self.witness()) {
            return Err(MobError::Internal(format!(
                "runtime attachment for session '{session_id}' is not active"
            )));
        }
        let current = adapter
            .current_executor_attachment_witness(session_id)
            .await;
        if current.as_ref() != Some(self.witness()) {
            return Err(MobError::Internal(format!(
                "runtime attachment changed before input admission for session '{session_id}'"
            )));
        }
        Ok(guard)
    }

    fn register_turn_context(
        self: &Arc<Self>,
        input_id: InputId,
        event_tx: Option<TurnEventTx>,
        llm_identity_applied_tx: Option<super::handle::MemberTurnLlmIdentityAppliedSender>,
    ) -> Result<Option<RuntimeQueuedTurnRegistration>, MobError> {
        if event_tx.is_none() && llm_identity_applied_tx.is_none() {
            return Ok(None);
        }
        self.queued_turn_owner
            .register_turn_context(self.witness(), input_id, event_tx, llm_identity_applied_tx)
            .map(Some)
    }

    async fn take_turn_context_for_inputs(
        &self,
        contributing_input_ids: &[InputId],
    ) -> Option<QueuedTurnContext> {
        self.queued_turn_owner
            .take_turn_context_for_inputs(self.witness(), contributing_input_ids)
    }

    pub(super) async fn clear_queued_turns(&self) {
        let _ = self.queued_turn_owner.clear_if_owned_by(self.witness());
    }
}

/// Reversible exact-sidecar activation held only through the machine's final
/// retained publication. If the callback panics or the runtime-loop serving
/// release fails, Drop restores Pending while M is still retained. A state
/// already moved to Retiring remains fail-closed instead of being revived.
#[cfg(feature = "runtime-adapter")]
pub(super) struct StagedRuntimeSessionActivation {
    state: Arc<RuntimeSessionState>,
    witness: RuntimeExecutorAttachmentWitness,
    armed: bool,
}

#[cfg(feature = "runtime-adapter")]
impl StagedRuntimeSessionActivation {
    pub(super) fn finalize(mut self) {
        self.armed = false;
    }
}

#[cfg(feature = "runtime-adapter")]
impl Drop for StagedRuntimeSessionActivation {
    fn drop(&mut self) {
        if !self.armed || !self.state.attachment_matches(&self.witness) {
            return;
        }
        let _ = self.state.attachment_phase.compare_exchange(
            RUNTIME_ATTACHMENT_ACTIVE,
            RUNTIME_ATTACHMENT_PENDING,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        );
    }
}

#[cfg(feature = "runtime-adapter")]
pub(super) struct RuntimeTurnFinalizationBoundaryLease {
    session_id: SessionId,
    _guard: Box<dyn CoreExecutorTurnFinalizationGuard>,
    pending_acquire_completion: Option<oneshot::Sender<()>>,
}

#[cfg(feature = "runtime-adapter")]
impl RuntimeTurnFinalizationBoundaryLease {
    pub(super) async fn acquire(
        session_service: &Arc<dyn MobSessionService>,
        session_id: &SessionId,
    ) -> Result<Self, MobError> {
        let guard = session_service
            .acquire_runtime_turn_finalization_guard(session_id)
            .await?;
        Ok(Self {
            session_id: session_id.clone(),
            _guard: guard,
            pending_acquire_completion: None,
        })
    }

    fn require_session(&self, session_id: &SessionId) -> Result<(), MobError> {
        if &self.session_id == session_id {
            Ok(())
        } else {
            Err(MobError::Internal(format!(
                "runtime turn boundary for '{}' cannot authorize materialization of '{session_id}'",
                self.session_id
            )))
        }
    }
}

/// The runtime of the task that asks for a member, which is the mob actor's
/// and so the host's: the member's session actor is materialized on it, and
/// the host's member registration hooks are called on it.
///
/// The owned create and recovery tails below run on the process-wide cleanup
/// runtime, so their custody of the transaction survives the caller. The
/// actor they materialize must not live there: the session task is spawned
/// on the runtime that runs the materialization, and every turn of the
/// member, its tool calls and whatever those spawn would then run on the
/// cleanup runtime's two workers, with that runtime's stack instead of the
/// host's. Host-supplied hook code must not run there either. So the
/// materialization, and each hook call, runs as a task on the caller's
/// runtime and the cleanup task awaits it, keeping its custody: a task that
/// ends without an answer (its runtime shut down, or it panicked) fails the
/// create and takes the same cleanup as a failed one, and is never recorded
/// as a host refusal.
#[cfg(feature = "runtime-adapter")]
pub(super) struct MemberHostRuntime {
    /// `None` outside a Tokio runtime. wasm32 has one event loop for every
    /// task, so the work runs in the calling task there.
    #[cfg(not(target_arch = "wasm32"))]
    handle: Option<tokio::runtime::Handle>,
}

#[cfg(feature = "runtime-adapter")]
impl MemberHostRuntime {
    /// The runtime of the calling task.
    fn of_caller() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            handle: tokio::runtime::Handle::try_current().ok(),
        }
    }

    /// Call host-supplied member registration hook code on this runtime and
    /// await it. The outer `Err` means the call ended without an answer; the
    /// hook's own answer is the inner result.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn run_hook<T, F>(&self, call: F) -> Result<Result<T, MobError>, MobError>
    where
        F: std::future::Future<Output = Result<T, MobError>> + Send + 'static,
        T: Send + 'static,
    {
        match self.handle.as_ref() {
            Some(handle) => handle.spawn(call).await.map_err(|error| {
                Self::ended_without_an_answer("a member registration hook call", &error)
            }),
            None => Ok(call.await),
        }
    }

    /// The error a task on this runtime that ended without an answer gives
    /// its caller: whether it panicked or was cancelled, read from the join
    /// error's kind. The task's own report, a panic's payload included, goes
    /// to the host's log only.
    #[cfg(not(target_arch = "wasm32"))]
    fn ended_without_an_answer(work: &str, error: &tokio::task::JoinError) -> MobError {
        let ended = if error.is_panic() {
            "panicked"
        } else {
            "was cancelled: the host's runtime stopped"
        };
        tracing::error!(%error, "{work} on the host's runtime {ended}");
        MobError::Internal(format!(
            "{work} on the host's runtime {ended}; inspect host logs"
        ))
    }

    /// Call host-supplied member registration hook code in the calling task:
    /// wasm32 has one event loop for every task.
    #[cfg(target_arch = "wasm32")]
    pub(super) async fn run_hook<T, F>(&self, call: F) -> Result<Result<T, MobError>, MobError>
    where
        F: std::future::Future<Output = Result<T, MobError>>,
    {
        Ok(call.await)
    }

    /// Materialize the member's session actor on this runtime and await the
    /// service's answer. `Err` means the materialization task ended without
    /// one.
    async fn materialize(
        &self,
        session_service: Arc<dyn MobSessionService>,
        req: meerkat_core::service::CreateSessionRequest,
        route: super::session_service::SessionActorMaterializationRoute,
        actor_witness_slot: meerkat_session::LiveSessionActorWitnessSlot,
    ) -> Result<Result<meerkat_core::RunResult, SessionError>, MobError> {
        let materialization = async move {
            super::session_service::execute_session_actor_materialization_under_runtime_turn_boundary(
                session_service.as_ref(),
                req,
                route,
                &actor_witness_slot,
            )
            .await
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(handle) = self.handle.as_ref() {
                return handle.spawn(materialization).await.map_err(|error| {
                    Self::ended_without_an_answer(
                        "the member's session actor materialization",
                        &error,
                    )
                });
            }
        }
        Ok(materialization.await)
    }
}

/// Reconstruct the service-owned actor for one already-serving exact executor
/// attachment. The complete create -> witness publication -> machine commit
/// runs in the process-owned cleanup runtime while retaining B and exact M, so
/// caller cancellation may lose the response but cannot leave a half-published
/// actor or replace the executor attachment. The actor itself is materialized
/// on the caller's runtime ([`MemberHostRuntime`]).
#[cfg(feature = "runtime-adapter")]
struct AttachedSessionActorRecoveryContext {
    session_id: SessionId,
    session_service: Arc<dyn MobSessionService>,
    prepared: PreparedAttachedSessionActorRecovery,
    boundary: RuntimeTurnFinalizationBoundaryLease,
    state: Arc<RuntimeSessionState>,
    route: super::session_service::SessionActorMaterializationRoute,
    actor_witness_slot: meerkat_session::LiveSessionActorWitnessSlot,
    req: meerkat_core::service::CreateSessionRequest,
    surface_check: Option<(
        Arc<dyn super::MemberRuntimeRegistrationHook>,
        super::MemberRuntimeBuildIdentity,
    )>,
    /// The shared work guard of the backend that asked for the recovery:
    /// the recovery's owner task holds a guard from it.
    work_guards: super::work_guard::WorkGuardCounter,
}

#[cfg(feature = "runtime-adapter")]
async fn create_attached_session_actor_recovery_owned(
    context: AttachedSessionActorRecoveryContext,
) -> Result<meerkat_core::RunResult, MobError> {
    let AttachedSessionActorRecoveryContext {
        session_id,
        session_service,
        mut prepared,
        boundary,
        state,
        route,
        actor_witness_slot,
        req,
        surface_check,
        work_guards,
    } = context;
    boundary.require_session(&session_id)?;
    if prepared.witness().session_id() != &session_id || state.witness() != prepared.witness() {
        return Err(MobError::Internal(format!(
            "actor-only recovery for '{session_id}' lost its exact attachment tuple"
        )));
    }
    let preparation = match route {
        super::session_service::SessionActorMaterializationRoute::Resume { preparation } => {
            preparation
        }
        _ => {
            return Err(MobError::Internal(format!(
                "actor-only recovery for '{session_id}' lost its active resume preparation receipt"
            )));
        }
    };
    let cleanup_spawner = meerkat_runtime::RuntimeCleanupTaskSpawner::acquire()
        .map_err(|error| MobError::Internal(error.to_string()))?;
    let host_runtime = MemberHostRuntime::of_caller();
    let wait_session_id = session_id.clone();
    let (result_tx, result_rx) = oneshot::channel();
    // The owner outlives a caller whose own future is dropped: it holds a
    // work guard from here to its end.
    let work_guard = work_guards.take("attached_session_actor_recovery_owner");
    cleanup_spawner.spawn_detached(work_guard.settled_after(async move {
        let _boundary = boundary;
        let create_result = host_runtime
            .materialize(
                Arc::clone(&session_service),
                req,
                super::session_service::SessionActorMaterializationRoute::AttachedActorRecovery {
                    preparation,
                },
                actor_witness_slot.clone(),
            )
            .await;
        let result = match create_result {
            Ok(Ok(created)) if created.session_id != session_id => {
                let cleanup = match actor_witness_slot.witness() {
                    Some(actor_witness) => session_service
                        .discard_live_session_actor_under_runtime_turn_boundary(&actor_witness)
                        .await
                        .map(|_| ()),
                    None => session_service
                        .discard_live_session_under_runtime_turn_boundary(&session_id)
                        .await,
                };
                Err(MobError::Internal(match cleanup {
                    Ok(()) | Err(SessionError::NotFound { .. }) => format!(
                        "actor-only recovery for '{session_id}' created unexpected session '{}'",
                        created.session_id
                    ),
                    Err(cleanup_error) => format!(
                        "actor-only recovery for '{session_id}' created unexpected session '{}'; actor cleanup also failed: {cleanup_error}",
                        created.session_id
                    ),
                }))
            }
            Ok(Ok(created)) => {
                let actor_witness = match actor_witness_slot.witness() {
                    Some(actor_witness) => actor_witness,
                    None => {
                        let cleanup = session_service
                            .discard_live_session_under_runtime_turn_boundary(&session_id)
                            .await;
                        let error = MobError::Internal(match cleanup {
                            Ok(()) | Err(SessionError::NotFound { .. }) => format!(
                                "actor-only recovery for '{session_id}' returned without an exact actor witness"
                            ),
                            Err(cleanup_error) => format!(
                                "actor-only recovery for '{session_id}' returned without an exact actor witness; actor cleanup also failed: {cleanup_error}"
                            ),
                        });
                        let _ = result_tx.send(Err(error));
                        return;
                    }
                };
                let verified = match &surface_check {
                    Some((hook, identity)) => {
                        super::registration_hook::verify_member_surface(
                            &host_runtime,
                            hook,
                            session_service.as_ref(),
                            &session_id,
                            identity,
                            None,
                        )
                        .await
                    }
                    None => Ok(()),
                };
                let publication = match verified.and_then(|()| {
                    state.replace_actor_witness(prepared.witness(), actor_witness.clone())
                }) {
                    Err(error) => Err(error),
                    Ok(()) => {
                        let publication_handle: Arc<dyn CoreExecutorPublicationHandle> =
                            Arc::new(MobSessionTerminalPublicationHandle {
                                session_service: Arc::clone(&session_service),
                                actor_witness: actor_witness.clone(),
                            });
                        prepared
                            .replace_publication_handle_for_recovered_actor(publication_handle)
                            .await
                            .map_err(|error| MobError::Internal(error.to_string()))
                            .and_then(|()| {
                                prepared
                                    .commit_actor()
                                    .map_err(|error| MobError::Internal(error.to_string()))
                            })
                    }
                };
                match publication {
                    Ok(()) => Ok(created),
                    Err(error) => {
                        let cleanup = session_service
                            .discard_live_session_actor_under_runtime_turn_boundary(&actor_witness)
                            .await
                            .map(|_| ());
                        Err(MobError::Internal(match cleanup {
                            Ok(()) | Err(SessionError::NotFound { .. }) => error.to_string(),
                            Err(cleanup_error) => format!(
                                "{error}; exact recovered-actor cleanup also failed: {cleanup_error}"
                            ),
                        }))
                    }
                }
            }
            Ok(Err(error)) => Err(MobError::from(error)),
            // The materialization task ended without an answer. An actor it
            // published before then is discarded like an unexpected one:
            // nothing will commit it.
            Err(lost) => match actor_witness_slot.witness() {
                Some(actor_witness) => {
                    let cleanup = session_service
                        .discard_live_session_actor_under_runtime_turn_boundary(&actor_witness)
                        .await
                        .map(|_| ());
                    Err(match cleanup {
                        Ok(()) | Err(SessionError::NotFound { .. }) => lost,
                        Err(cleanup_error) => MobError::Internal(format!(
                            "{lost}; exact recovered-actor cleanup also failed: {cleanup_error}"
                        )),
                    })
                }
                None => Err(lost),
            },
        };
        // A lost response after successful commit is an ambiguous distributed
        // outcome. The actor and attachment remain one valid resumable
        // incarnation; callers resolve the outcome through discovery/retry.
        let _ = result_tx.send(result);
    }));
    result_rx.await.map_err(|error| {
        MobError::Internal(format!(
            "owned actor-only recovery for '{wait_session_id}' ended without a result: {error}"
        ))
    })?
}

/// What a restored member's revival needs to settle a host refusal of the
/// member's registration (see [`settle_restored_member_refusal`]).
#[cfg(feature = "runtime-adapter")]
pub(super) struct RestoredMemberRefusalCleanup {
    pub(super) member_id: AgentIdentity,
    pub(super) ops_adapter: Arc<super::ops_adapter::MobOpsAdapter>,
    /// The member's operation binding observed when this revival began,
    /// before it bound anything itself: the owner context the restore bound
    /// to the restored registration.
    pub(super) superseded_ops_binding: Option<super::ops_adapter::SessionOpsBindingWitness>,
}

/// The registration a host was asked about, with whether this transaction's
/// own prepare inserted it.
#[cfg(feature = "runtime-adapter")]
struct AskedRegistration {
    machine: Arc<MeerkatMachine>,
    registration: meerkat_runtime::RuntimeSessionRegistrationWitness,
    inserted_by_this_transaction: bool,
}

/// Settle a host refusal of a restored member's registration once the
/// transaction's own exact abort has returned, so no runtime turn boundary is
/// held. A registration this revival inserted was rolled back by that abort.
/// One it did not insert (the restore prepared it) was outside the abort's
/// authority: remove exactly that registration through the canonical
/// unregister, by the witness the host was asked about, and release the owner
/// context the restore bound to it. The unregister keeps every input the
/// registration recovered from the store for the next start, as a refused
/// materialization's rollback does (stopped instead once it served live
/// work); either way, the inputs bound to a run the registration marked
/// resumable whose stop was asked end as stopped. `Ok(false)` means a
/// successor already replaced the registration: the successor, and the
/// operation binding it owns, are left alone. The answer is the typed
/// refusal. A failed abort, removal or release is reported as cleanup
/// uncertainty, never as a clean refusal.
#[cfg(feature = "runtime-adapter")]
async fn settle_restored_member_refusal(
    restored: RestoredMemberRefusalCleanup,
    call: crate::MemberRegistrationHookCall,
    asked: AskedRegistration,
    refusal: MobError,
    abort: Result<(), MobError>,
) -> (MobError, Result<(), MobError>) {
    if let Err(error) = abort {
        return (refusal, Err(error));
    }
    let session_id = asked.registration.session_id().clone();
    let refused = MobError::MemberRegistrationRefused {
        member_id: restored.member_id,
        session_id: Some(session_id.clone()),
        call,
        reason: refusal.to_string(),
    };
    if asked.inserted_by_this_transaction {
        return (refused, Ok(()));
    }
    // The host refused the restored registration before it served: its
    // unregister keeps every input the registration recovered from the store
    // for the next start, unless it served live work, when the machine stops
    // every input instead. Either way, the inputs bound to a run the
    // registration marked resumable whose stop was asked end as stopped, so
    // no later start resumes that run.
    let removed = match asked
        .machine
        .unregister_session_registration_until_terminal_with_queued_inputs_if_current(
            &asked.registration,
            meerkat_runtime::UnregisterQueuedInputs::Keep,
        )
        .await
    {
        Ok(removed) => removed,
        Err(error) => {
            return (
                refused,
                Err(MobError::Internal(format!(
                    "removing the refused restored registration of session '{session_id}' failed: {error}"
                ))),
            );
        }
    };
    if !removed {
        return (refused, Ok(()));
    }
    let released = restored
        .ops_adapter
        .release_session_binding_for_explicit_resume(&session_id, restored.superseded_ops_binding)
        .map(|_| ());
    (refused, released)
}

/// Cancellation-safe owner of the service actor and exact prepared machine
/// claim between actor creation and the final executor/operation commit.
///
/// The guard owns B as well as Prepared. Dropping the caller future transfers
/// both into an owned cleanup task, so cancellation cannot strand a live actor
/// or a non-serving attachment. A durably-created session document is not
/// compensation-owned by this transaction and remains discoverable/resumable.
#[cfg(feature = "runtime-adapter")]
pub(super) struct PreparedServiceActorTransaction {
    session_id: SessionId,
    session_service: Arc<dyn MobSessionService>,
    prepared: Option<PreparedSessionMaterialization>,
    boundary: Option<RuntimeTurnFinalizationBoundaryLease>,
    actor_witness_slot: meerkat_session::LiveSessionActorWitnessSlot,
    cleanup_spawner: meerkat_runtime::RuntimeCleanupTaskSpawner,
    // Exact serving attachment published by the local provision path but not
    // yet covered by a returned spawn receipt. Keeping this in the same RAII
    // owner as B makes cancellation after oneshot send but before receive
    // retire the exact attachment before actor cleanup.
    committed_runtime_attachment: Option<(Arc<MeerkatMachine>, Arc<RuntimeSessionState>)>,
    // Optional per-attempt settlement ledger. When present, every terminal
    // cleanup this transaction performs — awaited abort or detached
    // cancellation cleanup — records whether the exact resources were
    // released, and hands back exact retry custody when they were not.
    settlement_ledger: Option<Arc<ProvisionSettlementLedger>>,
    // Teardowns this transaction handed to the process-owned cleanup runtime
    // but has NOT observed. They are joined only after B is released, because
    // the teardown reacquires that boundary. Until every one of them settles,
    // this transaction has released nothing.
    pending_attachment_teardowns: PendingAttachmentTeardowns,
    // The selection the member's host made from its prepared surface, which
    // its agent was finished under; recorded by the member's tool-surface
    // gate during actor creation.
    surface_selection: super::registration_hook::MemberSurfaceSelectionSlot,
    // The shared work guard this transaction's owner tasks count into: the
    // mob actor's once `carry_work_guard` handed it over, until then a
    // counter of its own that nobody reads.
    work_guards: super::work_guard::WorkGuardCounter,
    // The guard this transaction carries itself, from `carry_work_guard`
    // until its commit, its awaited abort, or the end of the cleanup its
    // drop detaches: an armed transaction dropped with its caller's future
    // counts from before that drop, not from when its cleanup is polled.
    work_guard: Option<super::work_guard::WorkGuard>,
    armed: bool,
}

#[cfg(feature = "runtime-adapter")]
impl PreparedServiceActorTransaction {
    pub(super) fn new(
        session_id: SessionId,
        session_service: Arc<dyn MobSessionService>,
        prepared: PreparedSessionMaterialization,
        boundary: RuntimeTurnFinalizationBoundaryLease,
        actor_witness_slot: meerkat_session::LiveSessionActorWitnessSlot,
    ) -> Result<Self, MobError> {
        boundary.require_session(&session_id)?;
        if prepared.session_id() != &session_id {
            return Err(MobError::Internal(format!(
                "prepared materialization for '{}' cannot own actor transaction for '{session_id}'",
                prepared.session_id()
            )));
        }
        let cleanup_spawner = prepared.cleanup_task_spawner();
        Ok(Self {
            session_id,
            session_service,
            prepared: Some(prepared),
            boundary: Some(boundary),
            actor_witness_slot,
            cleanup_spawner,
            committed_runtime_attachment: None,
            settlement_ledger: None,
            pending_attachment_teardowns: PendingAttachmentTeardowns::new(),
            surface_selection: Default::default(),
            work_guards: super::work_guard::WorkGuardCounter::new(),
            work_guard: None,
            armed: true,
        })
    }

    /// Count this transaction into `work_guards`, the shared work guard of
    /// the mob actor it provisions for: it carries one guard itself from
    /// here on, and every owner task it detaches holds one of its own.
    pub(super) fn carry_work_guard(&mut self, work_guards: super::work_guard::WorkGuardCounter) {
        let carried = work_guards.take("prepared_actor_transaction");
        if let Some(previous) = self.work_guard.replace(carried) {
            previous.settle();
        }
        self.work_guards = work_guards;
    }

    /// The selection this member's agent was finished under, once its
    /// construction has been finished through its host's gate.
    pub(super) fn finished_surface_selection(&self) -> Option<meerkat_core::ToolSurfaceSelection> {
        self.surface_selection.selection()
    }

    /// The controller route of this transaction's exact live actor, from the
    /// client that actor actually pinned, observed under the
    /// turn-finalization boundary this transaction owns (never reacquired).
    /// The transaction is held exclusively for the query and is otherwise
    /// unchanged; only the observation leaves. A lost or replaced actor is
    /// an error.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn controller_route(
        &mut self,
    ) -> Result<super::session_service::ControllerRouteObservation, MobError> {
        self.boundary()?;
        let actor = self.actor_witness()?;
        self.session_service
            .controller_route_under_runtime_turn_boundary(&actor)
            .await
            .map_err(|error| {
                MobError::Internal(format!(
                    "member '{}' lost its actor before its controller route was observed: {error}",
                    self.session_id
                ))
            })
    }

    /// Attach the caller's per-attempt settlement ledger. Transactions built
    /// for surfaces that do not track provisioning settlement leave it unset;
    /// recording is then a no-op and behavior is unchanged.
    pub(super) fn record_settlement_into(
        &mut self,
        ledger: Option<Arc<ProvisionSettlementLedger>>,
    ) {
        self.settlement_ledger = ledger;
    }

    /// Take over teardowns an inner commit step handed off while this
    /// transaction still held B. They travel with the transaction so its
    /// cleanup joins them after releasing B.
    pub(super) fn adopt_pending_attachment_teardowns(
        &mut self,
        teardowns: PendingAttachmentTeardowns,
    ) {
        self.pending_attachment_teardowns.extend(teardowns);
    }

    fn prepared(&self) -> Result<&PreparedSessionMaterialization, MobError> {
        self.prepared.as_ref().ok_or_else(|| {
            MobError::Internal(format!(
                "actor transaction for '{}' lost its prepared materialization",
                self.session_id
            ))
        })
    }

    fn prepared_mut(&mut self) -> Result<&mut PreparedSessionMaterialization, MobError> {
        self.prepared.as_mut().ok_or_else(|| {
            MobError::Internal(format!(
                "actor transaction for '{}' lost its prepared materialization",
                self.session_id
            ))
        })
    }

    fn boundary(&self) -> Result<&RuntimeTurnFinalizationBoundaryLease, MobError> {
        self.boundary.as_ref().ok_or_else(|| {
            MobError::Internal(format!(
                "actor transaction for '{}' lost its turn-finalization boundary",
                self.session_id
            ))
        })
    }

    pub(super) fn prepared_and_boundary_mut(
        &mut self,
    ) -> Result<
        (
            &mut PreparedSessionMaterialization,
            &mut RuntimeTurnFinalizationBoundaryLease,
        ),
        MobError,
    > {
        let prepared = self.prepared.as_mut().ok_or_else(|| {
            MobError::Internal(format!(
                "actor transaction for '{}' lost its prepared materialization",
                self.session_id
            ))
        })?;
        let boundary = self.boundary.as_mut().ok_or_else(|| {
            MobError::Internal(format!(
                "actor transaction for '{}' lost its turn-finalization boundary",
                self.session_id
            ))
        })?;
        Ok((prepared, boundary))
    }

    pub(super) fn boundary_slot_mut(
        &mut self,
    ) -> Result<&mut Option<RuntimeTurnFinalizationBoundaryLease>, MobError> {
        if self.boundary.is_none() {
            return Err(MobError::Internal(format!(
                "actor transaction for '{}' lost its turn-finalization boundary",
                self.session_id
            )));
        }
        Ok(&mut self.boundary)
    }

    pub(super) fn actor_witness_slot(&self) -> &meerkat_session::LiveSessionActorWitnessSlot {
        &self.actor_witness_slot
    }

    pub(super) fn actor_witness(
        &self,
    ) -> Result<meerkat_session::LiveSessionActorWitness, MobError> {
        self.actor_witness_slot.witness().ok_or_else(|| {
            MobError::Internal(format!(
                "actor transaction for '{}' reached attachment without an exact live actor witness",
                self.session_id
            ))
        })
    }

    /// Run the complete service create/persist tail in the machine cleanup
    /// runtime while that task owns Prepared+B+the actor witness slot. If the
    /// caller disappears, the owned task finishes every possibly detached
    /// durable write before exact volatile cleanup. A completed durable create
    /// remains discoverable and may be explicitly resumed. The actor itself is
    /// materialized on the caller's runtime ([`MemberHostRuntime`]), so the
    /// member's session task, and every turn it runs, lives there.
    ///
    /// A held setup's `held_bound` is observed in this task too: after its
    /// registration witness wait, after each host registration hook returns,
    /// and before the actor is created. A setup stopped there is aborted
    /// below like a failed create (awaited) and keeps its typed failure with
    /// that abort's cleanup outcome.
    ///
    /// A durable worker's `durable_resume` bind is made on the exact prepared
    /// registration after the host hooks and before the actor is created, so
    /// the mob's resume gate is in place before the runtime can resume a run
    /// on it. A failed bind fails the create like a failed hook.
    pub(super) async fn create_owned_with_route(
        self,
        req: meerkat_core::service::CreateSessionRequest,
        route: super::session_service::SessionActorMaterializationRoute,
        registration_composition: super::registration_hook::MemberRegistrationComposition,
        durable_resume: Option<super::durable_resume::PendingDurableResumeBind>,
        held_bound: Option<super::held_spawn::HeldProvisionBound>,
        restored: Option<RestoredMemberRefusalCleanup>,
    ) -> Result<(meerkat_core::RunResult, Self), MobError> {
        let cleanup_spawner = self.cleanup_spawner.clone();
        let host_runtime = MemberHostRuntime::of_caller();
        let session_id = self.session_id.clone();
        let wait_session_id = session_id.clone();
        let (result_tx, result_rx) = oneshot::channel();
        // The owner outlives a caller whose own future is dropped: it holds
        // a work guard from here to its end.
        let work_guard = self.work_guards.take("actor_create_owner");
        cleanup_spawner.spawn_detached(work_guard.settled_after(async move {
            let mut transaction = self;
            let revivable = route.is_revivable();
            let refusals = super::registration_hook::HostRefusalSlot::default();
            let mut asked = None;
            let create_result = {
                let transaction = &mut transaction;
                let result_tx = &result_tx;
                let refusals = &refusals;
                let asked = &mut asked;
                async move {
                    let held_stop = || {
                        held_bound
                            .as_ref()
                            .and_then(super::held_spawn::HeldProvisionBound::ended_failure)
                    };
                    let mut surface_check = None;
                    if let Some((machine, hook, gate_routes)) = registration_composition {
                        #[cfg(test)]
                        {
                            let hook = OWNED_CREATE_REGISTRATION_WITNESS_TEST_HOOKS
                                .lock()
                                .expect("owned create registration witness hook")
                                .remove(&transaction.session_id);
                            if let Some((entered_tx, release_rx)) = hook {
                                let _ = entered_tx.send(());
                                let _ = release_rx.await;
                            }
                        }
                        let prepared = transaction.prepared()?;
                        let inserted_by_this_transaction = prepared.inserted_registration();
                        let registration = prepared
                            .registration_witness()
                            .await
                            .ok_or_else(|| {
                                MobError::Internal(
                                    "member destination install lost the exact prepared registration"
                                        .into(),
                                )
                            })?;
                        *asked = Some(AskedRegistration {
                            machine: Arc::clone(&machine),
                            registration: registration.clone(),
                            inserted_by_this_transaction,
                        });
                        // The witness waits for the session's mutation gate. A
                        // held setup whose bound ended meanwhile stops before
                        // the host's destination callback starts.
                        if let Some(stop) = held_stop() {
                            return Err(stop);
                        }
                        let identity = super::registration_hook::install_selected_destination(
                            &host_runtime,
                            &machine,
                            &hook,
                            &registration,
                            &req,
                            refusals,
                        )
                        .await?;
                        if let Some(stop) = held_stop() {
                            return Err(stop);
                        }
                        // The agent the registration acts as is bound before
                        // its agent and configured servers are built.
                        super::registration_hook::install_selected_agent_mandate(
                            &host_runtime,
                            &machine,
                            &hook,
                            &registration,
                            &identity,
                            refusals,
                        )
                        .await?;
                        if let Some(stop) = held_stop() {
                            return Err(stop);
                        }
                        super::registration_hook::install_member_surface_gate(
                            &machine,
                            Arc::clone(&hook),
                            &registration,
                            &identity,
                            &gate_routes,
                            Some(transaction.surface_selection.clone()),
                            Some(refusals.clone()),
                        )
                        .await?;
                        surface_check = Some((hook, identity));
                        if result_tx.is_closed() {
                            return Err(MobError::Internal(
                                "member destination observer cancelled before actor creation"
                                    .into(),
                            ));
                        }
                    }
                    if let Some(bind) = durable_resume {
                        let registration = transaction
                            .prepared()?
                            .registration_witness()
                            .await
                            .ok_or_else(|| {
                                MobError::Internal(
                                    "durable worker resume gate install lost the exact prepared registration"
                                        .into(),
                                )
                            })?;
                        bind.bind_on(&registration).await?;
                    }
                    if let Some(stop) = held_stop() {
                        return Err(stop);
                    }
                    let created = host_runtime
                        .materialize(
                            Arc::clone(&transaction.session_service),
                            req,
                            route,
                            transaction.actor_witness_slot().clone(),
                        )
                        .await?
                        .map_err(MobError::SessionError)?;
                    // The member is built but not yet published, and its
                    // first turn is deferred: the host checks the actual
                    // surface before anything can use it. This check
                    // completes the actor creation entered above, under the
                    // same owner: it settles that entered creation (a
                    // refusal discards the created actor through the abort
                    // below) and is not a fresh admission, so no held bound
                    // is checked between the creation and it.
                    if let Some((hook, identity)) = surface_check {
                        super::registration_hook::verify_member_surface(
                            &host_runtime,
                            &hook,
                            transaction.session_service.as_ref(),
                            &created.session_id,
                            &identity,
                            Some(refusals),
                        )
                        .await?;
                    }
                    Ok(created)
                }
                .await
            };
            let create_result = match create_result {
                Ok(result) if revivable => transaction
                    .commit_revivable_session_lifecycle()
                    .await
                    .map(|()| result),
                result => result,
            };
            match create_result {
                Ok(result) => {
                    if let Err(payload) = result_tx.send(Ok((result, transaction))) {
                        let Ok((_result, transaction)) = payload else {
                            tracing::error!(
                                %session_id,
                                "successful actor create sender returned an impossible error payload"
                            );
                            return;
                        };
                        if let Err(error) = transaction.abort().await {
                            tracing::error!(
                                %session_id,
                                %error,
                                "detached successful actor create cleanup failed"
                            );
                        }
                    }
                }
                Err(materialization_error) => {
                    // This branch also covers a lifecycle-commit failure
                    // after actor creation succeeded. Do not return that
                    // failure until the exact witnessed actor and Prepared+B
                    // materialization have been cleaned up.
                    let cleanup = transaction.abort().await;
                    #[cfg(test)]
                    let cleanup = if OWNED_CREATE_ABORT_FAILURE_TEST_HOOKS
                        .lock()
                        .expect("owned create abort failure hook")
                        .remove(&session_id)
                    {
                        cleanup.and(Err(MobError::Internal(
                            "test-forced owned create abort failure".into(),
                        )))
                    } else {
                        cleanup
                    };
                    // A restored member's host refusal is settled here, after
                    // the transaction's own abort: see
                    // `settle_restored_member_refusal`. Every other failure,
                    // and every failure of a new member, keeps today's answer.
                    let (materialization_error, cleanup) =
                        match (restored, refusals.refused(), asked) {
                            (Some(restored), Some(call), Some(asked)) => {
                                settle_restored_member_refusal(
                                    restored,
                                    call,
                                    asked,
                                    materialization_error,
                                    cleanup,
                                )
                                .await
                            }
                            _ => (materialization_error, cleanup),
                        };
                    let error = match (materialization_error, cleanup) {
                        // Preserve the service's typed build failure once
                        // exact volatile cleanup is proven. Callers can then
                        // project the class without parsing display text.
                        (materialization_error, Ok(())) => materialization_error,
                        // A held setup stopped at its bound carries no build
                        // diagnostics: it keeps its typed failure, with the
                        // abort's cleanup error in it.
                        (MobError::HeldSpawnExpired { member, cleanup: None }, Err(cleanup_error)) => {
                            MobError::HeldSpawnExpired {
                                member,
                                cleanup: Some(Box::new(cleanup_error)),
                            }
                        }
                        (MobError::HeldSpawnAborted { member, cleanup: None }, Err(cleanup_error)) => {
                            MobError::HeldSpawnAborted {
                                member,
                                cleanup: Some(Box::new(cleanup_error)),
                            }
                        }
                        (materialization_error, Err(cleanup_error)) => {
                            // Build diagnostics may contain host-local command
                            // stderr or backend detail. Keep both diagnostics
                            // in the owning host log; callers get only a
                            // sanitized uncertainty message.
                            tracing::error!(
                                %session_id,
                                materialization_detail = %materialization_error,
                                cleanup_detail = %cleanup_error,
                                "actor materialization and exact cleanup both failed"
                            );
                            MobError::Internal(
                                "actor materialization failed and exact actor/materialization cleanup also failed; inspect host logs"
                                    .to_string(),
                            )
                        }
                    };
                    let _ = result_tx.send(Err(error));
                }
            }
        }));
        result_rx.await.map_err(|error| {
            MobError::Internal(format!(
                "owned actor create for '{wait_session_id}' ended without a result: {error}"
            ))
        })?
    }

    /// Commit the lifecycle half of a typed Revivable materialization while
    /// this transaction still owns Prepared+B. Actor creation alone is not a
    /// completed restore: the session owner must certify the exact shared
    /// RuntimeStore authority and the runtime must cross Retired -> Idle
    /// before generic attachment publication can proceed.
    async fn commit_revivable_session_lifecycle(&mut self) -> Result<(), MobError> {
        let commit_lease = self
            .prepared_mut()?
            .acquire_archived_resume_commit_lease()
            .await
            .map_err(|error| {
                MobError::Internal(format!(
                    "failed to acquire exact archived-resume commit lease for '{}': {error}",
                    self.session_id
                ))
            })?;
        let mut authorized_lease = self
            .session_service
            .authorize_revivable_retired_session(&self.session_id, commit_lease)
            .await
            .map_err(|error| {
                MobError::Internal(format!(
                    "failed to authorize revived durable session '{}' against the shared RuntimeStore: {error}",
                    self.session_id
                ))
            })?;
        authorized_lease
            .reset_retired_runtime()
            .await
            .map(|_| ())
            .map_err(|error| {
                MobError::Internal(format!(
                    "failed to reset revived durable session '{}' to idle: {error}",
                    self.session_id
                ))
            })
    }

    /// Run the complete local prepare -> attach -> operation publication in a
    /// process-owned task that retains Prepared+B and every intermediate M
    /// lease across startup recovery and the durable lifecycle write.
    ///
    /// The returned transaction remains armed with exact committed-attachment
    /// rollback until the caller publishes the spawn receipt via `commit`.
    /// Thus cancellation both before and after oneshot delivery retires the
    /// serving attachment before discarding its exact actor.
    pub(super) async fn prepare_and_commit_runtime_attachment_and_operation_owned(
        self,
        adapter: Arc<MeerkatMachine>,
        workgraph_service: Option<meerkat::WorkGraphService>,
        runtime_sessions: Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
        missing_live_revival: bool,
        prepared_operation: super::ops_adapter::PreparedMemberProvisionOperation,
        held: bool,
    ) -> Result<
        (
            Arc<RuntimeSessionState>,
            super::ops_adapter::CommittedMemberProvisionOperation,
            Self,
        ),
        MobError,
    > {
        let cleanup_spawner = self.cleanup_spawner.clone();
        let session_id = self.session_id.clone();
        let wait_session_id = session_id.clone();
        let (result_tx, result_rx) = oneshot::channel();
        // The owner outlives a caller whose own future is dropped: it holds
        // a work guard from here to its end.
        let work_guard = self.work_guards.take("attachment_commit_owner");
        cleanup_spawner.spawn_detached(work_guard.settled_after(async move {
            let mut transaction = self;
            // Teardowns handed off while B is still held. They are adopted by
            // the transaction below and joined only after B is released.
            let mut teardowns = PendingAttachmentTeardowns::new();
            let commit_result = async {
                let actor_witness = transaction.actor_witness()?;
                let published_actor = actor_witness.clone();
                let served_actor = actor_witness.clone();
                let session_service = Arc::clone(&transaction.session_service);
                // B has been held since before machine preparation, so an old
                // attachment's cleanup cannot mutate this slot while we select
                // the exact A witness to replace. The replacement receives a
                // fresh attachment-local queue; A's queued work never moves.
                let replaced_state = if missing_live_revival {
                    let state = runtime_sessions.read().await.get(&session_id).cloned();
                    if let Some(state) = state.as_ref()
                        && (!state.attachment_is_active(state.witness())
                            || state.cleanup_scheduled()
                            || !state.queued_turn_owner.is_owned_by(state.witness()))
                    {
                        return Err(MobError::Internal(format!(
                            "missing-live replacement for '{session_id}' found a stale sidecar that no longer owns active queue plumbing"
                        )));
                    }
                    state
                } else {
                    None
                };
                let (candidate, pending) = {
                    let (prepared, boundary) = transaction.prepared_and_boundary_mut()?;
                    prepare_prepared_runtime_session_state(
                        prepared,
                        actor_witness,
                        session_service,
                        Arc::clone(&adapter),
                        workgraph_service,
                        Arc::clone(&runtime_sessions),
                        boundary,
                        &mut teardowns,
                    )
                    .await?
                };
                let committed_operation_slot = Arc::new(StdMutex::new(None));
                let callback_slot = Arc::clone(&committed_operation_slot);
                let committed_state = match transaction.boundary.as_mut() {
                    Some(boundary) => {
                        commit_pending_runtime_session_state_with_teardown_custody(
                            &adapter,
                            &session_id,
                            &runtime_sessions,
                            candidate,
                            replaced_state.as_ref(),
                            pending,
                            boundary,
                            &mut teardowns,
                            move |_| {
                                // A member held before its publication may
                                // have been closed through its session service
                                // meanwhile. Its registry revokes the actor's
                                // incarnation before removing or replacing it
                                // (a public discard revokes first), so a
                                // revoked incarnation observed here, at the
                                // final serving commit under M, refuses the
                                // member before it serves. This is an early
                                // observation, not a lock: a close that revokes
                                // after it is caught by the check once the
                                // commit has returned, below.
                                if held && !published_actor.is_live() {
                                    return Err(MobError::Internal(format!(
                                        "member '{}' was closed before its publication",
                                        published_actor.session_id()
                                    )));
                                }
                                #[cfg(test)]
                                if held
                                    && let Some(hook) = HELD_FINAL_COMMIT_TEST_HOOKS
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                                        .remove(published_actor.session_id())
                                {
                                    hook();
                                }
                                let committed = prepared_operation.commit()?;
                                *callback_slot
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                    Some(committed);
                                Ok(())
                            },
                        )
                        .await?
                    }
                    None => {
                        return Err(MobError::Internal(format!(
                            "owned local attachment commit for '{session_id}' lost B"
                        )));
                    }
                };
                // Record rollback authority immediately after the attachment
                // becomes serving. Even an impossible callback/result
                // mismatch must retire this exact incarnation.
                transaction.committed_runtime_attachment =
                    Some((Arc::clone(&adapter), Arc::clone(&committed_state)));
                // A held member's actor must have stayed live through its
                // serving commit. Revocation is one-way, so an actor still
                // live now was live for the whole commit; one revoked by a
                // competing service close is refused here, and the error path
                // retires the exact attachment just committed and rolls back
                // its operation instead of returning a stale receipt.
                if held && !served_actor.is_live() {
                    return Err(MobError::Internal(format!(
                        "member '{}' was closed during its publication",
                        served_actor.session_id()
                    )));
                }
                let committed_operation = committed_operation_slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                    .ok_or_else(|| {
                        MobError::Internal(format!(
                            "attachment commit for '{session_id}' omitted its exact operation commit"
                        ))
                    })?;
                Ok::<_, MobError>((committed_state, committed_operation))
            }
            .await;
            // Scheduling is not settlement: whatever the inner future handed
            // off is now this transaction's retained custody.
            transaction.adopt_pending_attachment_teardowns(teardowns);

            match commit_result {
                Ok((committed_state, committed_operation)) => {
                    if let Err(payload) = result_tx.send(Ok((
                        committed_state,
                        committed_operation,
                        transaction,
                    ))) {
                        let Ok((_state, committed_operation, transaction)) = payload else {
                            tracing::error!(
                                %session_id,
                                "successful local attachment sender returned an impossible error payload"
                            );
                            return;
                        };
                        drop(committed_operation);
                        if let Err(error) = transaction.abort().await {
                            tracing::error!(
                                %session_id,
                                %error,
                                "detached successful local attachment cleanup failed"
                            );
                        }
                    }
                }
                Err(commit_error) => {
                    // The inner transaction future has already dropped any
                    // callback-staged operation before cleanup releases B.
                    let cleanup = transaction.abort().await;
                    let error = match cleanup {
                        Ok(()) => commit_error,
                        Err(cleanup_error) => MobError::Internal(format!(
                            "{commit_error}; exact actor/materialization cleanup also failed: {cleanup_error}"
                        )),
                    };
                    let _ = result_tx.send(Err(error));
                }
            }
        }));
        result_rx.await.map_err(|error| {
            MobError::Internal(format!(
                "owned local attachment transaction for '{wait_session_id}' ended without a result: {error}"
            ))
        })?
    }

    /// Consume the full host actor transaction into one process-owned
    /// prepare -> attach -> retained-publication transfer.
    ///
    /// B must never remain in an ambient caller while a Pending attachment or
    /// retained M lease can drop into ordinary post-stop cleanup. Keeping the
    /// transaction and every intermediate attachment lease in this one task
    /// closes that cancellation window; only the combined B+M publication
    /// lease crosses back to the host actor.
    pub(super) async fn prepare_host_runtime_publication_owned(
        self,
        adapter: Arc<MeerkatMachine>,
        runtime_sessions: Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
    ) -> Result<CommittedRuntimeSessionPublicationLease, MobError> {
        let cleanup_spawner = self.cleanup_spawner.clone();
        let session_id = self.session_id.clone();
        let wait_session_id = session_id.clone();
        let (result_tx, result_rx) = oneshot::channel();
        cleanup_spawner.spawn_detached(async move {
            let mut transaction = self;
            let mut teardowns = PendingAttachmentTeardowns::new();
            let prepare_result = async {
                let actor_witness = transaction.actor_witness()?;
                let session_service = Arc::clone(&transaction.session_service);
                let (candidate, pending) = {
                    let (prepared, boundary) = transaction.prepared_and_boundary_mut()?;
                    prepare_prepared_runtime_session_state(
                        prepared,
                        actor_witness.clone(),
                        session_service,
                        Arc::clone(&adapter),
                        None,
                        Arc::clone(&runtime_sessions),
                        boundary,
                        &mut teardowns,
                    )
                    .await?
                };

                if let Err(error) = adapter
                    .run_executor_attach_post_ensure_test_hook(&session_id)
                    .await
                {
                    let cleanup =
                        schedule_pending_attachment_teardown(pending, &mut teardowns);
                    return Err(MobError::Internal(match cleanup {
                        None => format!("pre-commit attachment hook failed: {error}"),
                        Some(cleanup_error) => format!(
                            "pre-commit attachment hook failed: {error}; exact pending-attachment teardown could not be handed off: {cleanup_error}"
                        ),
                    }));
                }

                let publication = commit_pending_runtime_session_state_for_publication(
                    &adapter,
                    &session_id,
                    actor_witness,
                    &runtime_sessions,
                    candidate,
                    pending,
                    transaction.boundary_slot_mut()?,
                    &mut teardowns,
                )
                .await?;
                transaction.commit();
                Ok::<_, MobError>(publication)
            }
            .await;
            transaction.adopt_pending_attachment_teardowns(teardowns);

            match prepare_result {
                Ok(publication) => {
                    // Receiver loss drops the combined B+M lease in this
                    // process-owned task, which starts exact cleanup without
                    // ever splitting the two authorities across tasks.
                    let _ = result_tx.send(Ok(publication));
                }
                Err(error) => {
                    let cleanup = transaction.abort().await;
                    let error = match cleanup {
                        Ok(()) => error,
                        Err(cleanup_error) => MobError::Internal(format!(
                            "{error}; exact actor/materialization cleanup also failed: {cleanup_error}"
                        )),
                    };
                    let _ = result_tx.send(Err(error));
                }
            }
        });
        result_rx.await.map_err(|error| {
            MobError::Internal(format!(
                "owned host attachment transfer for '{wait_session_id}' ended without a result: {error}"
            ))
        })?
    }

    /// Own the complete terminal cleanup for one transaction: the retained
    /// parts under B, then — only after this future has dropped B — every
    /// teardown that was handed off while B was held. The terminal settlement
    /// fact is recorded HERE, inside the owning task, before any observer can
    /// see the result: a dropped observer must not be able to erase or
    /// fabricate an owner settlement.
    #[allow(clippy::too_many_arguments)]
    async fn cleanup_owned_parts(
        session_id: SessionId,
        session_service: Arc<dyn MobSessionService>,
        prepared: Option<PreparedSessionMaterialization>,
        boundary: Option<RuntimeTurnFinalizationBoundaryLease>,
        actor_witness_slot: meerkat_session::LiveSessionActorWitnessSlot,
        committed_runtime_attachment: Option<(Arc<MeerkatMachine>, Arc<RuntimeSessionState>)>,
        pending_attachment_teardowns: PendingAttachmentTeardowns,
        settlement_ledger: Option<Arc<ProvisionSettlementLedger>>,
    ) -> Result<(), MobError> {
        // Every path inside this call releases B when its future completes.
        let retained = Self::cleanup_retained_parts_under_boundary(
            session_id.clone(),
            session_service,
            prepared,
            boundary,
            actor_witness_slot,
            committed_runtime_attachment,
            settlement_ledger.clone(),
        )
        .await;
        // B is released now, so the machine-owned teardowns that reacquire it
        // can be joined. Until they answer, nothing here is released.
        let mut teardown_errors = Vec::new();
        for teardown in pending_attachment_teardowns {
            if let Err(error) = teardown.wait().await {
                teardown_errors.push(format!(
                    "exact pending-attachment teardown for '{session_id}': {error}"
                ));
            }
        }
        let outcome = merge_owned_cleanup_outcome(&session_id, retained, teardown_errors);
        record_owned_cleanup_settlement(settlement_ledger.as_ref(), &outcome);
        outcome
    }

    #[allow(clippy::too_many_arguments)]
    async fn cleanup_retained_parts_under_boundary(
        session_id: SessionId,
        session_service: Arc<dyn MobSessionService>,
        mut prepared: Option<PreparedSessionMaterialization>,
        boundary: Option<RuntimeTurnFinalizationBoundaryLease>,
        actor_witness_slot: meerkat_session::LiveSessionActorWitnessSlot,
        committed_runtime_attachment: Option<(Arc<MeerkatMachine>, Arc<RuntimeSessionState>)>,
        settlement_ledger: Option<Arc<ProvisionSettlementLedger>>,
    ) -> Result<(), MobError> {
        let mut boundary = Some(boundary.ok_or_else(|| {
            MobError::Internal(format!(
                "actor cleanup for '{session_id}' lost its turn-finalization boundary"
            ))
        })?);
        boundary
            .as_ref()
            .expect("boundary inserted above")
            .require_session(&session_id)?;
        if let Some((adapter, state)) = committed_runtime_attachment {
            let attachment_witness = state.witness().clone();
            // Every failure below leaves this exact attachment retained. Hand
            // the caller the same witness-exact authority a successful receipt
            // would have carried, so the retry compensates this incarnation
            // and fails closed against any successor.
            let retain = |detail: String| {
                if let Some(ledger) = settlement_ledger.as_ref() {
                    ledger.record_retained_attachment(
                        &session_id,
                        ResumedMemberRollbackAuthority::new(Arc::clone(&state)),
                        detail,
                    );
                }
            };
            match adapter
                .prepare_executor_attachment_retirement_under_runtime_turn_boundary(
                    &attachment_witness,
                )
                .await
            {
                Ok(Some(retirement)) => {
                    // From this point the normal machine-owned unregister
                    // saga owns exact M. Keep the complete attachment-local
                    // assembly available, but fail admission closed until the
                    // saga has durably entered Draining, stopped the executor,
                    // and invoked canonical actor/sidecar cleanup.
                    let completion = match retirement.commit() {
                        Ok(completion) => completion,
                        Err(error) => {
                            state.mark_retirement_uncertain();
                            let detail = format!(
                                "actor transaction cleanup for '{session_id}' could not transfer exact attachment retirement: {error}"
                            );
                            retain(detail.clone());
                            return Err(MobError::Internal(detail));
                        }
                    };
                    state.mark_retirement_uncertain();
                    drop(boundary.take());
                    return match completion.wait().await {
                        Ok(true) => Ok(()),
                        Ok(false) => {
                            let detail = format!(
                                "actor transaction cleanup for '{session_id}' lost its exact attachment after retirement transfer"
                            );
                            retain(detail.clone());
                            Err(MobError::Internal(detail))
                        }
                        Err(error) => {
                            let detail = format!(
                                "actor transaction cleanup for '{session_id}' left exact attachment retirement uncertain: {error}"
                            );
                            retain(detail.clone());
                            Err(MobError::Internal(detail))
                        }
                    };
                }
                // A terminal runtime may already have completed the machine's
                // exact unregister saga before cancellation cleanup arrives.
                // If it is still present but Draining, join that exact saga
                // after releasing B instead of bypassing stop terminalization.
                Ok(None) if adapter.contains_session(&session_id).await => {
                    state.mark_retirement_uncertain();
                    drop(boundary.take());
                    return match adapter
                        .unregister_executor_attachment_if_current(&attachment_witness)
                        .await
                    {
                        Ok(true) => Ok(()),
                        Ok(false) => {
                            let detail = format!(
                                "actor transaction cleanup for '{session_id}' could not join its exact in-progress retirement"
                            );
                            retain(detail.clone());
                            Err(MobError::Internal(detail))
                        }
                        Err(error) => {
                            let detail = format!(
                                "actor transaction cleanup for '{session_id}' left exact in-progress retirement uncertain: {error}"
                            );
                            retain(detail.clone());
                            Err(MobError::Internal(detail))
                        }
                    };
                }
                Ok(None) => {}
                Err(error) => {
                    state.mark_retirement_uncertain();
                    drop(boundary.take());
                    let detail = format!(
                        "actor transaction cleanup for '{session_id}' could not prepare exact attachment retirement; actor and sidecar were preserved fail-closed: {error}"
                    );
                    retain(detail.clone());
                    return Err(MobError::Internal(detail));
                }
            }
        }
        let errors = Self::discard_actor_then_roll_back_after_boundary(
            &session_id,
            session_service.as_ref(),
            &actor_witness_slot,
            boundary.take(),
            prepared.as_mut(),
        )
        .await;
        if errors.is_empty() {
            Ok(())
        } else {
            Err(MobError::Internal(format!(
                "actor transaction cleanup for '{session_id}' failed: {}",
                errors.join("; ")
            )))
        }
    }

    /// Settle the transaction's exact live actor and prepared materialization
    /// in the lock order a concurrent raw unregister also takes: discard the
    /// actor while still holding the turn-finalization boundary (B), release
    /// B, then roll back through the ordinary rollback. That rollback takes
    /// the session's live lifecycle lease and mutation gate, and its
    /// canonical unregister saga takes B in its surface cleanup.
    ///
    /// Rolling back while still holding B would wait for that lease while a
    /// raw unregister's saga holds it into its own surface cleanup, waiting
    /// for B. Between the release and the rollback the prepared claim is
    /// still the session's current claim, so no other materialization is
    /// admitted. A raw unregister that removed the registration meanwhile,
    /// or a re-registration after it, is not this claim's: the rollback then
    /// answers `Ok(false)`, which is no rollback effect, not a failure.
    async fn discard_actor_then_roll_back_after_boundary(
        session_id: &SessionId,
        session_service: &dyn MobSessionService,
        actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
        boundary: Option<RuntimeTurnFinalizationBoundaryLease>,
        prepared: Option<&mut PreparedSessionMaterialization>,
    ) -> Vec<String> {
        let mut errors = Vec::new();
        if let Some(actor_witness) = actor_witness_slot.witness() {
            match session_service
                .discard_live_session_actor_under_runtime_turn_boundary(&actor_witness)
                .await
            {
                Ok(_) | Err(SessionError::NotFound { .. }) => {}
                Err(error) => errors.push(format!("exact live actor discard: {error}")),
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        run_owned_cleanup_pause(session_id, OwnedCleanupPause::ActorDiscardedUnderBoundary).await;
        drop(boundary);
        #[cfg(any(test, feature = "test-support"))]
        run_owned_cleanup_pause(session_id, OwnedCleanupPause::BoundaryReleased).await;
        if let Some(prepared) = prepared {
            match prepared.rollback_now().await {
                Ok(true) => {}
                Ok(false) => tracing::debug!(
                    %session_id,
                    "no current claim: raw unregister or re-registration in the released window"
                ),
                Err(error) => errors.push(format!("prepared materialization rollback: {error}")),
            }
        }
        errors
    }

    /// Await the exact owner-side cleanup of every part this transaction still
    /// holds.
    ///
    /// Returning from this call IS the settlement observation: `Ok` means the
    /// owner task proved release, `Err` means the resources are retained. When
    /// a settlement ledger is attached, both outcomes are recorded there, so a
    /// caller that only sees the error still learns which one happened.
    pub(super) async fn abort(mut self) -> Result<(), MobError> {
        let session_id = self.session_id.clone();
        let session_service = Arc::clone(&self.session_service);
        let prepared = self.prepared.take();
        let boundary = self.boundary.take();
        let actor_witness_slot = self.actor_witness_slot.clone();
        let committed_runtime_attachment = self.committed_runtime_attachment.take();
        let pending_attachment_teardowns = std::mem::take(&mut self.pending_attachment_teardowns);
        let settlement_ledger = self.settlement_ledger.take();
        let cleanup_spawner = self.cleanup_spawner.clone();
        let (result_tx, result_rx) = oneshot::channel();
        // The abort's owner holds a work guard of its own from here to its
        // end; the guard this transaction carried ends with the hand-over,
        // after the owner's is taken.
        let work_guard = self.work_guards.take("actor_transaction_abort_owner");
        if let Some(carried) = self.work_guard.take() {
            carried.settle();
        }
        cleanup_spawner.spawn_detached(work_guard.settled_after(async move {
            // The owner both performs the cleanup and publishes its terminal
            // fact. The observer below never writes settlement.
            let result = Self::cleanup_owned_parts(
                session_id,
                session_service,
                prepared,
                boundary,
                actor_witness_slot,
                committed_runtime_attachment,
                pending_attachment_teardowns,
                settlement_ledger,
            )
            .await;
            let _ = result_tx.send(result);
        }));
        self.armed = false;
        match result_rx.await {
            Ok(result) => result,
            // Channel closure is not a settlement: the owner task's outcome
            // was never observed here, so this observer reports an error and
            // publishes no fact of its own.
            Err(error) => Err(MobError::Internal(format!(
                "owned actor materialization abort ended without a result: {error}"
            ))),
        }
    }

    pub(super) fn commit(&mut self) {
        self.committed_runtime_attachment.take();
        self.armed = false;
        // Committed: nothing is left for this transaction to clean up.
        if let Some(carried) = self.work_guard.take() {
            carried.settle();
        }
    }
}

#[cfg(feature = "runtime-adapter")]
impl Drop for PreparedServiceActorTransaction {
    fn drop(&mut self) {
        // The guard this transaction carried: settled here when nothing is
        // left to clean up, otherwise moved into the detached cleanup below
        // and settled at that cleanup's end.
        let carried_work_guard = self.work_guard.take();
        if !self.armed {
            if let Some(carried) = carried_work_guard {
                carried.settle();
            }
            return;
        }
        self.armed = false;
        let session_id = self.session_id.clone();
        let session_service = Arc::clone(&self.session_service);
        let prepared = self.prepared.take();
        let boundary = self.boundary.take();
        let actor_witness_slot = self.actor_witness_slot.clone();
        let committed_runtime_attachment = self.committed_runtime_attachment.take();
        let pending_attachment_teardowns = std::mem::take(&mut self.pending_attachment_teardowns);
        let settlement_ledger = self.settlement_ledger.take();
        if let Some(ledger) = settlement_ledger.as_ref() {
            // Cancellation cleanup runs in a detached owner task. At THIS
            // instant nothing is settled, and the observing caller may return
            // before the task finishes, so the attempt is recorded as
            // retained-uncertain rather than optimistically released.
            ledger.record_retained(format!(
                "cancelled actor materialization cleanup for '{}' was detached without an awaited settlement",
                self.session_id
            ));
        }
        let cleanup = async move {
            if let Err(error) = PreparedServiceActorTransaction::cleanup_owned_parts(
                session_id.clone(),
                session_service,
                prepared,
                boundary,
                actor_witness_slot,
                committed_runtime_attachment,
                pending_attachment_teardowns,
                settlement_ledger,
            )
            .await
            {
                tracing::error!(
                    %session_id,
                    %error,
                    "cancelled actor materialization cleanup failed"
                );
            }
            if let Some(carried) = carried_work_guard {
                carried.settle();
            }
        };
        self.cleanup_spawner.spawn_detached(cleanup);
    }
}

#[cfg(feature = "runtime-adapter")]
fn same_runtime_attachment(
    current: &Arc<RuntimeSessionState>,
    expected: &Arc<RuntimeSessionState>,
) -> bool {
    current.witness() == expected.witness()
}

/// Reversible publication of pending sidecar B into the logical session slot.
/// The slot may be empty (ordinary attach) or owned by the exact stale
/// sidecar A selected by MissingLive preparation. B remains non-admitting
/// until the machine commit callback activates it; Drop restores A if any
/// later commit step fails.
#[cfg(feature = "runtime-adapter")]
struct StagedRuntimeSessionMapPublication<'a> {
    sessions: &'a mut HashMap<SessionId, Arc<RuntimeSessionState>>,
    session_id: SessionId,
    previous: Option<Arc<RuntimeSessionState>>,
    candidate: Arc<RuntimeSessionState>,
    armed: bool,
}

#[cfg(feature = "runtime-adapter")]
impl<'a> StagedRuntimeSessionMapPublication<'a> {
    fn validate_stage(
        sessions: &HashMap<SessionId, Arc<RuntimeSessionState>>,
        session_id: &SessionId,
        expected_previous: Option<&Arc<RuntimeSessionState>>,
    ) -> Result<(), MobError> {
        match (sessions.get(session_id), expected_previous) {
            (None, None) => {}
            (Some(current), Some(expected)) if Arc::ptr_eq(current, expected) => {}
            (Some(current), _) => {
                return Err(MobError::Internal(format!(
                    "runtime sidecar slot for session '{session_id}' is owned by unexpected attachment {:?}",
                    current.witness()
                )));
            }
            (None, Some(expected)) => {
                return Err(MobError::Internal(format!(
                    "runtime sidecar slot for session '{session_id}' lost expected attachment {:?} before replacement",
                    expected.witness()
                )));
            }
        }
        Ok(())
    }

    fn stage_validated(
        sessions: &'a mut HashMap<SessionId, Arc<RuntimeSessionState>>,
        session_id: &SessionId,
        candidate: Arc<RuntimeSessionState>,
    ) -> Self {
        let previous = sessions.insert(session_id.clone(), Arc::clone(&candidate));
        Self {
            sessions,
            session_id: session_id.clone(),
            previous,
            candidate,
            armed: true,
        }
    }

    fn finalize(mut self) {
        self.armed = false;
    }
}

#[cfg(feature = "runtime-adapter")]
impl Drop for StagedRuntimeSessionMapPublication<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if !self
            .sessions
            .get(&self.session_id)
            .is_some_and(|current| Arc::ptr_eq(current, &self.candidate))
        {
            return;
        }
        match self.previous.take() {
            Some(previous) => {
                self.sessions.insert(self.session_id.clone(), previous);
            }
            None => {
                self.sessions.remove(&self.session_id);
            }
        }
    }
}

/// Exact host-side publication transaction retained after machine attachment
/// commit and consumed only when durable residency publication succeeds.
/// Abort owns volatile quiescence only: a durably-created session document is
/// preserved for discovery/resume after cancellation or an ambiguous response.
#[cfg(feature = "runtime-adapter")]
#[must_use = "committed runtime publication must be committed or aborted"]
pub(super) struct CommittedRuntimeSessionPublicationLease {
    session_id: SessionId,
    state: Arc<RuntimeSessionState>,
    cleanup_spawner: meerkat_runtime::RuntimeCleanupTaskSpawner,
    machine_lease: Option<meerkat_runtime::CommittedRuntimeExecutorAttachmentPublicationLease>,
    boundary: Option<RuntimeTurnFinalizationBoundaryLease>,
    armed: bool,
}

#[cfg(feature = "runtime-adapter")]
impl CommittedRuntimeSessionPublicationLease {
    async fn abort_after_publication_failure(self, original: String) -> MobError {
        match self.abort().await {
            Ok(()) => MobError::Internal(original),
            Err(cleanup_error) => MobError::Internal(format!(
                "{original}; exact host publication cleanup also failed: {cleanup_error}"
            )),
        }
    }

    async fn abort_owned_parts(
        session_id: SessionId,
        state: Arc<RuntimeSessionState>,
        machine_lease: Option<meerkat_runtime::CommittedRuntimeExecutorAttachmentPublicationLease>,
        boundary: Option<RuntimeTurnFinalizationBoundaryLease>,
    ) -> Result<(), MobError> {
        let boundary = boundary.ok_or_else(|| {
            MobError::Internal(format!(
                "committed publication abort for '{session_id}' lost B"
            ))
        })?;
        boundary.require_session(&session_id)?;
        let Some(machine_lease) = machine_lease else {
            state.mark_retirement_uncertain();
            drop(boundary);
            return Err(MobError::Internal(format!(
                "committed publication abort for '{session_id}' lost exact M authority; actor and sidecar were preserved fail-closed"
            )));
        };
        let completion = match machine_lease.begin_abort() {
            Ok(completion) => completion,
            Err(error) => {
                state.mark_retirement_uncertain();
                drop(boundary);
                return Err(MobError::Internal(format!(
                    "committed publication abort for '{session_id}' could not transfer exact attachment retirement; actor and sidecar were preserved fail-closed: {error}"
                )));
            }
        };
        // The exact M authority now belongs to canonical unregister. Keep the
        // attachment-local assembly intact and non-admitting while its result
        // is unknown; queued contexts are cleared only by post-stop cleanup.
        state.mark_retirement_uncertain();
        drop(boundary);
        match completion.wait().await {
            Ok(true) => Ok(()),
            Ok(false) => Err(MobError::Internal(format!(
                "committed publication abort for '{session_id}' lost its exact attachment after retirement transfer"
            ))),
            Err(error) => Err(MobError::Internal(format!(
                "committed publication abort for '{session_id}' left exact attachment retirement uncertain: {error}"
            ))),
        }
    }

    /// Boot-revival-only predecessor fence. The exact attachment remains
    /// pending and retains the machine mutation gate while the recovered
    /// driver's old request set is durably abandoned without publishing a
    /// replacement-generated terminal.
    pub(super) async fn abandon_recovered_predecessor_inputs(&mut self) -> Result<usize, MobError> {
        let machine_lease = self.machine_lease.as_mut().ok_or_else(|| {
            MobError::Internal(format!(
                "recovered host publication for '{}' lost exact attachment authority before predecessor abandonment",
                self.session_id
            ))
        })?;
        machine_lease
            .abandon_recovered_predecessor_inputs()
            .await
            .map_err(|error| {
                MobError::Internal(format!(
                    "recovered host publication for '{}' could not abandon predecessor inputs: {error}",
                    self.session_id
                ))
            })
    }

    /// Publish the exact attachment sidecar and host residency under the same
    /// retained machine mutation gate, then release the runtime loop to serve.
    pub(super) async fn commit_serving_with_residency(
        self,
        residency_update: meerkat_runtime::meerkat_machine::MemberResidencyUpdate,
        incarnation: meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
        tracked_turn_journal: Option<
            Arc<dyn meerkat_runtime::member_observation::TrackedTurnJournal>,
        >,
    ) -> Result<
        (
            Arc<RuntimeSessionState>,
            meerkat_runtime::meerkat_machine::MemberResidencyPublication,
        ),
        MobError,
    > {
        let session_id = self.session_id.clone();
        let cleanup_spawner = self.cleanup_spawner.clone();
        let (result_tx, result_rx) = oneshot::channel();
        cleanup_spawner.spawn_detached(async move {
            let result = self
                .commit_serving_with_residency_owned(
                    residency_update,
                    incarnation,
                    tracked_turn_journal,
                )
                .await;
            // If the ambient host task was cancelled, a successful final
            // publication remains serving. Durable host authority was already
            // committed before this seam, and aborting here would resurrect
            // the exact delayed-publication ABA this transaction prevents.
            let _ = result_tx.send(result);
        });
        result_rx.await.map_err(|error| {
            MobError::Internal(format!(
                "owned final host publication for '{session_id}' ended without a result: {error}"
            ))
        })?
    }

    async fn commit_serving_with_residency_owned(
        mut self,
        residency_update: meerkat_runtime::meerkat_machine::MemberResidencyUpdate,
        incarnation: meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
        tracked_turn_journal: Option<
            Arc<dyn meerkat_runtime::member_observation::TrackedTurnJournal>,
        >,
    ) -> Result<
        (
            Arc<RuntimeSessionState>,
            meerkat_runtime::meerkat_machine::MemberResidencyPublication,
        ),
        MobError,
    > {
        let Some(machine_lease) = self.machine_lease.as_mut() else {
            let original = format!(
                "committed host publication for '{}' lost exact M authority",
                self.session_id
            );
            return Err(self.abort_after_publication_failure(original).await);
        };
        if !self.state.attachment_is_pending(machine_lease.witness()) {
            let original = format!(
                "host sidecar for '{}' was not pending at final publication",
                self.session_id
            );
            return Err(self.abort_after_publication_failure(original).await);
        }
        let state = Arc::clone(&self.state);
        let activation = Arc::clone(&state);
        let mut staged_activation = None;
        let Some(machine_lease) = self.machine_lease.as_mut() else {
            let original = format!(
                "host publication for '{}' lost exact M authority before commit",
                self.session_id
            );
            return Err(self.abort_after_publication_failure(original).await);
        };
        let commit = machine_lease
            .commit_with_member_residency(
                residency_update,
                incarnation,
                tracked_turn_journal,
                |witness| {
                    staged_activation = activation.stage_attachment_activation(witness);
                    staged_activation.as_ref().map(|_| ()).ok_or_else(|| {
                        meerkat_runtime::RuntimeDriverError::Internal(format!(
                            "sidecar for session '{}' could not activate at host residency publication",
                            witness.session_id()
                        ))
                    })
                },
            )
            .await;
        let (witness, residency_publication) = match commit {
            Ok(committed) => committed,
            Err(error) => {
                // Restore Active -> Pending synchronously while the exact
                // machine lease still retains M, before exact abort begins.
                drop(staged_activation);
                return Err(self
                    .abort_after_publication_failure(error.to_string())
                    .await);
            }
        };
        let Some(staged_activation) = staged_activation.take() else {
            let original = format!(
                "host publication for '{}' committed without exact sidecar activation",
                self.session_id
            );
            return Err(self.abort_after_publication_failure(original).await);
        };
        staged_activation.finalize();
        debug_assert!(state.attachment_is_active(&witness));
        self.machine_lease.take();
        self.boundary.take();
        self.armed = false;
        Ok((state, residency_publication))
    }

    pub(super) async fn abort(self) -> Result<(), MobError> {
        let mut this = self;
        let session_id = this.session_id.clone();
        let state = Arc::clone(&this.state);
        let machine_lease = this.machine_lease.take();
        let boundary = this.boundary.take();
        let cleanup_spawner = this.cleanup_spawner.clone();
        let (result_tx, result_rx) = oneshot::channel();
        cleanup_spawner.spawn_detached(async move {
            let result = Self::abort_owned_parts(session_id, state, machine_lease, boundary).await;
            let _ = result_tx.send(result);
        });
        this.armed = false;
        result_rx.await.map_err(|error| {
            MobError::Internal(format!(
                "owned committed host publication abort ended without a result: {error}"
            ))
        })?
    }
}

#[cfg(feature = "runtime-adapter")]
impl Drop for CommittedRuntimeSessionPublicationLease {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let session_id = self.session_id.clone();
        let state = Arc::clone(&self.state);
        let machine_lease = self.machine_lease.take();
        let boundary = self.boundary.take();
        self.cleanup_spawner.spawn_detached(async move {
            if let Err(error) =
                Self::abort_owned_parts(session_id.clone(), state, machine_lease, boundary).await
            {
                tracing::error!(
                    %session_id,
                    %error,
                    "cancelled committed host publication cleanup failed"
                );
            }
        });
    }
}

#[cfg(feature = "runtime-adapter")]
/// Exact teardown completions retained by one owner while it still holds the
/// turn-finalization boundary. Every entry is a teardown that has been handed
/// to the process-owned cleanup runtime but NOT yet observed.
#[cfg(feature = "runtime-adapter")]
pub(super) type PendingAttachmentTeardowns =
    Vec<meerkat_runtime::PendingExecutorAttachmentAbortCompletion>;

/// Hand one pending attachment to its process-owned teardown while KEEPING the
/// exact completion.
///
/// The teardown reacquires the turn-finalization boundary, so it cannot be
/// awaited here. Retaining the completion is what makes the difference between
/// "cleanup was scheduled" and "cleanup settled" observable: the owner joins
/// these after releasing B and only then may report a release.
/// Merge the boundary-held cleanup result with the joined teardown outcomes.
///
/// A teardown failure is never absorbed by a successful retained-parts
/// cleanup: the transaction only released everything when BOTH halves
/// answered `Ok`.
#[cfg(feature = "runtime-adapter")]
fn merge_owned_cleanup_outcome(
    session_id: &SessionId,
    retained: Result<(), MobError>,
    teardown_errors: Vec<String>,
) -> Result<(), MobError> {
    match (retained, teardown_errors.is_empty()) {
        (Ok(()), true) => Ok(()),
        (Ok(()), false) => Err(MobError::Internal(format!(
            "actor transaction cleanup for '{session_id}' released its retained parts but its exact pending-attachment teardown did not settle: {}",
            teardown_errors.join("; ")
        ))),
        (Err(error), true) => Err(error),
        (Err(error), false) => Err(MobError::Internal(format!(
            "{error}; exact pending-attachment teardown also did not settle: {}",
            teardown_errors.join("; ")
        ))),
    }
}

/// Publish one owner's terminal cleanup fact.
///
/// Only the task that performed the cleanup calls this, and it calls it BEFORE
/// handing the result to any observer. A release is recorded only for a fully
/// settled cleanup, which now includes every joined teardown.
#[cfg(feature = "runtime-adapter")]
fn record_owned_cleanup_settlement(
    settlement_ledger: Option<&Arc<ProvisionSettlementLedger>>,
    outcome: &Result<(), MobError>,
) {
    let Some(ledger) = settlement_ledger else {
        return;
    };
    match outcome {
        Ok(()) => ledger.record_owner_release(),
        Err(error) => ledger.record_retained(error.to_string()),
    }
}

/// How a retained exact attachment stands against the machine when a
/// compensation retry arrives.
///
/// The machine hides a serving projection as soon as its unregister saga
/// enters Draining, so "no current witness" is NOT proof that the exact
/// incarnation is gone — and it is never proof that a successor took over.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetainedAttachmentConvergence {
    /// Our exact attachment is still the serving projection.
    ServingExact,
    /// Ours is no longer projected, but the machine still holds this session:
    /// its exact unregister saga is in flight. The retry joins that saga
    /// instead of pretending authority was lost.
    JoinInFlightRetirement,
    /// The machine holds nothing for this session; the exact attachment is
    /// already gone and only durable convergence remains.
    AlreadyRetired,
    /// A different incarnation serves this session. Compensation refuses; a
    /// successor is never removed by a predecessor's retained custody.
    SupersededByNewerAttachment,
}

#[cfg(feature = "runtime-adapter")]
pub(super) fn classify_retained_attachment_convergence(
    current: Option<&RuntimeExecutorAttachmentWitness>,
    ours: &RuntimeExecutorAttachmentWitness,
    machine_holds_session: bool,
) -> RetainedAttachmentConvergence {
    match current {
        Some(current) if current == ours => RetainedAttachmentConvergence::ServingExact,
        Some(_) => RetainedAttachmentConvergence::SupersededByNewerAttachment,
        None if machine_holds_session => RetainedAttachmentConvergence::JoinInFlightRetirement,
        None => RetainedAttachmentConvergence::AlreadyRetired,
    }
}

#[cfg(feature = "runtime-adapter")]
fn schedule_pending_attachment_teardown(
    pending: PendingRuntimeExecutorAttachment,
    teardowns: &mut PendingAttachmentTeardowns,
) -> Option<MobError> {
    match pending.abort_under_runtime_turn_finalization_boundary_with_completion() {
        Ok(completion) => {
            teardowns.push(completion);
            None
        }
        Err(error) => Some(MobError::Internal(format!(
            "exact pending attachment teardown could not be handed off: {error}"
        ))),
    }
}

// Exact B + sidecar-map + pending-attachment publication boundary; the added
// argument is the retained teardown custody, which must not be hidden behind a
// bag that would let a caller forget to join it.
#[cfg(feature = "runtime-adapter")]
#[allow(clippy::too_many_arguments)]
pub(super) async fn commit_pending_runtime_session_state_for_publication(
    _adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    abort_actor_witness: meerkat_session::LiveSessionActorWitness,
    runtime_sessions: &Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
    candidate: Arc<RuntimeSessionState>,
    mut pending: PendingRuntimeExecutorAttachment,
    boundary: &mut Option<RuntimeTurnFinalizationBoundaryLease>,
    teardowns: &mut PendingAttachmentTeardowns,
) -> Result<CommittedRuntimeSessionPublicationLease, MobError> {
    boundary
        .as_ref()
        .ok_or_else(|| {
            MobError::Internal(format!(
                "runtime publication for '{session_id}' lost B before attachment commit"
            ))
        })?
        .require_session(session_id)?;
    if abort_actor_witness.session_id() != session_id {
        if let Some(error) = schedule_pending_attachment_teardown(pending, teardowns) {
            return Err(error);
        }
        return Err(MobError::Internal(format!(
            "live actor witness for '{}' cannot authorize host attachment publication for '{session_id}'",
            abort_actor_witness.session_id()
        )));
    }
    if !candidate.attachment_matches(pending.witness()) {
        if let Some(error) = schedule_pending_attachment_teardown(pending, teardowns) {
            return Err(error);
        }
        return Err(MobError::Internal(format!(
            "runtime sidecar candidate did not match pending host attachment for '{session_id}'"
        )));
    }
    if runtime_sessions.read().await.contains_key(session_id) {
        if let Some(error) = schedule_pending_attachment_teardown(pending, teardowns) {
            return Err(error);
        }
        return Err(MobError::Internal(format!(
            "runtime sidecar slot for '{session_id}' is already owned"
        )));
    }
    let cleanup_spawner = pending.cleanup_task_spawner();
    let machine_lease = match pending
        .try_commit_with_retained_publication_lease_under_runtime_turn_finalization_boundary()
        .await
    {
        Ok(lease) => lease,
        Err(error) => {
            let cleanup = schedule_pending_attachment_teardown(pending, teardowns);
            return Err(MobError::Internal(match cleanup {
                None => error.to_string(),
                Some(cleanup_error) => format!(
                    "{error}; exact pending host attachment cleanup could not be handed off: {cleanup_error}"
                ),
            }));
        }
    };
    let conflict = {
        let mut runtime_sessions = runtime_sessions.write().await;
        if runtime_sessions.contains_key(session_id) {
            true
        } else {
            runtime_sessions.insert(session_id.clone(), Arc::clone(&candidate));
            false
        }
    };
    if conflict {
        let cleanup = machine_lease
            .abort_under_runtime_turn_finalization_boundary()
            .await;
        return Err(MobError::Internal(match cleanup {
            Ok(_) => format!(
                "runtime sidecar slot for '{session_id}' changed before retained publication"
            ),
            Err(cleanup_error) => format!(
                "runtime sidecar slot for '{session_id}' changed before retained publication; exact attachment cleanup also failed: {cleanup_error}"
            ),
        }));
    }
    let boundary = boundary.take().ok_or_else(|| {
        MobError::Internal(format!(
            "runtime publication for '{session_id}' lost B at ownership transfer"
        ))
    })?;
    Ok(CommittedRuntimeSessionPublicationLease {
        session_id: session_id.clone(),
        state: candidate,
        cleanup_spawner,
        machine_lease: Some(machine_lease),
        boundary: Some(boundary),
        armed: true,
    })
}

/// Legacy shape for callers that do not track teardown settlement.
///
/// Any teardown started on a failure path is handed off and then DROPPED
/// unobserved, so this shape can never support a release claim. Owners that
/// report settlement must use
/// [`commit_pending_runtime_session_state_with_teardown_custody`] and join the
/// retained completions after releasing B.
#[cfg(feature = "runtime-adapter")]
#[allow(clippy::too_many_arguments)]
pub(super) async fn commit_pending_runtime_session_state(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    runtime_sessions: &Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
    candidate: Arc<RuntimeSessionState>,
    replaced_state: Option<&Arc<RuntimeSessionState>>,
    pending: PendingRuntimeExecutorAttachment,
    boundary: &mut RuntimeTurnFinalizationBoundaryLease,
    on_committed: impl FnOnce(&RuntimeExecutorAttachmentWitness) -> Result<(), MobError>,
) -> Result<Arc<RuntimeSessionState>, MobError> {
    let mut teardowns = PendingAttachmentTeardowns::new();
    commit_pending_runtime_session_state_with_teardown_custody(
        adapter,
        session_id,
        runtime_sessions,
        candidate,
        replaced_state,
        pending,
        boundary,
        &mut teardowns,
        on_committed,
    )
    .await
}

#[cfg(feature = "runtime-adapter")]
// This is the exact B + sidecar-map + pending-attachment commit boundary;
// a params bag would duplicate the transaction authority already carried here.
#[allow(clippy::too_many_arguments)]
pub(super) async fn commit_pending_runtime_session_state_with_teardown_custody(
    adapter: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    runtime_sessions: &Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
    candidate: Arc<RuntimeSessionState>,
    replaced_state: Option<&Arc<RuntimeSessionState>>,
    mut pending: PendingRuntimeExecutorAttachment,
    boundary: &mut RuntimeTurnFinalizationBoundaryLease,
    teardowns: &mut PendingAttachmentTeardowns,
    on_committed: impl FnOnce(&RuntimeExecutorAttachmentWitness) -> Result<(), MobError>,
) -> Result<Arc<RuntimeSessionState>, MobError> {
    boundary.require_session(session_id)?;
    if !candidate.attachment_matches(pending.witness()) {
        let abort_error = schedule_pending_attachment_teardown(pending, teardowns);
        return Err(MobError::Internal(match abort_error {
            Some(error) => format!(
                "runtime sidecar candidate did not match the pending attachment for session '{session_id}', and attachment abort failed: {error}"
            ),
            None => format!(
                "runtime sidecar candidate did not match the pending attachment for session '{session_id}'"
            ),
        }));
    }

    if !candidate.queued_turn_owner.is_owned_by(candidate.witness()) {
        let abort_error = schedule_pending_attachment_teardown(pending, teardowns);
        return Err(MobError::Internal(match abort_error {
            Some(error) => format!(
                "sidecar for '{session_id}' did not own its exact attachment-local queue, and attachment abort failed: {error}"
            ),
            None => {
                format!("sidecar for '{session_id}' did not own its exact attachment-local queue")
            }
        }));
    }
    if let Some(replaced) = replaced_state {
        if !replaced.attachment_is_active(replaced.witness()) || replaced.cleanup_scheduled() {
            let abort_error = schedule_pending_attachment_teardown(pending, teardowns);
            return Err(MobError::Internal(match abort_error {
                Some(error) => format!(
                    "missing-live sidecar replacement for '{session_id}' lost exact A attachment authority, and B abort failed: {error}"
                ),
                None => format!(
                    "missing-live sidecar replacement for '{session_id}' lost exact A attachment authority"
                ),
            }));
        }
    }

    // Publish non-admitting B while retaining the map guard and reversible A
    // snapshot through the machine's exact serving commit. Queued work remains
    // owned by A and is never transferred into B's attachment-local queue.
    let mut runtime_sessions_guard = runtime_sessions.write().await;
    if let Err(error) = StagedRuntimeSessionMapPublication::validate_stage(
        &runtime_sessions_guard,
        session_id,
        replaced_state,
    ) {
        drop(runtime_sessions_guard);
        let abort_error = schedule_pending_attachment_teardown(pending, teardowns);
        return Err(match abort_error {
            Some(abort_error) => MobError::Internal(format!(
                "{error}; exact attachment abort also failed: {abort_error}"
            )),
            None => error,
        });
    }
    // Validation and staging share the same write guard, so the slot cannot
    // change between the fallible check and reversible publication.
    let staged_map_publication = StagedRuntimeSessionMapPublication::stage_validated(
        &mut runtime_sessions_guard,
        session_id,
        Arc::clone(&candidate),
    );

    let activation = Arc::clone(&candidate);
    let mut staged_activation = None;
    let commit_result = pending
        .try_commit_with_under_runtime_turn_finalization_boundary(
            replaced_state.is_some(),
            |witness| {
                staged_activation = activation.stage_attachment_activation(witness);
                if staged_activation.is_none() {
                    return Err(meerkat_runtime::RuntimeDriverError::Internal(format!(
                        "runtime sidecar for session '{}' could not stage activation at exact attachment commit",
                        witness.session_id()
                    )));
                }
                on_committed(witness).map_err(|error| {
                    meerkat_runtime::RuntimeDriverError::Internal(error.to_string())
                })?;
                Ok(())
            },
        )
        .await;
    let committed = match commit_result {
        Ok(committed) => committed,
        Err(error) => {
            // Restore Active -> Pending before consuming the exact M lease in
            // abort. Any callback-owned RAII publication remains armed until
            // its caller observes this failure.
            drop(staged_activation);
            drop(staged_map_publication);
            drop(runtime_sessions_guard);
            if let Some(cleanup_error) = schedule_pending_attachment_teardown(pending, teardowns) {
                return Err(MobError::Internal(format!(
                    "{error}; exact attachment cleanup could not be handed off: {cleanup_error}"
                )));
            }
            // The teardown is now retained custody, not a settled release: the
            // caller joins it after releasing B before reporting anything.
            return Err(MobError::Internal(error.to_string()));
        }
    };
    let Some(staged_activation) = staged_activation.take() else {
        return Err(MobError::Internal(format!(
            "attachment commit for session '{session_id}' omitted exact sidecar activation"
        )));
    };
    if !candidate.attachment_is_active(&committed) {
        drop(staged_activation);
        drop(staged_map_publication);
        drop(runtime_sessions_guard);
        let cleanup_error = match adapter
            .prepare_executor_attachment_retirement_under_runtime_turn_boundary(&committed)
            .await
        {
            Ok(Some(retirement)) => retirement
                .commit_under_runtime_turn_finalization_boundary()
                .await
                .err(),
            Ok(None) => Some(meerkat_runtime::RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "committed attachment for session '{session_id}' changed before activation rollback"
                ),
            }),
            Err(error) => Some(error),
        };
        return Err(MobError::Internal(match cleanup_error {
            Some(error) => format!(
                "runtime sidecar for session '{session_id}' did not activate at attachment commit, and exact cleanup failed: {error}"
            ),
            None => format!(
                "runtime sidecar for session '{session_id}' did not activate at attachment commit"
            ),
        }));
    }
    staged_activation.finalize();
    staged_map_publication.finalize();
    drop(runtime_sessions_guard);
    Ok(candidate)
}

#[cfg(feature = "runtime-adapter")]
// Same reason as the commit boundary above: the teardown sink is explicit
// custody, not incidental configuration.
#[allow(clippy::too_many_arguments)]
pub(super) async fn prepare_prepared_runtime_session_state(
    prepared: &mut PreparedSessionMaterialization,
    actor_witness: meerkat_session::LiveSessionActorWitness,
    session_service: Arc<dyn MobSessionService>,
    adapter: Arc<MeerkatMachine>,
    workgraph_service: Option<meerkat::WorkGraphService>,
    runtime_sessions: Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
    boundary: &mut RuntimeTurnFinalizationBoundaryLease,
    teardowns: &mut PendingAttachmentTeardowns,
) -> Result<(Arc<RuntimeSessionState>, PendingRuntimeExecutorAttachment), MobError> {
    let session_id = prepared.session_id().clone();
    boundary.require_session(&session_id)?;
    let candidate_slot: Arc<StdMutex<Option<Arc<RuntimeSessionState>>>> =
        Arc::new(StdMutex::new(None));
    let factory_slot = Arc::clone(&candidate_slot);
    let executor_session_id = session_id.clone();
    let executor_adapter = Arc::clone(&adapter);
    let executor_runtime_sessions = Arc::clone(&runtime_sessions);
    let outcome = prepared
        .ensure_executor_attachment_under_runtime_turn_finalization_boundary(move |witness| {
            let state = Arc::new(RuntimeSessionState::for_attachment(witness, actor_witness));
            *factory_slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&state));
            Box::new(MobSessionRuntimeExecutor::new(
                session_service,
                executor_adapter,
                workgraph_service,
                executor_session_id,
                state,
                executor_runtime_sessions,
            ))
        })
        .await
        .map_err(|error| MobError::Internal(error.to_string()))?;
    let pending = match outcome {
        EnsureRuntimeExecutorAttachment::Pending(pending) => pending,
        EnsureRuntimeExecutorAttachment::Existing(witness) => {
            return Err(MobError::Internal(format!(
                "prepared session materialization unexpectedly found committed attachment {witness:?} for session '{session_id}'"
            )));
        }
    };
    let candidate = candidate_slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    let Some(candidate) = candidate else {
        let abort_error = schedule_pending_attachment_teardown(pending, teardowns);
        return Err(MobError::Internal(match abort_error {
            Some(error) => format!(
                "prepared executor factory did not publish an exact sidecar candidate for session '{session_id}', and attachment abort failed: {error}"
            ),
            None => format!(
                "prepared executor factory did not publish an exact sidecar candidate for session '{session_id}'"
            ),
        }));
    };
    Ok((candidate, pending))
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::session_turn_error_to_mob_error;

    /// A runtime refusal of a member's retained-run settle maps to a typed
    /// mob refusal. A registration that is gone, draining for its
    /// unregister or owing one, or whose store realm lost its fence (the
    /// runtime's stale-authority refusal) answers
    /// `MemberSessionNotLive`; one that needs a durability reload (its
    /// settlement's write failed, say) answers `MemberReloadRequired`; and
    /// an input of the run whose terminal is not readable yet answers the
    /// retryable `MemberInputTerminalNotYetReadable`. Any other refusal stays
    /// internal. RED before: only the absent registration was typed, and the
    /// rest were `MobError::Internal` text a host cannot branch on.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn the_retained_run_settle_answers_typed_mob_refusals() {
        use super::retained_run_settle_refusal;
        use crate::{AgentIdentity, MobError};
        use meerkat_runtime::RuntimeDriverError;
        let identity = AgentIdentity::from("w-1");
        let session_id = meerkat_core::types::SessionId::new();
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
        for (error, unregister_owed) in [
            (
                RuntimeDriverError::NotReady {
                    state: meerkat_runtime::RuntimeState::Destroyed,
                },
                false,
            ),
            (
                RuntimeDriverError::UnregisterInProgress { runtime_id },
                false,
            ),
            (
                RuntimeDriverError::UnregisterFinalizationOutcomeUnknown {
                    reason: "the unregister's final transition is staged".to_string(),
                },
                true,
            ),
            (
                RuntimeDriverError::ValidationFailed {
                    reason: "the teardown-only anchor".to_string(),
                },
                true,
            ),
            (
                RuntimeDriverError::StaleAuthority {
                    reason: "the session's store realm lost its fence".to_string(),
                },
                false,
            ),
        ] {
            let refusal = error.to_string();
            let mapped =
                retained_run_settle_refusal(error, &identity, session_id.clone(), unregister_owed);
            assert!(
                matches!(
                    &mapped,
                    MobError::MemberSessionNotLive { agent_identity, session_id: refused }
                        if agent_identity == &identity && refused == &session_id
                ),
                "{refusal} answers MemberSessionNotLive, not {mapped:?}"
            );
        }
        let reload = retained_run_settle_refusal(
            RuntimeDriverError::RecoveryRepairBlocked {
                evidence_digest: None,
                reason: "durability reload required".to_string(),
            },
            &identity,
            session_id.clone(),
            false,
        );
        assert!(
            matches!(
                &reload,
                MobError::MemberReloadRequired { member_id, reason }
                    if member_id == &identity && reason == "durability reload required"
            ),
            "a reload refusal answers MemberReloadRequired, not {reload:?}"
        );
        let input_id = meerkat_core::lifecycle::InputId::new();
        let unread = retained_run_settle_refusal(
            RuntimeDriverError::InputTerminalNotYetReadable {
                input_id: input_id.clone(),
                reason: "the input's stored row could not be read".to_string(),
            },
            &identity,
            session_id.clone(),
            false,
        );
        assert!(
            matches!(
                &unread,
                MobError::MemberInputTerminalNotYetReadable {
                    member_id,
                    input_id: unread_input,
                    reason,
                } if member_id == &identity
                    && unread_input == &input_id
                    && reason == "the input's stored row could not be read"
            ),
            "an input whose terminal is not readable yet answers the retryable \
             MemberInputTerminalNotYetReadable, not {unread:?}"
        );
        let other = retained_run_settle_refusal(
            RuntimeDriverError::ValidationFailed {
                reason: "not an unregister".to_string(),
            },
            &identity,
            session_id,
            false,
        );
        assert!(
            matches!(other, MobError::Internal(_)),
            "a validation failure of a registration that owes no unregister stays internal, \
             not {other:?}"
        );
    }

    /// A runtime refusal of a member's retained-run settle is mapped with the
    /// facts of the member's registration read after the refusal. An
    /// unregister that finished between the refusal and that read leaves no
    /// registration, as for a session never registered here, so its teardown
    /// anchor's validation refusal answers `MemberSessionNotLive`. A
    /// registration that stays and owes no unregister keeps that refusal
    /// internal. RED before: the read asked only whether an unregister was
    /// owed, which a finished one no longer is, so the refusal reached the
    /// host as `MobError::Internal` text.
    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn a_settle_refusal_read_after_the_unregister_finished_answers_not_live() {
        use super::retained_run_settle_refusal_after_read;
        use crate::{AgentIdentity, MobError};
        use meerkat_runtime::RuntimeDriverError;
        let identity = AgentIdentity::from("w-1");
        let machine = meerkat_runtime::MeerkatMachine::ephemeral();
        let anchor_refusal = || RuntimeDriverError::ValidationFailed {
            reason: "the teardown-only anchor".to_string(),
        };

        let gone = meerkat_core::types::SessionId::new();
        let refused = retained_run_settle_refusal_after_read(
            &machine,
            anchor_refusal(),
            &identity,
            gone.clone(),
        )
        .await;
        assert!(
            matches!(
                &refused,
                MobError::MemberSessionNotLive { agent_identity, session_id }
                    if agent_identity == &identity && session_id == &gone
            ),
            "a registration gone by the time of the read answers MemberSessionNotLive, not \
             {refused:?}"
        );

        let registered = meerkat_core::types::SessionId::new();
        machine
            .register_session(registered.clone())
            .await
            .expect("the session registers");
        let other = retained_run_settle_refusal_after_read(
            &machine,
            anchor_refusal(),
            &identity,
            registered,
        )
        .await;
        assert!(
            matches!(other, MobError::Internal(_)),
            "a validation failure of a registration that stays and owes no unregister stays \
             internal, not {other:?}"
        );
    }

    /// A retirement stage carries the runtime's repair-blocked refusal of a
    /// member reload as typed data, which the retirement maps to
    /// `MobError::MemberReloadRepairBlocked` for that session only; any other
    /// reload refusal maps as before.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn a_retire_maps_only_a_repair_blocked_reload_refusal_to_the_typed_error() {
        use super::{DurabilityReloadFailure, MemberSessionDisposalArc};
        use crate::MobError;
        use meerkat_core::service::SessionError;
        use meerkat_runtime::RuntimeDriverError;
        let session_id = meerkat_core::types::SessionId::new();
        let repair_blocked = || RuntimeDriverError::RecoveryRepairBlocked {
            evidence_digest: Some("digest".to_string()),
            reason: "commit outcome not reported".to_string(),
        };
        let carried =
            DurabilityReloadFailure::Refused(repair_blocked()).into_retire_error(&session_id);
        assert_eq!(
            carried.to_string(),
            format!(
                "durability-reload disposal failed for {session_id}: {}",
                repair_blocked()
            ),
            "the carrier keeps the reload failure's text"
        );
        match MemberSessionDisposalArc::map_runtime_retirement_error(&session_id, carried) {
            MobError::MemberReloadRepairBlocked {
                session_id: refused,
                reason,
                evidence_digest,
            } => {
                assert_eq!(refused, session_id);
                assert_eq!(reason, "commit outcome not reported");
                assert_eq!(evidence_digest.as_deref(), Some("digest"));
            }
            other => panic!("expected the typed repair-blocked refusal, got {other:?}"),
        }

        let other_session = meerkat_core::types::SessionId::new();
        let carried =
            DurabilityReloadFailure::Refused(repair_blocked()).into_retire_error(&session_id);
        assert!(
            matches!(
                MemberSessionDisposalArc::map_runtime_retirement_error(&other_session, carried),
                MobError::SessionError(SessionError::FailedWithData { .. })
            ),
            "another session's refusal is not typed as this one's"
        );

        let validation = || RuntimeDriverError::ValidationFailed {
            reason: "not a reload refusal".to_string(),
        };
        let carried = DurabilityReloadFailure::Refused(validation()).into_retire_error(&session_id);
        assert_eq!(
            carried.to_string(),
            DurabilityReloadFailure::Refused(validation())
                .into_session_error(&session_id)
                .to_string()
        );
        assert!(matches!(
            MemberSessionDisposalArc::map_runtime_retirement_error(&session_id, carried),
            MobError::SessionError(SessionError::Agent(_))
        ));
    }

    /// A hosting refusal is not a proven no-effect refusal: the provision
    /// ledger keeps its cleanup open, as for any preparation failure. Only
    /// the two registration verdicts are proven pre-effect.
    #[test]
    fn a_hosting_refusal_keeps_provision_cleanup_open() {
        let session_id = meerkat_core::types::SessionId::new();
        let hosting = meerkat_runtime::RuntimeBindingsError::Hosting(
            session_id.clone(),
            meerkat_core::SessionError::ServedElsewhere {
                id: session_id.clone(),
            },
        );
        assert!(super::PreEffectRefusal::from_bindings_error(&hosting).is_none());
        assert!(!hosting.rejected_before_effect());
        let owned = meerkat_runtime::RuntimeBindingsError::RegistrationOwned(session_id);
        assert_eq!(
            super::PreEffectRefusal::from_bindings_error(&owned),
            Some(super::PreEffectRefusal::RegistrationOwned)
        );
    }

    /// A retried input is still worked while a run holds it, however long
    /// that run takes, or while it gains attempts; requeued with no new
    /// attempt since the last read, it is parked.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn a_retried_input_is_parked_only_when_it_neither_runs_nor_gains_attempts() {
        use meerkat_runtime::InputLifecycleState as Phase;
        let mut progress = super::RetriedInputProgress::default();
        // The read taken when the first attempt failed sets the baseline.
        progress.still_worked(Phase::Queued, 1, false);
        assert!(
            progress.still_worked(Phase::Staged, 2, false),
            "a run holds it"
        );
        assert!(
            progress.still_worked(Phase::Applied, 2, false),
            "the run continues"
        );
        assert!(
            progress.still_worked(Phase::Queued, 3, false),
            "requeued after another attempt"
        );
        assert!(
            !progress.still_worked(Phase::Queued, 3, false),
            "requeued with no attempt since the last read and nothing running"
        );
    }

    /// A retry queued behind another run of a busy session keeps waiting,
    /// however long that run takes; once the session runs nothing and the
    /// input is still queued, it is parked.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn a_retry_queued_behind_a_busy_session_keeps_waiting() {
        use meerkat_runtime::InputLifecycleState as Phase;
        let mut progress = super::RetriedInputProgress::default();
        progress.still_worked(Phase::Queued, 1, false);
        assert!(
            progress.still_worked(Phase::Queued, 1, true),
            "queued behind another running turn"
        );
        assert!(
            progress.still_worked(Phase::Queued, 1, true),
            "still queued behind a long run"
        );
        assert!(
            !progress.still_worked(Phase::Queued, 1, false),
            "queued while the session runs nothing"
        );
    }

    /// A withheld scoped result is a completion without its payload; any
    /// other read failure is the authority being unavailable.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn a_withheld_retried_result_completes_without_its_payload() {
        let input_id = meerkat_core::lifecycle::InputId::new();
        assert!(matches!(
            super::retried_input_read_failure(
                &input_id,
                meerkat_runtime::RuntimeDriverError::ScopedResultWithheld {
                    input_id: input_id.clone(),
                },
            ),
            Ok(meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult)
        ));
        assert!(matches!(
            super::retried_input_read_failure(
                &input_id,
                meerkat_runtime::RuntimeDriverError::Internal("store fault".to_string()),
            ),
            Err(meerkat_runtime::completion::CompletionWaitError::AuthorityUnavailable(_))
        ));
    }
    #[cfg(feature = "runtime-adapter")]
    use super::{
        DeferredTurnEventOutcome, MemberSessionDisposalArc, MultiBackendProvisioner,
        RuntimeSessionDisposalTarget, RuntimeSessionState, SessionBackend,
        defer_turn_events_until_machine_completion, observe_committed_parent_projection_result,
        runtime_completion_to_exact_turn, runtime_completion_to_mob_result,
        should_enqueue_committed_parent_projection,
    };
    use crate::error::MobError;
    use meerkat_core::service::SessionError;
    use meerkat_core::types::SessionId;
    use serde_json::json;

    /// Settlement seam for the cold-resume provisioning repair.
    ///
    /// These tests pin the contract the parent integrates against: an
    /// unobserved attempt is never "no effects", an awaited terminal is a real
    /// settlement, and a failed cleanup hands back exact witness-bound custody.
    #[cfg(feature = "runtime-adapter")]
    mod provision_settlement {
        use super::super::{
            PendingAttachmentTeardowns, ProvisionEffectSettlement, ProvisionSessionOrigin,
            ProvisionSettlementLedger, ResumedMemberRollbackAuthority,
            RetainedAttachmentConvergence, RetainedCleanupPlan, RetainedOperationAnchor,
            RetainedProvisionEffects, RuntimeSessionState, classify_external_provision_failure,
            classify_retained_attachment_convergence, merge_owned_cleanup_outcome,
            plan_retained_cleanup, record_owned_cleanup_settlement,
            schedule_pending_attachment_teardown,
        };
        use crate::error::MobError;
        use meerkat_core::lifecycle::core_executor::{
            CoreApplyOutput, CoreExecutor, CoreExecutorError,
        };
        use meerkat_core::lifecycle::run_primitive::RunPrimitive;
        use meerkat_core::ops::OperationId;
        use meerkat_core::types::SessionId;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::sync::Notify;

        struct InertExecutor;

        #[async_trait::async_trait]
        impl CoreExecutor for InertExecutor {
            async fn apply(
                &mut self,
                _run_id: meerkat_core::RunId,
                _primitive: RunPrimitive,
            ) -> Result<CoreApplyOutput, CoreExecutorError> {
                Err(CoreExecutorError::Internal(
                    "settlement fixture must not apply turns".to_string(),
                ))
            }

            async fn cancel_after_boundary(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                Ok(())
            }

            async fn stop_runtime_executor(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                Ok(())
            }
        }

        #[test]
        fn unrecorded_attempt_is_unproven_and_never_reads_as_no_effects() {
            let ledger = ProvisionSettlementLedger::default();
            let failure = ledger.settle_failure(MobError::Internal("provision failed".to_string()));

            assert_eq!(failure.settlement(), ProvisionEffectSettlement::Unproven);
            assert!(failure.requires_further_cleanup());
            assert!(failure.retained_effects().is_none());
        }

        #[test]
        fn typed_pre_effect_refusal_is_proven_no_effect() {
            let ledger = ProvisionSettlementLedger::default();
            ledger.record_rejected_before_effect(super::super::PreEffectRefusal::RegistrationOwned);
            let failure = ledger.settle_failure(MobError::Internal(
                "materialization registration has another owner".to_string(),
            ));

            assert_eq!(
                failure.settlement(),
                ProvisionEffectSettlement::NoEffect(
                    super::super::PreEffectRefusal::RegistrationOwned
                )
            );
            assert!(!failure.requires_further_cleanup());
            assert!(failure.retained_effects().is_none());
        }

        #[test]
        fn retained_effect_outranks_a_pre_effect_refusal() {
            let ledger = ProvisionSettlementLedger::default();
            ledger.record_rejected_before_effect(super::super::PreEffectRefusal::RegistrationOwned);
            ledger.record_retained("cleanup did not settle");

            assert_eq!(
                ledger.settlement_for_test(),
                ProvisionEffectSettlement::RetainedUncertain
            );
        }

        #[test]
        fn awaited_owner_release_is_a_settled_negative_outcome() {
            let ledger = ProvisionSettlementLedger::default();
            ledger.record_owner_release();
            let failure = ledger.settle_failure(MobError::Internal("provision failed".to_string()));

            assert_eq!(
                failure.settlement(),
                ProvisionEffectSettlement::ReleasedByOwner
            );
            assert!(!failure.requires_further_cleanup());
            assert!(failure.retained_effects().is_none());
        }

        #[tokio::test]
        async fn failed_cleanup_retains_exact_witness_bound_custody_and_stays_sticky() {
            let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            let session_id = SessionId::new();
            machine
                .register_session_with_executor(session_id.clone(), Box::new(InertExecutor))
                .await
                .expect("register settlement fixture");
            let witness = machine
                .current_executor_attachment_witness(&session_id)
                .await
                .expect("registered fixture must expose its serving attachment");
            let state = Arc::new(RuntimeSessionState::for_attachment_without_actor_witness(
                witness.clone(),
            ));

            let ledger = ProvisionSettlementLedger::default();
            ledger.set_attempt_origin(ProvisionSessionOrigin::RevivedRetired);
            let operation_id = OperationId::new();
            ledger.set_attempt_operation_id(operation_id.clone());
            ledger.record_retained_attachment(
                &session_id,
                ResumedMemberRollbackAuthority::new(Arc::clone(&state)),
                "exact attachment retirement uncertain",
            );
            // A later owner release inside the SAME attempt must not erase an
            // already-failed compensation.
            ledger.record_owner_release();

            let failure = ledger.settle_failure(MobError::Internal("provision failed".to_string()));
            assert_eq!(
                failure.settlement(),
                ProvisionEffectSettlement::RetainedUncertain
            );
            let effects = failure
                .retained_effects()
                .expect("failed cleanup must hand back exact custody");
            assert_eq!(effects.member_ref().bridge_session_id(), Some(&session_id));
            assert_eq!(
                effects.session_origin(),
                ProvisionSessionOrigin::RevivedRetired,
                "custody must name the compensation the parent has to run"
            );
            assert_eq!(
                effects.operation_anchor(),
                &RetainedOperationAnchor::Minted(operation_id),
                "the ops row minted before the effect is the exact row a retry must abort"
            );
            assert!(
                effects.rollback_authority().state().is_some(),
                "retry must present the exact attachment witness, not a session id"
            );
            assert!(
                effects
                    .detail()
                    .contains("exact attachment retirement uncertain")
            );

            machine
                .unregister_session(&session_id)
                .await
                .expect("clean settlement fixture");
        }

        #[test]
        fn custody_is_withheld_when_the_attempt_origin_is_unknown() {
            let ledger = ProvisionSettlementLedger::default();
            ledger.record_retained("cleanup detached without an awaited settlement");
            let failure = ledger.settle_failure(MobError::Internal("provision failed".to_string()));

            assert_eq!(
                failure.settlement(),
                ProvisionEffectSettlement::RetainedUncertain
            );
            assert!(
                failure.retained_effects().is_none(),
                "a guessed compensation verb is worse than an explicit absence of custody"
            );
        }

        #[tokio::test]
        async fn owned_cleanup_settles_after_its_observer_is_dropped() {
            let spawner = meerkat_runtime::RuntimeCleanupTaskSpawner::acquire()
                .expect("cleanup runtime must be available");
            let ledger = Arc::new(ProvisionSettlementLedger::default());
            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            let settled = Arc::new(AtomicBool::new(false));
            let (result_tx, result_rx) = tokio::sync::oneshot::channel::<()>();

            {
                let ledger = Arc::clone(&ledger);
                let entered = Arc::clone(&entered);
                let release = Arc::clone(&release);
                let settled = Arc::clone(&settled);
                spawner.spawn_detached(async move {
                    entered.notify_one();
                    release.notified().await;
                    ledger.record_owner_release();
                    settled.store(true, Ordering::Release);
                    // Observer loss must not change what the owner recorded.
                    let _ = result_tx.send(());
                });
            }

            tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
                .await
                .expect("owner cleanup must start");
            drop(result_rx);
            assert_eq!(
                ledger.settlement_for_test(),
                ProvisionEffectSettlement::Unproven,
                "an in-flight owner task has not settled anything yet"
            );

            release.notify_one();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !settled.load(Ordering::Acquire) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "owner cleanup must run to completion after observer drop"
                );
                tokio::task::yield_now().await;
            }
            assert_eq!(
                ledger.settlement_for_test(),
                ProvisionEffectSettlement::ReleasedByOwner
            );
        }

        #[test]
        fn external_uncertain_cleanup_projects_retained_and_others_stay_unproven() {
            let retained =
                classify_external_provision_failure(MobError::ExternalMemberCleanupUncertain {
                    reason: "peer reservation quarantined".to_string(),
                });
            assert_eq!(
                retained.settlement(),
                ProvisionEffectSettlement::RetainedUncertain
            );
            assert!(retained.requires_further_cleanup());

            let unproven =
                classify_external_provision_failure(MobError::Internal("transport".to_string()));
            assert_eq!(unproven.settlement(), ProvisionEffectSettlement::Unproven);
            assert!(unproven.requires_further_cleanup());
        }

        /// Build a real attachment witness + sidecar for custody fixtures.
        async fn exact_attachment(
            machine: &Arc<meerkat_runtime::MeerkatMachine>,
            session_id: &SessionId,
        ) -> Arc<RuntimeSessionState> {
            machine
                .register_session_with_executor(session_id.clone(), Box::new(InertExecutor))
                .await
                .expect("register anchor fixture");
            let witness = machine
                .current_executor_attachment_witness(session_id)
                .await
                .expect("registered fixture must expose its serving attachment");
            Arc::new(RuntimeSessionState::for_attachment_without_actor_witness(
                witness,
            ))
        }

        async fn custody_with(
            machine: &Arc<meerkat_runtime::MeerkatMachine>,
            session_id: &SessionId,
            origin: ProvisionSessionOrigin,
            mint_before: Option<OperationId>,
            mint_after: Option<OperationId>,
        ) -> RetainedProvisionEffects {
            let state = exact_attachment(machine, session_id).await;
            let ledger = ProvisionSettlementLedger::default();
            ledger.set_attempt_origin(origin);
            if let Some(operation_id) = mint_before {
                ledger.set_attempt_operation_id(operation_id);
            }
            ledger.record_retained_attachment(
                session_id,
                ResumedMemberRollbackAuthority::new(state),
                "exact attachment retirement uncertain",
            );
            if let Some(operation_id) = mint_after {
                ledger.set_attempt_operation_id(operation_id);
            }
            ledger
                .settle_failure(MobError::Internal("provision failed".to_string()))
                .into_parts()
                .2
                .expect("a recorded witness must yield custody")
        }

        #[tokio::test]
        async fn anchor_is_minted_when_the_ops_row_existed_before_the_effect() {
            let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            let session_id = SessionId::new();
            let operation_id = OperationId::new();
            let custody = custody_with(
                &machine,
                &session_id,
                ProvisionSessionOrigin::ResumedDurable,
                Some(operation_id.clone()),
                None,
            )
            .await;

            assert_eq!(
                custody.operation_anchor(),
                &RetainedOperationAnchor::Minted(operation_id.clone())
            );
            assert_eq!(
                plan_retained_cleanup(&custody),
                RetainedCleanupPlan::RestoreResumedWithOperation(operation_id)
            );

            machine
                .unregister_session(&session_id)
                .await
                .expect("clean anchor fixture");
        }

        #[tokio::test]
        async fn anchor_is_not_minted_when_the_effect_preceded_every_mint() {
            let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            let session_id = SessionId::new();
            let custody = custody_with(
                &machine,
                &session_id,
                ProvisionSessionOrigin::RevivedRetired,
                None,
                None,
            )
            .await;

            assert_eq!(
                custody.operation_anchor(),
                &RetainedOperationAnchor::NotMintedBeforeEffect,
                "a pre-mint effect is a positive ordering fact, not a missing value"
            );
            assert_eq!(
                plan_retained_cleanup(&custody),
                RetainedCleanupPlan::RestoreResumedWithoutOperation
            );

            machine
                .unregister_session(&session_id)
                .await
                .expect("clean anchor fixture");
        }

        #[tokio::test]
        async fn a_mint_after_the_effect_degrades_the_anchor_to_unproven() {
            let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            let session_id = SessionId::new();
            let custody = custody_with(
                &machine,
                &session_id,
                ProvisionSessionOrigin::ResumedDurable,
                None,
                Some(OperationId::new()),
            )
            .await;

            assert_eq!(
                custody.operation_anchor(),
                &RetainedOperationAnchor::Unproven,
                "an unordered mint must never be attributed to an earlier effect"
            );
            assert!(matches!(
                plan_retained_cleanup(&custody),
                RetainedCleanupPlan::Refuse(_)
            ));

            machine
                .unregister_session(&session_id)
                .await
                .expect("clean anchor fixture");
        }

        /// P1(1) regression: a scheduled pending-attachment teardown is NOT a
        /// release. The seam hands back a joinable completion, and joining it
        /// is what proves the exact attachment is gone.
        #[tokio::test]
        async fn pending_attachment_teardown_is_only_settled_once_its_completion_is_joined() {
            use meerkat_runtime::EnsureRuntimeExecutorAttachment;

            let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            let session_id = SessionId::new();
            machine
                .register_session(session_id.clone())
                .await
                .expect("register teardown-completion session");
            let pending = match machine
                .ensure_session_with_executor_factory(session_id.clone(), |_| {
                    Box::new(InertExecutor)
                })
                .await
                .expect("prepare pending attachment")
            {
                EnsureRuntimeExecutorAttachment::Pending(pending) => pending,
                EnsureRuntimeExecutorAttachment::Existing(witness) => {
                    panic!("fresh session unexpectedly found committed attachment {witness:?}")
                }
            };

            let mut teardowns = PendingAttachmentTeardowns::new();
            assert!(
                schedule_pending_attachment_teardown(pending, &mut teardowns).is_none(),
                "handoff must succeed and retain custody"
            );
            assert_eq!(
                teardowns.len(),
                1,
                "the teardown completion is retained custody, not a discarded handle"
            );

            let completion = teardowns.pop().expect("retained teardown completion");
            assert_eq!(completion.session_id(), &session_id);
            completion
                .wait()
                .await
                .expect("joined teardown must report its exact outcome");
            assert!(
                machine
                    .current_executor_attachment_witness(&session_id)
                    .await
                    .is_none(),
                "the joined teardown is the terminal for that exact attachment"
            );

            machine
                .unregister_session(&session_id)
                .await
                .expect("clean teardown-completion fixture");
        }

        /// P1(1) regression: a teardown that does not settle can never be
        /// projected as `ReleasedByOwner`, even when the boundary-held parts
        /// cleaned up successfully.
        #[test]
        fn unsettled_teardown_cannot_be_reported_as_an_owner_release() {
            let session_id = SessionId::new();
            let merged = merge_owned_cleanup_outcome(
                &session_id,
                Ok(()),
                vec!["exact pending-attachment teardown failed".to_string()],
            );
            let error = merged
                .as_ref()
                .expect_err("an unsettled teardown must not be absorbed by a clean retained half");
            assert!(error.to_string().contains("did not settle"));

            let retained_ledger = Arc::new(ProvisionSettlementLedger::default());
            record_owned_cleanup_settlement(Some(&retained_ledger), &merged);
            assert_eq!(
                retained_ledger.settlement_for_test(),
                ProvisionEffectSettlement::RetainedUncertain,
                "scheduling is not completion: a teardown that did not settle stays retained"
            );

            let released_ledger = Arc::new(ProvisionSettlementLedger::default());
            record_owned_cleanup_settlement(
                Some(&released_ledger),
                &merge_owned_cleanup_outcome(&session_id, Ok(()), Vec::new()),
            );
            assert_eq!(
                released_ledger.settlement_for_test(),
                ProvisionEffectSettlement::ReleasedByOwner,
                "only a fully joined, fully successful cleanup is a release"
            );
        }

        /// P1(2) regression: a retained exact retirement that already entered
        /// Draining must be JOINABLE. The machine hides the serving projection
        /// there, which previously made every retry fail closed even with no
        /// successor — while a real successor must still be refused.
        #[tokio::test]
        async fn draining_exact_retirement_is_joinable_and_successors_are_refused() {
            use meerkat_core::lifecycle::core_executor::CoreExecutorPostStopCleanupHandle;
            use tokio::sync::Notify;

            struct BlockingCleanupHandle {
                entered: Arc<Notify>,
                release: Arc<Notify>,
            }

            #[async_trait::async_trait]
            impl CoreExecutorPostStopCleanupHandle for BlockingCleanupHandle {
                async fn cleanup_after_runtime_stop_terminalized(
                    &self,
                ) -> Result<(), CoreExecutorError> {
                    self.entered.notify_one();
                    self.release.notified().await;
                    Ok(())
                }
            }

            struct BlockingCleanupExecutor {
                entered: Arc<Notify>,
                release: Arc<Notify>,
            }

            #[async_trait::async_trait]
            impl CoreExecutor for BlockingCleanupExecutor {
                fn machine_managed_post_stop_unregister(&self) -> bool {
                    true
                }

                fn post_stop_cleanup_handle(
                    &self,
                ) -> Option<Arc<dyn CoreExecutorPostStopCleanupHandle>> {
                    Some(Arc::new(BlockingCleanupHandle {
                        entered: Arc::clone(&self.entered),
                        release: Arc::clone(&self.release),
                    }))
                }

                async fn apply(
                    &mut self,
                    _run_id: meerkat_core::RunId,
                    _primitive: RunPrimitive,
                ) -> Result<CoreApplyOutput, CoreExecutorError> {
                    Err(CoreExecutorError::Internal(
                        "draining fixture must not apply turns".to_string(),
                    ))
                }

                async fn cancel_after_boundary(
                    &mut self,
                    _reason: String,
                ) -> Result<(), CoreExecutorError> {
                    Ok(())
                }

                async fn stop_runtime_executor(
                    &mut self,
                    _reason: String,
                ) -> Result<(), CoreExecutorError> {
                    Ok(())
                }
            }

            let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            let session_id = SessionId::new();
            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            machine
                .register_session_with_executor(
                    session_id.clone(),
                    Box::new(BlockingCleanupExecutor {
                        entered: Arc::clone(&entered),
                        release: Arc::clone(&release),
                    }),
                )
                .await
                .expect("register draining fixture");
            let ours = machine
                .current_executor_attachment_witness(&session_id)
                .await
                .expect("registered fixture must expose its serving attachment");

            assert_eq!(
                classify_retained_attachment_convergence(Some(&ours), &ours, true),
                RetainedAttachmentConvergence::ServingExact
            );

            let unregister = {
                let machine = Arc::clone(&machine);
                let ours = ours.clone();
                tokio::spawn(async move {
                    machine
                        .unregister_executor_attachment_if_current(&ours)
                        .await
                })
            };
            tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
                .await
                .expect("canonical unregister must enter retained post-stop cleanup");

            let current = machine
                .current_executor_attachment_witness(&session_id)
                .await;
            assert!(current.is_none(), "Draining hides the serving projection");
            assert!(machine.contains_session(&session_id).await);
            assert_eq!(
                classify_retained_attachment_convergence(
                    current.as_ref(),
                    &ours,
                    machine.contains_session(&session_id).await,
                ),
                RetainedAttachmentConvergence::JoinInFlightRetirement,
                "a retained custody with no successor must be able to join its exact retirement"
            );

            let successor_machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            let successor_session = SessionId::new();
            successor_machine
                .register_session_with_executor(successor_session.clone(), Box::new(InertExecutor))
                .await
                .expect("register successor fixture");
            let successor = successor_machine
                .current_executor_attachment_witness(&successor_session)
                .await
                .expect("successor fixture must expose its serving attachment");
            assert_eq!(
                classify_retained_attachment_convergence(Some(&successor), &ours, true),
                RetainedAttachmentConvergence::SupersededByNewerAttachment,
                "a successor is refused, never retired by a predecessor's custody"
            );
            successor_machine
                .unregister_session(&successor_session)
                .await
                .expect("clean successor fixture");

            release.notify_one();
            assert!(
                tokio::time::timeout(std::time::Duration::from_secs(5), unregister)
                    .await
                    .expect("released unregister must complete")
                    .expect("unregister task must not panic")
                    .expect("unregister must retain exact authority")
            );
            assert!(!machine.contains_session(&session_id).await);
            assert_eq!(
                classify_retained_attachment_convergence(None, &ours, false),
                RetainedAttachmentConvergence::AlreadyRetired,
                "once the machine holds nothing, only durable convergence remains"
            );
        }

        /// P2(3) regression: the OWNER of the cleanup publishes its terminal
        /// settlement fact. Dropping the abort observer after the owned task
        /// has started must not erase it — the pre-fix code recorded the fact
        /// in the observer, so a dropped observer left the attempt with no
        /// owner fact at all.
        #[tokio::test]
        async fn dropped_abort_observer_still_gets_the_owner_terminal_fact() {
            use meerkat_core::service::SessionError;
            use meerkat_core::types::SessionId as CoreSessionId;

            fn unused() -> SessionError {
                SessionError::Unsupported(
                    "abort-observer-drop fixture service must not be called".to_string(),
                )
            }

            struct StubService;

            #[async_trait::async_trait]
            impl meerkat_core::service::SessionService for StubService {
                async fn create_session(
                    &self,
                    _req: meerkat_core::service::CreateSessionRequest,
                ) -> Result<meerkat_core::RunResult, SessionError> {
                    Err(unused())
                }

                async fn start_turn(
                    &self,
                    _id: &CoreSessionId,
                    _req: meerkat_core::service::StartTurnRequest,
                ) -> Result<meerkat_core::RunResult, SessionError> {
                    Err(unused())
                }

                async fn interrupt(&self, _id: &CoreSessionId) -> Result<(), SessionError> {
                    Err(unused())
                }

                async fn read(
                    &self,
                    _id: &CoreSessionId,
                ) -> Result<meerkat_core::service::SessionView, SessionError> {
                    Err(unused())
                }

                async fn list(
                    &self,
                    _query: meerkat_core::service::SessionQuery,
                ) -> Result<Vec<meerkat_core::service::SessionSummary>, SessionError>
                {
                    Err(unused())
                }

                async fn archive(&self, _id: &CoreSessionId) -> Result<(), SessionError> {
                    Err(unused())
                }
            }

            #[async_trait::async_trait]
            impl meerkat_core::service::SessionServiceCommsExt for StubService {}

            #[async_trait::async_trait]
            impl meerkat_core::service::SessionServiceControlExt for StubService {
                async fn append_system_context(
                    &self,
                    _id: &CoreSessionId,
                    _req: meerkat_core::service::AppendSystemContextRequest,
                ) -> Result<
                    meerkat_core::service::AppendSystemContextResult,
                    meerkat_core::service::SessionControlError,
                > {
                    Err(unused().into())
                }
            }

            #[async_trait::async_trait]
            impl meerkat_core::service::SessionServiceHistoryExt for StubService {
                async fn read_history(
                    &self,
                    _id: &CoreSessionId,
                    _query: meerkat_core::service::SessionHistoryQuery,
                ) -> Result<meerkat_core::service::SessionHistoryPage, SessionError>
                {
                    Err(unused())
                }
            }

            #[async_trait::async_trait]
            impl crate::runtime::session_service::MobSessionService for StubService {
                fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
                    meerkat_core::SessionCommsIdentityRoot::NotKept
                }

                async fn subscribe_session_activity(
                    &self,
                    _session_id: &CoreSessionId,
                ) -> Result<crate::runtime::session_service::MemberSessionActivity, SessionError>
                {
                    Err(unused())
                }

                async fn observe_member_status_view(
                    &self,
                    session_id: &meerkat_core::SessionId,
                ) -> Result<crate::MemberStatusSessionView, meerkat_core::service::SessionError>
                {
                    crate::observe_member_status_view_via_read(self, session_id).await
                }

                async fn observe_live_durable_source(
                    &self,
                    session_id: &meerkat_core::SessionId,
                ) -> Result<crate::LiveDurableSourceObservation, meerkat_core::service::SessionError>
                {
                    crate::observe_live_durable_source_via_projection_visibility(self, session_id)
                        .await
                }

                async fn fork_persisted_session_at_turn_boundary(
                    &self,
                    _source_session_id: &meerkat_core::SessionId,
                    _message_count: Option<usize>,
                    _tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
                    _target: meerkat_core::DurableSessionForkTarget,
                    _bound: std::time::Duration,
                ) -> Result<
                    meerkat_core::DurableForkAtTurnBoundary,
                    meerkat_core::service::SessionError,
                > {
                    Err(unused())
                }

                async fn commit_live_delegation_final_transcript(
                    &self,
                    _machine: &meerkat_runtime::MeerkatMachine,
                    _session_id: &CoreSessionId,
                    _provisional: meerkat_core::ProvisionalLiveHandoff,
                    _final_event: meerkat_core::RealtimeTranscriptEvent,
                ) -> Result<meerkat_core::FinalLiveUserTranscriptCommitEvidence, SessionError>
                {
                    Err(SessionError::Unsupported(
                        "stub service does not support live delegation canonical projection".into(),
                    ))
                }

                async fn commit_live_delegation_final_transcript_at_turn_boundary(
                    &self,
                    _machine: &meerkat_runtime::MeerkatMachine,
                    _session_id: &CoreSessionId,
                    _provisional: meerkat_core::ProvisionalLiveHandoff,
                    _final_event: meerkat_core::RealtimeTranscriptEvent,
                    _bound: std::time::Duration,
                ) -> Result<meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary, SessionError>
                {
                    Err(SessionError::Unsupported(
                        "stub service does not support live delegation canonical projection".into(),
                    ))
                }

                async fn create_session_under_runtime_turn_boundary(
                    &self,
                    _req: meerkat_core::service::CreateSessionRequest,
                ) -> Result<meerkat_core::RunResult, SessionError> {
                    Err(unused())
                }

                async fn load_session_for_resume(
                    &self,
                    _session_id: &CoreSessionId,
                ) -> Result<crate::runtime::session_service::ResumeSessionLoad, SessionError>
                {
                    Ok(crate::runtime::session_service::ResumeSessionLoad::Absent)
                }

                async fn observe_session_resume_authority(
                    &self,
                    _session_id: &CoreSessionId,
                ) -> Result<crate::SessionResumeAuthority, SessionError> {
                    Ok(crate::SessionResumeAuthority::default())
                }

                async fn materialize_session_resume_verdict(
                    &self,
                    _session_id: &CoreSessionId,
                ) -> Result<crate::SessionResumeVerdict, SessionError> {
                    Err(unused())
                }

                async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(
                    &self,
                    _session_id: &CoreSessionId,
                ) -> Result<(), SessionError> {
                    Err(unused())
                }

                async fn acknowledge_committed_runtime_session_boundary_under_turn_finalization_boundary(
                    &self,
                    _session_id: &CoreSessionId,
                    _authority: &meerkat_core::CommittedSessionBoundaryAuthority,
                ) -> Result<(), SessionError> {
                    Err(unused())
                }

                async fn enqueue_committed_parent_session_boundary_after_runtime_turn(
                    &self,
                    _session_id: &CoreSessionId,
                    _runtime_adapter: &meerkat_runtime::MeerkatMachine,
                ) -> Result<usize, SessionError> {
                    Ok(0)
                }

                async fn discard_live_session_under_runtime_turn_boundary(
                    &self,
                    _session_id: &CoreSessionId,
                ) -> Result<(), SessionError> {
                    Ok(())
                }
            }

            let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            let session_id = SessionId::new();
            let service: Arc<dyn crate::runtime::session_service::MobSessionService> =
                Arc::new(StubService);
            let prepared = machine
                .prepare_local_session_materialization_with_mode(
                    session_id.clone(),
                    meerkat_runtime::LocalSessionMaterializationMode::Ordinary,
                )
                .await
                .expect("prepare local materialization for the abort fixture");
            let boundary =
                super::super::RuntimeTurnFinalizationBoundaryLease::acquire(&service, &session_id)
                    .await
                    .expect("acquire turn-finalization boundary");
            let mut transaction = super::super::PreparedServiceActorTransaction::new(
                session_id.clone(),
                Arc::clone(&service),
                prepared,
                boundary,
                meerkat_session::LiveSessionActorWitnessSlot::default(),
            )
            .expect("construct actor transaction");
            let ledger = Arc::new(ProvisionSettlementLedger::default());
            transaction.record_settlement_into(Some(Arc::clone(&ledger)));
            // The transaction carries one work guard from the hand-over of
            // the counter.
            let work_guards = crate::runtime::work_guard::WorkGuardCounter::new();
            transaction.carry_work_guard(work_guards.clone());
            assert_eq!(work_guards.open(), 1);
            assert_eq!(work_guards.total(), 1);

            // Start the real abort and then drop its observer future. The
            // owned cleanup task keeps running; only the observation is gone.
            let mut abort_future = Box::pin(transaction.abort());
            let _ =
                tokio::time::timeout(std::time::Duration::from_millis(20), &mut abort_future).await;
            drop(abort_future);
            // The abort took a guard of its own for its owner task, and the
            // one the transaction carried ended with that hand-over.
            assert_eq!(work_guards.total(), 2);

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                if ledger.settlement_for_test() != ProvisionEffectSettlement::Unproven {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "the owning cleanup task must publish its terminal settlement fact even when \
                     the abort observer was dropped"
                );
                tokio::task::yield_now().await;
            }
            // The owner task settles its guard at its end, with no observer
            // left: nothing stays open and nothing is lost.
            while work_guards.open() != 0 {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the abort owner must settle its work guard at its end"
                );
                tokio::task::yield_now().await;
            }
            assert_eq!(work_guards.lost(), 0);
            assert_eq!(work_guards.total(), 2);
        }

        #[tokio::test]
        async fn fresh_origin_custody_is_refused_instead_of_broadening_cleanup() {
            let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            let session_id = SessionId::new();
            let custody = custody_with(
                &machine,
                &session_id,
                ProvisionSessionOrigin::Fresh,
                Some(OperationId::new()),
                None,
            )
            .await;

            match plan_retained_cleanup(&custody) {
                RetainedCleanupPlan::Refuse(reason) => {
                    assert!(reason.contains("successor"));
                }
                plan => panic!("fresh custody must not authorize {plan:?}"),
            }

            machine
                .unregister_session(&session_id)
                .await
                .expect("clean anchor fixture");
        }
    }

    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn runtime_turn_input_binds_stable_external_delivery_identity() {
        let correlation_id = uuid::Uuid::new_v4();
        let request = meerkat_core::service::StartTurnRequest {
            injected_context: Vec::new(),
            prompt: meerkat_core::types::ContentInput::Text("scheduled input".to_string()),
            system_prompt: None,
            event_tx: None,
            runtime: meerkat_core::service::StartTurnRuntimeSemantics::default()
                .with_input_identity(meerkat_core::service::StartTurnInputIdentity {
                    idempotency_key: "schedule:stable-key".to_string(),
                    correlation_id: correlation_id.to_string(),
                }),
        };

        let input = SessionBackend::runtime_input_from_turn_request(&request)
            .expect("valid stable runtime input identity");

        assert_eq!(
            input
                .header()
                .idempotency_key
                .as_ref()
                .map(ToString::to_string)
                .as_deref(),
            Some("schedule:stable-key")
        );
        assert_eq!(
            input
                .header()
                .correlation_id
                .as_ref()
                .map(ToString::to_string),
            Some(correlation_id.to_string())
        );
    }

    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn runtime_turn_input_preserves_per_turn_system_prompt() {
        let request = meerkat_core::service::StartTurnRequest {
            injected_context: Vec::new(),
            prompt: meerkat_core::types::ContentInput::Text("do the work".to_string()),
            system_prompt: Some("updated member instructions".to_string()),
            event_tx: None,
            runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
        };

        let input = SessionBackend::runtime_input_from_turn_request(&request)
            .expect("per-turn System content lowers into runtime metadata");
        let meerkat_runtime::Input::Prompt(prompt) = input else {
            panic!("member turn must lower to a prompt input");
        };
        assert_eq!(
            prompt
                .turn_metadata
                .expect("runtime metadata is always present")
                .system_prompts,
            ["updated member instructions"],
            "runtime-backed delivery must not drop the StartTurnRequest System row"
        );
    }

    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn runtime_turn_input_rejects_noncanonical_external_correlation() {
        let request = meerkat_core::service::StartTurnRequest {
            injected_context: Vec::new(),
            prompt: meerkat_core::types::ContentInput::Text("scheduled input".to_string()),
            system_prompt: None,
            event_tx: None,
            runtime: meerkat_core::service::StartTurnRuntimeSemantics::default()
                .with_input_identity(meerkat_core::service::StartTurnInputIdentity {
                    idempotency_key: "schedule:stable-key".to_string(),
                    correlation_id: "not-a-uuid".to_string(),
                }),
        };

        assert!(
            SessionBackend::runtime_input_from_turn_request(&request).is_err(),
            "runtime input creation must reject correlation prose before admission"
        );
    }

    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn disposal_retry_readmits_exact_retirement_uncertain_draining_sidecar() {
        use meerkat_core::lifecycle::core_executor::{
            CoreApplyOutput, CoreExecutor, CoreExecutorError, CoreExecutorPostStopCleanupHandle,
        };
        use meerkat_core::lifecycle::run_primitive::RunPrimitive;
        use std::collections::HashMap;
        use std::sync::Arc;
        use tokio::sync::{Notify, RwLock};

        struct BlockingCleanupHandle {
            entered: Arc<Notify>,
            release: Arc<Notify>,
        }

        #[async_trait::async_trait]
        impl CoreExecutorPostStopCleanupHandle for BlockingCleanupHandle {
            async fn cleanup_after_runtime_stop_terminalized(
                &self,
            ) -> Result<(), CoreExecutorError> {
                self.entered.notify_one();
                self.release.notified().await;
                Ok(())
            }
        }

        struct BlockingCleanupExecutor {
            entered: Arc<Notify>,
            release: Arc<Notify>,
        }

        #[async_trait::async_trait]
        impl CoreExecutor for BlockingCleanupExecutor {
            fn machine_managed_post_stop_unregister(&self) -> bool {
                true
            }

            fn post_stop_cleanup_handle(
                &self,
            ) -> Option<Arc<dyn CoreExecutorPostStopCleanupHandle>> {
                Some(Arc::new(BlockingCleanupHandle {
                    entered: Arc::clone(&self.entered),
                    release: Arc::clone(&self.release),
                }))
            }

            async fn apply(
                &mut self,
                _run_id: meerkat_core::RunId,
                _primitive: RunPrimitive,
            ) -> Result<CoreApplyOutput, CoreExecutorError> {
                Err(CoreExecutorError::Internal(
                    "disposal retry fixture must not apply turns".to_string(),
                ))
            }

            async fn cancel_after_boundary(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                Ok(())
            }

            async fn stop_runtime_executor(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                Ok(())
            }
        }

        let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        let cleanup_entered = Arc::new(Notify::new());
        let cleanup_release = Arc::new(Notify::new());
        machine
            .register_session_with_executor(
                session_id.clone(),
                Box::new(BlockingCleanupExecutor {
                    entered: Arc::clone(&cleanup_entered),
                    release: Arc::clone(&cleanup_release),
                }),
            )
            .await
            .expect("register disposal retry fixture");
        let witness = machine
            .current_executor_attachment_witness(&session_id)
            .await
            .expect("registered fixture must expose its serving attachment");
        let state = Arc::new(RuntimeSessionState::for_attachment_without_actor_witness(
            witness.clone(),
        ));
        state
            .stage_attachment_activation(&witness)
            .expect("activate exact sidecar")
            .finalize();

        let runtime_sessions = Arc::new(RwLock::new(HashMap::from([(
            session_id.clone(),
            Arc::clone(&state),
        )])));
        assert!(state.mark_retirement_uncertain());
        assert!(!state.cleanup_scheduled());

        let unregister = {
            let machine = Arc::clone(&machine);
            let witness = witness.clone();
            tokio::spawn(async move {
                machine
                    .unregister_executor_attachment_if_current(&witness)
                    .await
            })
        };
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            cleanup_entered.notified(),
        )
        .await
        .expect("canonical unregister must enter retained post-stop cleanup");
        assert!(
            machine
                .current_executor_attachment_witness(&session_id)
                .await
                .is_none(),
            "Draining must hide the serving attachment projection"
        );

        let captured =
            MemberSessionDisposalArc::capture_exact_runtime_state_for_disposal_with_adapter(
                &machine,
                &runtime_sessions,
                &session_id,
            )
            .await
            .expect("retry must accept the machine-proven retained cleanup sidecar");
        match captured {
            RuntimeSessionDisposalTarget::ExactAttachment {
                witness: captured_witness,
                sidecar: Some(captured_state),
                ..
            } => {
                assert_eq!(captured_witness, witness);
                assert!(Arc::ptr_eq(&captured_state, &state));
            }
            _ => panic!("retry did not recover the exact retained cleanup attachment"),
        }

        let foreign_machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
        let foreign_session_id = SessionId::new();
        let foreign_cleanup_entered = Arc::new(Notify::new());
        let foreign_cleanup_release = Arc::new(Notify::new());
        foreign_cleanup_release.notify_one();
        foreign_machine
            .register_session_with_executor(
                foreign_session_id.clone(),
                Box::new(BlockingCleanupExecutor {
                    entered: foreign_cleanup_entered,
                    release: foreign_cleanup_release,
                }),
            )
            .await
            .expect("register stale-sidecar fixture");
        let foreign_witness = foreign_machine
            .current_executor_attachment_witness(&foreign_session_id)
            .await
            .expect("stale-sidecar fixture must expose its serving attachment");
        runtime_sessions.write().await.insert(
            session_id.clone(),
            Arc::new(RuntimeSessionState::for_attachment_without_actor_witness(
                foreign_witness,
            )),
        );
        let stale_error =
            match MemberSessionDisposalArc::capture_exact_runtime_state_for_disposal_with_adapter(
                &machine,
                &runtime_sessions,
                &session_id,
            )
            .await
            {
                Ok(_) => panic!("machine validation accepted a stale sidecar witness"),
                Err(error) => error,
            };
        assert!(
            stale_error
                .to_string()
                .contains("cannot capture an exact machine/sidecar pair")
        );
        runtime_sessions
            .write()
            .await
            .insert(session_id.clone(), Arc::clone(&state));
        foreign_machine
            .unregister_session(&foreign_session_id)
            .await
            .expect("clean stale-sidecar fixture");

        cleanup_release.notify_one();
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(2), unregister)
                .await
                .expect("released unregister must complete")
                .expect("unregister task must not panic")
                .expect("unregister must retain exact authority")
        );
    }

    #[test]
    fn runtime_callback_pending_maps_to_typed_mob_error() {
        let session_id = SessionId::new();
        let err = runtime_completion_to_mob_result(
            &session_id,
            &meerkat_core::lifecycle::InputId::new(),
            Ok(
                meerkat_runtime::completion::CompletionOutcome::CallbackPending {
                    tool_use_id: "call-1".to_string(),
                    tool_name: "external_mock".to_string(),
                    args: json!({ "value": "browser" }),
                    dedupe_key: None,
                },
            ),
            None,
        )
        .expect_err("callback pending should remain resumable mob state");

        match err {
            MobError::CallbackPending {
                session_id: actual_session_id,
                tool_use_id,
                tool_name,
                args,
                ..
            } => {
                assert_eq!(actual_session_id, session_id);
                assert_eq!(tool_use_id, "call-1");
                assert_eq!(tool_name, "external_mock");
                assert_eq!(args, json!({ "value": "browser" }));
            }
            other => panic!("expected callback-pending mob error, got {other:?}"),
        }
    }

    #[test]
    fn runtime_completion_wait_error_maps_to_typed_mob_error_without_result_class() {
        let session_id = SessionId::new();
        let err = runtime_completion_to_mob_result(
            &session_id,
            &meerkat_core::lifecycle::InputId::new(),
            Err(
                meerkat_runtime::completion::CompletionWaitError::AuthorityUnavailable(
                    "generated runtime completion authority missing".to_string(),
                ),
            ),
            None,
        )
        .expect_err("waiter failure should not become a successful mob result");

        match err {
            MobError::Internal(message) => {
                assert!(message.contains("runtime completion waiter failed"));
                assert!(message.contains("generated runtime completion authority missing"));
            }
            other => panic!("expected internal mob waiter error, got {other:?}"),
        }
    }

    /// A wait a graceful stop answered by keeping the input queued, and a
    /// terminal the next start ended as an expired requeue, are answered
    /// typed with the input's id: never completion plumbing, never an
    /// internal error, never an abandoned reason string. Any other abandoned
    /// terminal keeps its runtime outcome.
    #[test]
    fn requeue_waits_and_terminals_are_answered_typed() {
        use super::super::handle::ExactTurnTerminal;
        use meerkat_runtime::{InputAbandonReason, InputTerminalOutcome};
        let session_id = SessionId::new();
        let input_id = meerkat_core::lifecycle::InputId::new();
        let abandoned = || {
            Ok(meerkat_runtime::completion::CompletionOutcome::Abandoned {
                reason: "abandoned".to_string(),
                error: meerkat_core::TurnErrorMetadata::runtime_apply_failure("abandoned"),
            })
        };
        let requeued = || {
            Err(
                meerkat_runtime::completion::CompletionWaitError::RequeuedAcrossStop {
                    stopped_at: chrono::Utc::now(),
                },
            )
        };
        let expired = InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::RequeueExpired,
        };
        let stopped = InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::Stopped,
        };

        let kept = runtime_completion_to_exact_turn(&session_id, &input_id, requeued(), None)
            .expect("a requeued wait is a typed terminal");
        assert!(
            matches!(&kept.terminal, ExactTurnTerminal::RequeuedAcrossStop { input_id: kept_id } if kept_id == &input_id),
            "{kept:?}"
        );
        let aged =
            runtime_completion_to_exact_turn(&session_id, &input_id, abandoned(), Some(&expired))
                .expect("an expired requeue is a typed terminal");
        assert!(
            matches!(&aged.terminal, ExactTurnTerminal::RequeueExpired { input_id: aged_id } if aged_id == &input_id),
            "{aged:?}"
        );
        let other =
            runtime_completion_to_exact_turn(&session_id, &input_id, abandoned(), Some(&stopped))
                .expect("another abandoned terminal keeps its outcome");
        assert!(
            matches!(
                &other.terminal,
                ExactTurnTerminal::Runtime(
                    meerkat_runtime::completion::CompletionOutcome::Abandoned { .. }
                )
            ),
            "{other:?}"
        );

        match runtime_completion_to_mob_result(&session_id, &input_id, requeued(), None) {
            Err(MobError::MemberInputRequeuedAcrossStop {
                session_id: kept_session,
                input_id: kept_id,
            }) => assert_eq!(
                (kept_session, kept_id),
                (session_id.clone(), input_id.clone())
            ),
            other => panic!("expected the typed requeued answer, got {other:?}"),
        }
        match runtime_completion_to_mob_result(&session_id, &input_id, abandoned(), Some(&expired))
        {
            Err(MobError::MemberInputRequeueExpired {
                session_id: aged_session,
                input_id: aged_id,
            }) => assert_eq!(
                (aged_session, aged_id),
                (session_id.clone(), input_id.clone())
            ),
            other => panic!("expected the typed expired answer, got {other:?}"),
        }
    }

    #[test]
    fn committed_parent_projection_requires_fresh_successful_runtime_completion() {
        let success = Ok(meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult);
        let failed = Ok(meerkat_runtime::completion::CompletionOutcome::Cancelled);
        let uncommitted = Err(
            meerkat_runtime::completion::CompletionWaitError::AuthorityUnavailable(
                "turn did not commit".to_string(),
            ),
        );

        assert!(should_enqueue_committed_parent_projection(true, &success));
        assert!(!should_enqueue_committed_parent_projection(false, &success));
        assert!(!should_enqueue_committed_parent_projection(true, &failed));
        assert!(!should_enqueue_committed_parent_projection(false, &failed));
        assert!(!should_enqueue_committed_parent_projection(
            true,
            &uncommitted
        ));
    }

    #[test]
    fn committed_parent_projection_failure_never_rewrites_completed_turn() {
        let session_id = SessionId::new();
        let projection = Err(MobError::Internal(
            "live-context delivery became ambiguous".to_string(),
        ));

        let synchronous = runtime_completion_to_mob_result(
            &session_id,
            &meerkat_core::lifecycle::InputId::new(),
            Ok(meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult),
            None,
        );
        observe_committed_parent_projection_result(&session_id, &projection);
        assert!(
            synchronous.is_ok(),
            "the committed synchronous turn stays successful"
        );

        let tracked = runtime_completion_to_exact_turn(
            &session_id,
            &meerkat_core::lifecycle::InputId::new(),
            Ok(meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult),
            None,
        );
        observe_committed_parent_projection_result(&session_id, &projection);
        assert!(
            tracked.is_ok(),
            "the committed tracked turn stays successful"
        );
    }

    #[test]
    fn direct_session_callback_pending_maps_to_typed_mob_error() {
        let session_id = SessionId::new();
        let err = session_turn_error_to_mob_error(
            &session_id,
            SessionError::Agent(meerkat_core::error::AgentError::CallbackPending {
                tool_use_id: "call-1".to_string(),
                tool_name: "external_mock".to_string(),
                args: json!({ "value": "browser" }),
                dedupe_key: None,
            }),
        );

        match err {
            MobError::CallbackPending {
                session_id: actual_session_id,
                tool_use_id,
                tool_name,
                args,
                ..
            } => {
                assert_eq!(actual_session_id, session_id);
                assert_eq!(tool_use_id, "call-1");
                assert_eq!(tool_name, "external_mock");
                assert_eq!(args, json!({ "value": "browser" }));
            }
            other => panic!("expected callback-pending mob error, got {other:?}"),
        }
    }

    #[test]
    fn direct_session_callback_batch_preserves_complete_pending_set() {
        let session_id = SessionId::new();
        let calls = vec![
            meerkat_core::error::PendingCallbackToolCall {
                tool_use_id: "callback-a".to_string(),
                tool_name: "ask_a".to_string(),
                args: json!({"tool_use_id": "callback-a"}),
                settlement_failures: Vec::new(),
                dedupe_key: None,
            },
            meerkat_core::error::PendingCallbackToolCall {
                tool_use_id: "callback-b".to_string(),
                tool_name: "ask_b".to_string(),
                args: json!({"tool_use_id": "callback-b"}),
                settlement_failures: Vec::new(),
                dedupe_key: None,
            },
        ];
        let err = session_turn_error_to_mob_error(
            &session_id,
            SessionError::Agent(meerkat_core::error::AgentError::CallbackBatchPending {
                pending_tool_calls: calls.clone(),
            }),
        );

        match err {
            MobError::CallbackBatchPending {
                session_id: actual_session_id,
                pending_tool_calls,
            } => {
                assert_eq!(actual_session_id, session_id);
                assert_eq!(pending_tool_calls, calls);
            }
            other => panic!("expected callback-batch mob error, got {other:?}"),
        }
    }

    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn deferred_turn_delivery_closes_channel_without_synthetic_events() {
        let session_id = SessionId::new();
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(1);
        let (queued_event_tx, deferred_delivery) =
            defer_turn_events_until_machine_completion(&session_id, Some(event_tx));

        let deferred_delivery = deferred_delivery.expect("deferred delivery handle");
        deferred_delivery.release(DeferredTurnEventOutcome::Succeeded);
        drop(queued_event_tx);

        let result = tokio::time::timeout(std::time::Duration::from_secs(1), event_rx.recv())
            .await
            .expect("channel should close promptly after release");
        assert!(
            result.is_none(),
            "deferred buffer must not fabricate events; channel should close empty"
        );
    }

    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn deferred_turn_delivery_streams_deltas_and_commit_gates_terminal_events() {
        let session_id = SessionId::new();
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(4);
        let (queued_event_tx, deferred_delivery) =
            defer_turn_events_until_machine_completion(&session_id, Some(event_tx));
        let queued_event_tx = queued_event_tx.expect("queued event sender");
        let deferred_delivery = deferred_delivery.expect("deferred delivery handle");
        queued_event_tx
            .send(meerkat_core::EventEnvelope::new_session(
                session_id.clone(),
                1,
                None,
                meerkat_core::AgentEvent::TextDelta {
                    delta: "live".to_string(),
                    assistant_message_id: None,
                },
            ))
            .await
            .expect("send live delta");
        queued_event_tx
            .send(meerkat_core::EventEnvelope::new_session(
                session_id.clone(),
                2,
                None,
                meerkat_core::AgentEvent::RunCompleted {
                    identity: Default::default(),
                    session_id,
                    result: "done".to_string(),
                    structured_output: None,
                    extraction_required: false,
                    usage: Default::default(),
                    terminal_cause_kind: None,
                    assistant_message_id: None,
                },
            ))
            .await
            .expect("send terminal event");
        let live = tokio::time::timeout(std::time::Duration::from_secs(1), event_rx.recv())
            .await
            .expect("delta should stream before release")
            .expect("live event");
        assert!(matches!(
            live.payload,
            meerkat_core::AgentEvent::TextDelta { .. }
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(25), event_rx.recv())
                .await
                .is_err(),
            "terminal event must remain buffered before commit release"
        );
        deferred_delivery.release(DeferredTurnEventOutcome::Succeeded);
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(1), event_rx.recv())
            .await
            .expect("terminal should flush after release")
            .expect("terminal event");
        assert!(matches!(
            terminal.payload,
            meerkat_core::AgentEvent::RunCompleted { .. }
        ));
    }

    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn deferred_turn_delivery_streams_extraction_boundary_before_success_commit() {
        let session_id = SessionId::new();
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(4);
        let (queued_event_tx, deferred_delivery) =
            defer_turn_events_until_machine_completion(&session_id, Some(event_tx));
        let queued_event_tx = queued_event_tx.expect("queued event sender");
        let deferred_delivery = deferred_delivery.expect("deferred delivery handle");

        queued_event_tx
            .send(meerkat_core::EventEnvelope::new_session(
                session_id.clone(),
                1,
                None,
                meerkat_core::AgentEvent::RunCompleted {
                    identity: Default::default(),
                    session_id: session_id.clone(),
                    result: "committed primary output".to_string(),
                    structured_output: None,
                    extraction_required: true,
                    usage: Default::default(),
                    terminal_cause_kind: None,
                    assistant_message_id: None,
                },
            ))
            .await
            .expect("send extraction boundary");
        let boundary = tokio::time::timeout(std::time::Duration::from_secs(1), event_rx.recv())
            .await
            .expect("extraction boundary should stream before release")
            .expect("extraction boundary event");
        assert!(matches!(
            boundary.payload,
            meerkat_core::AgentEvent::RunCompleted {
                extraction_required: true,
                ..
            }
        ));

        queued_event_tx
            .send(meerkat_core::EventEnvelope::new_session(
                session_id.clone(),
                2,
                None,
                meerkat_core::AgentEvent::ExtractionSucceeded {
                    session_id,
                    structured_output: json!({"answer": 42}),
                    schema_warnings: None,
                    request_usage: Vec::new(),
                    origin: meerkat_core::StructuredOutputOrigin::ExtractionRequest,
                },
            ))
            .await
            .expect("send extraction success terminal");
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(25), event_rx.recv())
                .await
                .is_err(),
            "extraction success must remain buffered before commit release"
        );

        deferred_delivery.release(DeferredTurnEventOutcome::Succeeded);
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(1), event_rx.recv())
            .await
            .expect("extraction success should flush after release")
            .expect("extraction success event");
        assert!(matches!(
            terminal.payload,
            meerkat_core::AgentEvent::ExtractionSucceeded { .. }
        ));
    }

    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn deferred_turn_delivery_streams_extraction_boundary_before_failure_commit() {
        let session_id = SessionId::new();
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(4);
        let (queued_event_tx, deferred_delivery) =
            defer_turn_events_until_machine_completion(&session_id, Some(event_tx));
        let queued_event_tx = queued_event_tx.expect("queued event sender");
        let deferred_delivery = deferred_delivery.expect("deferred delivery handle");

        queued_event_tx
            .send(meerkat_core::EventEnvelope::new_session(
                session_id.clone(),
                1,
                None,
                meerkat_core::AgentEvent::RunCompleted {
                    identity: Default::default(),
                    session_id: session_id.clone(),
                    result: "committed primary output".to_string(),
                    structured_output: None,
                    extraction_required: true,
                    usage: Default::default(),
                    terminal_cause_kind: None,
                    assistant_message_id: None,
                },
            ))
            .await
            .expect("send extraction boundary");
        let boundary = tokio::time::timeout(std::time::Duration::from_secs(1), event_rx.recv())
            .await
            .expect("extraction boundary should stream before release")
            .expect("extraction boundary event");
        assert!(matches!(
            boundary.payload,
            meerkat_core::AgentEvent::RunCompleted {
                extraction_required: true,
                ..
            }
        ));

        queued_event_tx
            .send(meerkat_core::EventEnvelope::new_session(
                session_id.clone(),
                2,
                None,
                meerkat_core::AgentEvent::ExtractionFailed {
                    session_id,
                    last_output: "committed primary output".to_string(),
                    attempts: 1,
                    reason: "invalid shape".to_string(),
                    request_usage: Vec::new(),
                },
            ))
            .await
            .expect("send extraction failure terminal");
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(25), event_rx.recv())
                .await
                .is_err(),
            "extraction failure must remain buffered before commit release"
        );

        deferred_delivery.release(DeferredTurnEventOutcome::ExtractionFailed);
        let terminal = tokio::time::timeout(std::time::Duration::from_secs(1), event_rx.recv())
            .await
            .expect("extraction failure should flush after release")
            .expect("extraction failure event");
        assert!(matches!(
            terminal.payload,
            meerkat_core::AgentEvent::ExtractionFailed { .. }
        ));
    }

    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn deferred_turn_delivery_commit_gates_all_interaction_terminals() {
        async fn assert_gated(event: meerkat_core::AgentEvent, outcome: DeferredTurnEventOutcome) {
            let session_id = SessionId::new();
            let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(2);
            let (queued_event_tx, deferred_delivery) =
                defer_turn_events_until_machine_completion(&session_id, Some(event_tx));
            let queued_event_tx = queued_event_tx.expect("queued event sender");
            let deferred_delivery = deferred_delivery.expect("deferred delivery handle");
            queued_event_tx
                .send(meerkat_core::EventEnvelope::new_session(
                    session_id, 1, None, event,
                ))
                .await
                .expect("send interaction terminal");
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(25), event_rx.recv())
                    .await
                    .is_err(),
                "interaction terminal must not escape before committed completion"
            );
            deferred_delivery.release(outcome);
            let released = tokio::time::timeout(std::time::Duration::from_secs(1), event_rx.recv())
                .await
                .expect("matching interaction terminal should release")
                .expect("released interaction terminal");
            assert!(
                matches!(
                    (outcome, released.payload),
                    (
                        DeferredTurnEventOutcome::Succeeded,
                        meerkat_core::AgentEvent::InteractionComplete { .. }
                    ) | (
                        DeferredTurnEventOutcome::CallbackPending,
                        meerkat_core::AgentEvent::InteractionCallbackPending { .. }
                    ) | (
                        DeferredTurnEventOutcome::Failed,
                        meerkat_core::AgentEvent::InteractionFailed { .. }
                    ) | (
                        DeferredTurnEventOutcome::ExtractionFailed,
                        meerkat_core::AgentEvent::InteractionFailed {
                            reason:
                                meerkat_core::event::InteractionFailureReason::ExtractionFailed { .. },
                            ..
                        }
                    )
                ),
                "released interaction terminal must match committed outcome"
            );
        }

        let interaction_id = meerkat_core::interaction::InteractionId(uuid::Uuid::new_v4());
        assert_gated(
            meerkat_core::AgentEvent::InteractionComplete {
                interaction_id,
                result: "done".to_string(),
                structured_output: None,
            },
            DeferredTurnEventOutcome::Succeeded,
        )
        .await;
        assert_gated(
            meerkat_core::AgentEvent::InteractionCallbackPending {
                interaction_id,
                tool_name: "external".to_string(),
                args: json!({"value": 1}),
                pending_tool_calls: Vec::new(),
            },
            DeferredTurnEventOutcome::CallbackPending,
        )
        .await;
        assert_gated(
            meerkat_core::AgentEvent::InteractionFailed {
                interaction_id,
                reason: meerkat_core::event::InteractionFailureReason::abandoned("runtime failed"),
            },
            DeferredTurnEventOutcome::Failed,
        )
        .await;
        assert_gated(
            meerkat_core::AgentEvent::InteractionFailed {
                interaction_id,
                reason: meerkat_core::event::InteractionFailureReason::ExtractionFailed {
                    last_output: "primary output".to_string(),
                    attempts: 1,
                    reason: "invalid shape".to_string(),
                },
            },
            DeferredTurnEventOutcome::ExtractionFailed,
        )
        .await;
    }

    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn batched_turn_context_resolves_every_llm_identity_observer() {
        let (identity_a_tx, identity_a_rx) = tokio::sync::oneshot::channel();
        let (identity_b_tx, identity_b_rx) = tokio::sync::oneshot::channel();
        let mut context = super::QueuedTurnContext::new(None, Some(identity_a_tx));
        context.append(super::QueuedTurnContext::new(None, Some(identity_b_tx)));
        let (_, mut identity_application) = context.into_executor_parts();
        let expected = meerkat_core::SessionLlmIdentity {
            model: "batched-model".to_string(),
            provider: meerkat_core::Provider::Other,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };

        identity_application.resolve_success(Some(expected.clone()));

        assert_eq!(
            identity_a_rx
                .await
                .expect("first identity observer remains live")
                .expect("first identity application succeeds"),
            Some(expected.clone())
        );
        assert_eq!(
            identity_b_rx
                .await
                .expect("second identity observer remains live")
                .expect("second identity application succeeds"),
            Some(expected)
        );
    }

    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn batched_turn_event_fanout_backpressures_without_losing_ordered_events() {
        let session_id = SessionId::new();
        let (event_a_tx, mut event_a_rx) = tokio::sync::mpsc::channel(1);
        let (event_b_tx, mut event_b_rx) = tokio::sync::mpsc::channel(1);
        let fanout_tx =
            super::fan_out_turn_event_txs_with_capacity(vec![event_a_tx, event_b_tx], 1)
                .expect("two destinations require a fanout sender");

        let producer_session_id = session_id.clone();
        let mut producer = tokio::spawn(async move {
            for seq in 1..=4 {
                fanout_tx
                    .send(meerkat_core::EventEnvelope::new_session(
                        producer_session_id.clone(),
                        seq,
                        None,
                        meerkat_core::AgentEvent::TextDelta {
                            delta: format!("delta-{seq}"),
                            assistant_message_id: None,
                        },
                    ))
                    .await
                    .expect("fanout router should remain live");
            }
        });

        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut producer)
                .await
                .is_err(),
            "bounded fanout must backpressure instead of dropping a full destination"
        );

        for expected_seq in 1..=4 {
            let event_a =
                tokio::time::timeout(std::time::Duration::from_secs(1), event_a_rx.recv())
                    .await
                    .expect("first destination should make progress")
                    .expect("first destination remains live");
            let event_b =
                tokio::time::timeout(std::time::Duration::from_secs(1), event_b_rx.recv())
                    .await
                    .expect("second destination should make progress")
                    .expect("second destination remains live");
            assert_eq!(event_a.seq, expected_seq);
            assert_eq!(event_b.seq, expected_seq);
            assert_eq!(event_a.event_id, event_b.event_id);
            assert_eq!(event_a.source, event_b.source);
            assert_eq!(event_a.source.session_id(), Some(&session_id));
            match (&event_a.payload, &event_b.payload) {
                (
                    meerkat_core::AgentEvent::TextDelta { delta: delta_a, .. },
                    meerkat_core::AgentEvent::TextDelta { delta: delta_b, .. },
                ) => assert_eq!(delta_a, delta_b),
                events => panic!("both destinations should receive matching deltas: {events:?}"),
            }
        }

        tokio::time::timeout(std::time::Duration::from_secs(1), producer)
            .await
            .expect("producer should resume after destination capacity is released")
            .expect("producer task should succeed");
    }

    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn replacement_attachment_gets_a_fresh_queue_and_old_cleanup_cannot_reach_it() {
        use meerkat_core::lifecycle::core_executor::{
            CoreApplyOutput, CoreExecutor, CoreExecutorError,
        };
        use meerkat_core::lifecycle::run_primitive::RunPrimitive;
        use meerkat_runtime::EnsureRuntimeExecutorAttachment;
        use std::sync::Arc;

        struct IdleExecutor;

        #[async_trait::async_trait]
        impl CoreExecutor for IdleExecutor {
            async fn apply(
                &mut self,
                _run_id: meerkat_core::RunId,
                _primitive: RunPrimitive,
            ) -> Result<CoreApplyOutput, CoreExecutorError> {
                Err(CoreExecutorError::Internal(
                    "queue-isolation executor must not run".to_string(),
                ))
            }

            async fn cancel_after_boundary(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                Ok(())
            }

            async fn stop_runtime_executor(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                Ok(())
            }
        }

        let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register queue-isolation session");

        let pending_a = match machine
            .ensure_session_with_executor_factory(session_id.clone(), |_| Box::new(IdleExecutor))
            .await
            .expect("prepare attachment A")
        {
            EnsureRuntimeExecutorAttachment::Pending(pending) => pending,
            EnsureRuntimeExecutorAttachment::Existing(witness) => {
                panic!("fresh queue-isolation session unexpectedly found {witness:?}")
            }
        };
        let witness_a = pending_a.witness().clone();
        let owner_a = Arc::new(super::RuntimeQueuedTurnOwner::new(witness_a.clone()));
        let input_id = meerkat_core::InputId::new();
        let (a_tx, _a_rx) = tokio::sync::mpsc::channel(1);
        let _a_registration = owner_a
            .register_turn_context(&witness_a, input_id.clone(), Some(a_tx), None)
            .expect("register A-local request context");
        pending_a.abort().await.expect("abort attachment A");

        let pending_b = match machine
            .ensure_session_with_executor_factory(session_id, |_| Box::new(IdleExecutor))
            .await
            .expect("prepare attachment B")
        {
            EnsureRuntimeExecutorAttachment::Pending(pending) => pending,
            EnsureRuntimeExecutorAttachment::Existing(witness) => {
                panic!("replacement unexpectedly reused attachment {witness:?}")
            }
        };
        let witness_b = pending_b.witness().clone();
        let owner_b = Arc::new(super::RuntimeQueuedTurnOwner::new(witness_b.clone()));
        assert_ne!(witness_a, witness_b);
        assert!(
            owner_b
                .take_turn_context_for_inputs(&witness_b, std::slice::from_ref(&input_id))
                .is_none(),
            "replacement B must begin with a fresh attachment-local queue"
        );

        let (b_tx, _b_rx) = tokio::sync::mpsc::channel(1);
        let _b_registration = owner_b
            .register_turn_context(&witness_b, input_id.clone(), Some(b_tx), None)
            .expect("register B-local request context under the same logical input id");
        assert!(owner_a.clear_if_owned_by(&witness_a));
        assert!(
            owner_b
                .take_turn_context_for_inputs(&witness_b, std::slice::from_ref(&input_id))
                .is_some(),
            "cleanup for A must not remove or expose B's request context"
        );

        pending_b.abort().await.expect("abort attachment B");
    }

    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn retirement_uncertain_is_non_admitting_without_clearing_the_exact_queue() {
        use meerkat_core::lifecycle::core_executor::{
            CoreApplyOutput, CoreExecutor, CoreExecutorError,
        };
        use meerkat_core::lifecycle::run_primitive::RunPrimitive;
        use meerkat_runtime::EnsureRuntimeExecutorAttachment;
        use std::sync::Arc;

        struct IdleExecutor;

        #[async_trait::async_trait]
        impl CoreExecutor for IdleExecutor {
            async fn apply(
                &mut self,
                _run_id: meerkat_core::RunId,
                _primitive: RunPrimitive,
            ) -> Result<CoreApplyOutput, CoreExecutorError> {
                Err(CoreExecutorError::Internal(
                    "retirement-uncertain executor must not run".to_string(),
                ))
            }

            async fn cancel_after_boundary(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                Ok(())
            }

            async fn stop_runtime_executor(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                Ok(())
            }
        }

        let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register retirement-uncertain fixture");
        let pending = match machine
            .ensure_session_with_executor_factory(session_id, |_| Box::new(IdleExecutor))
            .await
            .expect("prepare retirement-uncertain attachment")
        {
            EnsureRuntimeExecutorAttachment::Pending(pending) => pending,
            EnsureRuntimeExecutorAttachment::Existing(witness) => {
                panic!("fresh retirement-uncertain fixture unexpectedly found {witness:?}")
            }
        };
        let state = Arc::new(
            super::RuntimeSessionState::for_attachment_without_actor_witness(
                pending.witness().clone(),
            ),
        );
        state
            .stage_attachment_activation(pending.witness())
            .expect("activate exact sidecar")
            .finalize();
        let input_id = meerkat_core::InputId::new();
        let (event_tx, _event_rx) = tokio::sync::mpsc::channel(1);
        let _registration = state
            .register_turn_context(input_id.clone(), Some(event_tx), None)
            .expect("register exact attachment-local context")
            .expect("event sender should create a registration");

        assert!(state.mark_retirement_uncertain());
        assert!(state.retirement_is_uncertain());
        assert!(!state.attachment_is_active(state.witness()));
        assert!(
            !state.cleanup_scheduled(),
            "uncertain retirement must not pretend post-stop cleanup was scheduled"
        );
        assert!(
            state
                .take_turn_context_for_inputs(std::slice::from_ref(&input_id))
                .await
                .is_some(),
            "transferring M must preserve queued work until canonical post-stop cleanup"
        );
        assert!(state.mark_cleanup_scheduled());
        assert!(state.cleanup_scheduled());

        pending
            .abort()
            .await
            .expect("abort retirement-uncertain fixture");
    }

    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn validated_external_peer_spec_preserves_the_validated_peer_name() {
        // Post-#24 `PeerId` is a typed UUID; `PeerId::parse` rejects the
        // legacy `ed25519:<alias>` shape that this test previously pinned.
        // The contract being asserted here is preservation of the peer
        // name + address through validation, so we feed a round-trippable
        // UUID string and round-trip through `PeerId::to_string()` on the
        // way out.
        let pubkey = [3u8; 32];
        let peer_id = meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey);
        let peer_id_str = peer_id.to_string();
        let spec = MultiBackendProvisioner::validated_external_peer_spec(
            "mob/worker/member-1",
            &peer_id_str,
            "tcp://example.invalid/member-1",
            pubkey,
        )
        .expect("external peer spec should validate");

        assert_eq!(spec.name.as_str(), "mob/worker/member-1");
        assert_eq!(spec.peer_id.to_string(), peer_id_str);
        assert_eq!(spec.address.to_string(), "tcp://example.invalid/member-1");
    }

    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn session_owned_eager_member_create_gets_runtime_execution_kind_stamp() {
        let mut req = meerkat_core::service::CreateSessionRequest {
            injected_context: Vec::new(),
            model: "gpt-5.4".to_string(),
            prompt: "hello".to_string().into(),
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::RunImmediately,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(meerkat_core::service::SessionBuildOptions {
                initial_turn_metadata: Some(
                    meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                        handling_mode: Some(meerkat_core::types::HandlingMode::Queue),
                        ..Default::default()
                    },
                ),
                ..Default::default()
            }),
            labels: None,
        };

        super::stamp_eager_session_owned_initial_turn_metadata(&mut req);

        let metadata = req
            .build
            .as_ref()
            .and_then(|build| build.initial_turn_metadata.as_ref())
            .expect("eager runtime-owned member create should be stamped");
        assert_eq!(
            metadata.execution_kind,
            Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn)
        );
        assert_eq!(
            metadata.handling_mode,
            Some(meerkat_core::types::HandlingMode::Queue)
        );
    }
}

#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
struct MobTranscriptNoticeHandle {
    session_service: Arc<dyn MobSessionService>,
    session_id: SessionId,
}

#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
#[async_trait::async_trait]
impl meerkat_core::lifecycle::CoreExecutorTranscriptNoticeHandle for MobTranscriptNoticeHandle {
    async fn append_system_notice_under_turn_finalization_boundary(
        &self,
        record: meerkat_core::types::SystemNoticeRecord,
    ) -> Result<(), CoreExecutorError> {
        self.session_service
            .append_system_notice_under_runtime_turn_boundary(&self.session_id, record)
            .await
            .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))
    }
}

#[cfg(feature = "runtime-adapter")]
pub(super) struct MobSessionRuntimeExecutor {
    session_service: Arc<dyn MobSessionService>,
    runtime_adapter: Arc<MeerkatMachine>,
    workgraph_service: Option<meerkat::WorkGraphService>,
    bridge_session_id: SessionId,
    state: Arc<RuntimeSessionState>,
    runtime_sessions: Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
}

#[cfg(feature = "runtime-adapter")]
impl MobSessionRuntimeExecutor {
    pub(super) fn new(
        session_service: Arc<dyn MobSessionService>,
        runtime_adapter: Arc<MeerkatMachine>,
        workgraph_service: Option<meerkat::WorkGraphService>,
        bridge_session_id: SessionId,
        state: Arc<RuntimeSessionState>,
        runtime_sessions: Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
    ) -> Self {
        Self {
            session_service,
            runtime_adapter,
            workgraph_service,
            bridge_session_id,
            state,
            runtime_sessions,
        }
    }
}

#[cfg(feature = "runtime-adapter")]
struct MobSessionRuntimeBoundaryHandle {
    session_service: Arc<dyn MobSessionService>,
    runtime_adapter: Arc<MeerkatMachine>,
    bridge_session_id: SessionId,
}

#[cfg(feature = "runtime-adapter")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl CoreExecutorBoundaryHandle for MobSessionRuntimeBoundaryHandle {
    async fn cancel_after_boundary(
        &self,
        expected_run_id: &CoreRunId,
        _reason: String,
    ) -> Result<(), CoreExecutorError> {
        self.session_service
            .cancel_after_boundary_with_machine_authority(
                &self.bridge_session_id,
                expected_run_id,
                self.runtime_adapter.session_control_authority(),
            )
            .await
            .or_else(|err| match err {
                // The runtime dispatches this only for its exact current run,
                // after the generated `CancelAfterBoundaryForRun` transition
                // recorded that run's turn `cancel_after_boundary` in the
                // machine-owned turn state the agent reads at its boundary,
                // atomically with admitting this dispatch (#1471). A session
                // that has not claimed the turn yet answers NotRunning, but the
                // cancel is already recorded and ends the turn at its first
                // boundary: Ok is the truth, not a cancel that went nowhere. A
                // run that ended first is refused by that transition before
                // this handle is called.
                SessionError::NotRunning { .. } => Ok(()),
                err => Err(err),
            })
            .map_err(|err| CoreExecutorError::control_failed_runtime(err.to_string()))
    }

    async fn prepare_turn_boundary_delivery(
        &self,
        expected_run_id: &CoreRunId,
        delivery: meerkat_core::TurnBoundaryDelivery,
    ) -> Result<
        meerkat_core::lifecycle::CoreBoundaryStageOutput,
        meerkat_core::CoreBoundaryStageError,
    > {
        self.session_service
            .prepare_turn_boundary_delivery_for_active_turn(
                &self.bridge_session_id,
                expected_run_id,
                delivery,
            )
            .await
    }
}

#[cfg(feature = "runtime-adapter")]
struct MobSessionServiceInterruptHandle {
    session_service: Arc<dyn MobSessionService>,
    runtime_adapter: Arc<MeerkatMachine>,
    bridge_session_id: SessionId,
}

#[cfg(feature = "runtime-adapter")]
struct MobSessionTerminalPublicationHandle {
    session_service: Arc<dyn MobSessionService>,
    actor_witness: meerkat_session::LiveSessionActorWitness,
}

#[cfg(feature = "runtime-adapter")]
struct MobSessionTurnFinalizationBoundaryHandle {
    session_service: Arc<dyn MobSessionService>,
    bridge_session_id: SessionId,
}

#[cfg(feature = "runtime-adapter")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl CoreExecutorTurnFinalizationBoundaryHandle for MobSessionTurnFinalizationBoundaryHandle {
    async fn acquire(
        &self,
    ) -> Result<Box<dyn CoreExecutorTurnFinalizationGuard>, CoreExecutorError> {
        self.session_service
            .acquire_runtime_turn_finalization_guard(&self.bridge_session_id)
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }
}

#[cfg(feature = "runtime-adapter")]
pub(super) struct MobSessionRuntimePostStopCleanupHandle {
    session_service: Arc<dyn MobSessionService>,
    bridge_session_id: SessionId,
    state: Arc<RuntimeSessionState>,
    runtime_sessions: Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
}

#[cfg(feature = "runtime-adapter")]
struct MobPreparedSessionActorCleanupHandle {
    session_service: Arc<dyn MobSessionService>,
    actor_witness_slot: meerkat_session::LiveSessionActorWitnessSlot,
}

#[cfg(feature = "runtime-adapter")]
impl MobPreparedSessionActorCleanupHandle {
    async fn cleanup(&self, under_turn_boundary: bool) -> Result<(), CoreExecutorError> {
        let Some(actor_witness) = self.actor_witness_slot.witness() else {
            return Ok(());
        };
        let _turn_finalization_guard = if under_turn_boundary {
            None
        } else {
            Some(
                self.session_service
                    .acquire_runtime_turn_finalization_guard(actor_witness.session_id())
                    .await
                    .map_err(CoreExecutorError::apply_failed_from_session_error)?,
            )
        };
        self.session_service
            .discard_live_session_actor_under_runtime_turn_boundary(&actor_witness)
            .await
            .map(|_| ())
            .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))
    }
}

#[cfg(feature = "runtime-adapter")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl CoreExecutorPostStopCleanupHandle for MobPreparedSessionActorCleanupHandle {
    fn durability_reload_cleanup_capability(
        &self,
    ) -> meerkat_core::lifecycle::core_executor::CoreDurabilityReloadCleanupCapability {
        meerkat_core::lifecycle::core_executor::CoreDurabilityReloadCleanupCapability::ProcessLocalNonTerminal
    }

    async fn prepare_durability_reload_cleanup(&self) -> Result<(), CoreExecutorError> {
        // Degraded cleanup for a prepared materialization is deliberately a
        // no-op (the machine has already fenced it), so there is no
        // service-local identity to bind before publication.
        Ok(())
    }

    async fn cleanup_after_runtime_stop_terminalized(&self) -> Result<(), CoreExecutorError> {
        self.cleanup(false).await
    }

    async fn cleanup_after_runtime_stop_terminalized_under_turn_finalization_boundary(
        &self,
    ) -> Result<(), CoreExecutorError> {
        self.cleanup(true).await
    }

    async fn cleanup_after_durability_reload_required(&self) -> Result<(), CoreExecutorError> {
        // The actor that owns retirement may itself be awaiting this machine
        // coordinator. Degraded cleanup therefore cannot acquire B or
        // synchronously discard that actor. The machine has already fenced
        // the prepared materialization; the actor's normal retirement path
        // owns its subsequent lifecycle cleanup.
        Ok(())
    }
}

#[cfg(feature = "runtime-adapter")]
pub(super) async fn install_prepared_mob_session_executor_handles(
    session_service: Arc<dyn MobSessionService>,
    adapter: Arc<MeerkatMachine>,
    prepared: &PreparedSessionMaterialization,
    actor_witness_slot: meerkat_session::LiveSessionActorWitnessSlot,
) -> Result<(), meerkat_runtime::RuntimeDriverError> {
    let session_id = prepared.session_id().clone();
    adapter
        .install_prepared_session_executor_handles(
            prepared.bindings(),
            Arc::new(MobSessionServiceInterruptHandle {
                session_service: Arc::clone(&session_service),
                runtime_adapter: Arc::clone(&adapter),
                bridge_session_id: session_id.clone(),
            }),
            Arc::new(MobPreparedSessionActorCleanupHandle {
                session_service,
                actor_witness_slot,
            }),
        )
        .await
}

#[cfg(feature = "runtime-adapter")]
impl MobSessionRuntimePostStopCleanupHandle {
    pub(super) fn new(
        session_service: Arc<dyn MobSessionService>,
        bridge_session_id: SessionId,
        state: Arc<RuntimeSessionState>,
        runtime_sessions: Arc<RwLock<HashMap<SessionId, Arc<RuntimeSessionState>>>>,
    ) -> Self {
        Self {
            session_service,
            bridge_session_id,
            state,
            runtime_sessions,
        }
    }

    async fn cleanup(
        &self,
        under_turn_boundary: bool,
        mark_terminalized: bool,
    ) -> Result<(), CoreExecutorError> {
        let _turn_finalization_guard = if under_turn_boundary {
            None
        } else {
            Some(
                self.session_service
                    .acquire_runtime_turn_finalization_guard(&self.bridge_session_id)
                    .await
                    .map_err(CoreExecutorError::apply_failed_from_session_error)?,
            )
        };
        let _operation_guard = self.state.operation_guard().await;
        let _ = self.state.mark_cleanup_scheduled();
        // This callback is retained by the machine's exact attachment and is
        // invoked only inside that attachment's unregister saga. The machine
        // prevents replacement from crossing the retained mutation fence,
        // while the service boundary above prevents actor replacement. The
        // sidecar map is therefore only a compare-and-remove index, never the
        // authority that decides whether this exact actor may be discarded.
        let actor_witness = self.state.actor_witness().ok_or_else(|| {
            CoreExecutorError::control_failed_runtime(format!(
                "runtime sidecar for session '{}' has no exact live actor witness",
                self.bridge_session_id
            ))
        })?;
        let discard = self
            .session_service
            .discard_live_session_actor_under_runtime_turn_boundary(&actor_witness)
            .await;
        if let Err(error) = discard
            && !matches!(error, SessionError::NotFound { .. })
        {
            return Err(CoreExecutorError::control_failed_runtime(error.to_string()));
        }

        let mut runtime_sessions = self.runtime_sessions.write().await;
        if runtime_sessions
            .get(&self.bridge_session_id)
            .is_some_and(|current| same_runtime_attachment(current, &self.state))
        {
            runtime_sessions.remove(&self.bridge_session_id);
        }
        drop(runtime_sessions);
        self.state.clear_queued_turns().await;
        if mark_terminalized {
            self.state.mark_retired();
        }
        Ok(())
    }
}

#[cfg(feature = "runtime-adapter")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl CoreExecutorPostStopCleanupHandle for MobSessionRuntimePostStopCleanupHandle {
    fn durability_reload_cleanup_capability(
        &self,
    ) -> meerkat_core::lifecycle::core_executor::CoreDurabilityReloadCleanupCapability {
        meerkat_core::lifecycle::core_executor::CoreDurabilityReloadCleanupCapability::ProcessLocalNonTerminal
    }

    async fn prepare_durability_reload_cleanup(&self) -> Result<(), CoreExecutorError> {
        // Degraded cleanup retires only this attachment's process-local
        // sidecar custody through state the handle already owns; no
        // service-local identity needs binding before publication.
        Ok(())
    }

    async fn cleanup_after_runtime_stop_terminalized(&self) -> Result<(), CoreExecutorError> {
        self.cleanup(false, true).await
    }

    async fn cleanup_after_runtime_stop_terminalized_under_turn_finalization_boundary(
        &self,
    ) -> Result<(), CoreExecutorError> {
        self.cleanup(true, true).await
    }

    async fn cleanup_after_durability_reload_required(&self) -> Result<(), CoreExecutorError> {
        // Degraded runtime disposal is process-shell cleanup, not actor
        // retirement. The retirement actor may be the caller awaiting this
        // exact machine coordinator, so acquiring B or discarding it here
        // would self-deadlock. Mechanically retire only this attachment's
        // sidecar custody; the actor continues ordinary detach/archive after
        // the machine installs the recovered cold successor.
        let _ = self.state.mark_cleanup_scheduled();
        let mut runtime_sessions = self.runtime_sessions.write().await;
        if runtime_sessions
            .get(&self.bridge_session_id)
            .is_some_and(|current| same_runtime_attachment(current, &self.state))
        {
            runtime_sessions.remove(&self.bridge_session_id);
        }
        drop(runtime_sessions);
        self.state.clear_queued_turns().await;
        Ok(())
    }
}

#[cfg(feature = "runtime-adapter")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl CoreExecutorPublicationHandle for MobSessionTerminalPublicationHandle {
    async fn publish_interaction_terminals(
        &self,
        events: &[meerkat_core::event::AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        CoreExecutorError,
    > {
        self.session_service
            .publish_interaction_terminals_for_actor(&self.actor_witness, events)
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }

    fn actor_identity(&self) -> Option<meerkat_core::lifecycle::CoreExecutorActorIdentity> {
        Some(self.actor_witness.executor_actor_identity())
    }

    /// The member service's own boundary of this actor's session, the
    /// endpoint the member executor's runtime loop holds across each turn.
    #[cfg(not(target_arch = "wasm32"))]
    fn turn_finalization_boundary(
        &self,
    ) -> Option<Arc<dyn CoreExecutorTurnFinalizationBoundaryHandle>> {
        Some(Arc::new(MobSessionTurnFinalizationBoundaryHandle {
            session_service: Arc::clone(&self.session_service),
            bridge_session_id: self.actor_witness.session_id().clone(),
        }))
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn pin_actor_controller_under_turn_boundary(
        &self,
    ) -> Result<meerkat_core::ControllerModelClient, CoreExecutorError> {
        self.session_service
            .pin_controller_client_under_runtime_turn_boundary(&self.actor_witness)
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }

    async fn publish_settled_run_terminal(
        &self,
        settled: &meerkat_core::lifecycle::SettledRunTerminal,
    ) -> Result<(), CoreExecutorError> {
        self.session_service
            .publish_settled_run_terminal_for_actor(&self.actor_witness, settled)
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }
}

#[cfg(feature = "runtime-adapter")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl CoreExecutorInterruptHandle for MobSessionServiceInterruptHandle {
    async fn hard_cancel_run_if_current(
        &self,
        expected_run_id: &CoreRunId,
        _reason: String,
    ) -> Result<bool, CoreExecutorError> {
        self.session_service
            .interrupt_run_with_machine_authority(
                &self.bridge_session_id,
                expected_run_id,
                self.runtime_adapter.session_control_authority(),
            )
            .await
            .or_else(|err| match err {
                SessionError::NotRunning { .. } => Ok(false),
                err => Err(err),
            })
            .map_err(|err| CoreExecutorError::control_failed_runtime(err.to_string()))
    }

    async fn suspend_run_if_current(
        &self,
        expected_run_id: &CoreRunId,
        _reason: String,
    ) -> Result<bool, CoreExecutorError> {
        self.session_service
            .suspend_run_with_machine_authority(
                &self.bridge_session_id,
                expected_run_id,
                self.runtime_adapter.session_control_authority(),
            )
            .await
            .or_else(|err| match err {
                SessionError::NotRunning { .. } => Ok(false),
                err => Err(err),
            })
            .map_err(|err| CoreExecutorError::control_failed_runtime(err.to_string()))
    }
}

/// A member's lost host runtime check, the precondition of its shared
/// pre-dequeue handle (the runtime's realization of committed model-routing
/// handoffs): the member's session service checks that the member's session
/// task did not end with the host's runtime. A realization reconfigures the
/// live actor, so for a member whose host's runtime stopped it would fail,
/// and the runtime loop's cleanup would then end the queued inputs as
/// stopped; the check degrades the registration first, so the loop leaves
/// them to the session's next registration.
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
struct MemberHostRuntimeCheck {
    session_service: Arc<dyn MobSessionService>,
    session_id: SessionId,
}

#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
#[async_trait::async_trait]
impl meerkat_runtime::PreDequeueHostRuntimeCheck for MemberHostRuntimeCheck {
    async fn lost_host_runtime_refusal(&self) -> Option<String> {
        self.session_service
            .runtime_turn_lost_its_host_runtime(&self.session_id, None)
            .await
            .then(|| {
                format!(
                    "member session '{}' lost its session task to the runtime it ran on; its \
                     queued work is left to the session's next registration",
                    self.session_id
                )
            })
    }
}

#[cfg(feature = "runtime-adapter")]
fn runtime_llm_reconfigure_request_from_primitive(
    primitive: &RunPrimitive,
) -> Option<meerkat_runtime::SessionLlmReconfigureRequest> {
    let metadata = primitive.turn_metadata()?;
    // A resumed run continues under the LLM identity its first dispatch
    // applied: that reconfigure saved the session with it before the run's
    // first round commit, and the resumed actor, seeded from the run's
    // provisional tail, carries it. Until the run commits, that actor reads
    // as ahead of the committed boundary, so the reconfigure's live reads
    // and its save cannot run for it.
    if metadata.execution_kind == Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumeRun) {
        return None;
    }
    if metadata.model.is_none()
        && metadata.provider.is_none()
        && metadata.self_hosted_server_id.is_none()
        && metadata.provider_params.is_none()
        && metadata.reasoning_effort.is_none()
        && metadata.auth_binding.is_none()
    {
        return None;
    }
    Some(meerkat_runtime::SessionLlmReconfigureRequest {
        model: metadata
            .model
            .as_ref()
            .map(|model| model.as_str().to_string()),
        provider: metadata
            .provider
            .as_ref()
            .map(|provider| provider.as_str().to_string()),
        self_hosted_server_id: metadata.self_hosted_server_id.clone(),
        provider_params: metadata.provider_params.clone(),
        reasoning_effort: metadata.reasoning_effort.clone(),
        auth_binding: metadata.auth_binding.clone(),
    })
}

/// The apply failure of a member turn whose LLM reconfiguration failed
/// before the turn. A reconfiguration refused for its `reasoning_effort`
/// level keeps the typed refusal as the failure's reason, so the failed
/// turn's error carries it and a surface answers the turn with the refusal
/// it answers a refused build with. Any other failure carries no reason.
#[cfg(feature = "runtime-adapter")]
fn member_reconfigure_apply_failure(
    message: String,
    error: &meerkat_runtime::RuntimeDriverError,
) -> CoreExecutorError {
    use meerkat_core::lifecycle::core_executor::CoreApplyFailureCause;
    let cause = CoreApplyFailureCause::runtime_turn(message);
    CoreExecutorError::apply_failed(match error {
        meerkat_runtime::RuntimeDriverError::ReasoningEffortRefused(refusal) => cause.with_reason(
            meerkat_core::event::AgentErrorReason::ReasoningEffortRefused {
                refusal: refusal.clone(),
            },
        ),
        _ => cause,
    })
}

#[cfg(feature = "runtime-adapter")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl CoreExecutor for MobSessionRuntimeExecutor {
    fn supports_work_authorization(&self) -> bool {
        true
    }
    fn boundary_handle(&self) -> Option<Arc<dyn CoreExecutorBoundaryHandle>> {
        Some(Arc::new(MobSessionRuntimeBoundaryHandle {
            session_service: Arc::clone(&self.session_service),
            runtime_adapter: Arc::clone(&self.runtime_adapter),
            bridge_session_id: self.bridge_session_id.clone(),
        }))
    }

    fn interrupt_handle(&self) -> Option<Arc<dyn CoreExecutorInterruptHandle>> {
        Some(Arc::new(MobSessionServiceInterruptHandle {
            session_service: Arc::clone(&self.session_service),
            runtime_adapter: Arc::clone(&self.runtime_adapter),
            bridge_session_id: self.bridge_session_id.clone(),
        }))
    }

    fn publication_handle(&self) -> Option<Arc<dyn CoreExecutorPublicationHandle>> {
        let actor_witness = self.state.actor_witness()?;
        Some(Arc::new(MobSessionTerminalPublicationHandle {
            session_service: Arc::clone(&self.session_service),
            actor_witness,
        }))
    }

    fn machine_managed_post_stop_unregister(&self) -> bool {
        true
    }

    fn post_stop_cleanup_handle(&self) -> Option<Arc<dyn CoreExecutorPostStopCleanupHandle>> {
        Some(Arc::new(MobSessionRuntimePostStopCleanupHandle {
            session_service: Arc::clone(&self.session_service),
            bridge_session_id: self.bridge_session_id.clone(),
            state: Arc::clone(&self.state),
            runtime_sessions: Arc::clone(&self.runtime_sessions),
        }))
    }

    fn turn_finalization_boundary_handle(
        &self,
    ) -> Option<Arc<dyn CoreExecutorTurnFinalizationBoundaryHandle>> {
        Some(Arc::new(MobSessionTurnFinalizationBoundaryHandle {
            session_service: Arc::clone(&self.session_service),
            bridge_session_id: self.bridge_session_id.clone(),
        }))
    }

    /// The one shared realization handle, with the member's lost host runtime
    /// check as its precondition.
    ///
    /// Mob members are ordinary runtime-backed sessions; a member that stages a
    /// permanent switch must get the same cross-run realization the top-level
    /// surfaces get, or the feature would silently be surface-conditional.
    ///
    /// Constructed from `meerkat_runtime`, which owns the single
    /// implementation the facade re-exports. Mob depends on the runtime but not
    /// on the facade's `session-store` feature, so calling it here is what
    /// makes "the same handle everywhere" true under every feature selection
    /// rather than only under workspace unification.
    ///
    /// Native-only because a browser runtime has no durable session to carry a
    /// committed handoff, and never registers the builtin that writes one. On
    /// wasm32 the trait default (`None`) applies, which is the correct
    /// declaration rather than a stub.
    #[cfg(not(target_arch = "wasm32"))]
    fn pre_dequeue_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPreDequeueHandle>> {
        Some(
            meerkat_runtime::persistent_runtime_pre_dequeue_handle_with_host_runtime_check(
                Arc::clone(&self.runtime_adapter),
                self.bridge_session_id.clone(),
                Arc::new(MemberHostRuntimeCheck {
                    session_service: Arc::clone(&self.session_service),
                    session_id: self.bridge_session_id.clone(),
                }),
            ),
        )
    }

    /// Typed system notices (such as an interrupted-run notice after an
    /// abrupt host stop) are recorded through the member's session service
    /// without a turn.
    #[cfg(not(target_arch = "wasm32"))]
    fn transcript_notice_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorTranscriptNoticeHandle>> {
        Some(Arc::new(MobTranscriptNoticeHandle {
            session_service: Arc::clone(&self.session_service),
            session_id: self.bridge_session_id.clone(),
        }))
    }

    async fn apply(
        &mut self,
        run_id: CoreRunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        if let Some(reason) = primitive.peer_response_terminal_apply_intent_violation() {
            return Err(CoreExecutorError::apply_failed_primitive_rejected(
                reason.to_string(),
            ));
        }
        // A member whose session task ended with the host's runtime cannot
        // run this turn, and the steps ahead of the service apply (the
        // per-turn LLM reconfigure) would fail on the lost actor and record
        // the run as failed. The session service degrades the member's
        // registration first, so the runtime loop leaves the run to the
        // session's next registration, as the service apply does for a turn
        // the stop cut short. A resumed run runs no such step (see
        // `runtime_llm_reconfigure_request_from_primitive`); for it this
        // check is a backstop ahead of the service apply's own.
        if self
            .session_service
            .runtime_turn_lost_its_host_runtime(&self.bridge_session_id, Some(&run_id))
            .await
        {
            return Err(CoreExecutorError::apply_failed_runtime_turn(format!(
                "member session '{}' lost its session task to the runtime it ran on; run \
                 {run_id} is left to the session's next registration",
                self.bridge_session_id
            )));
        }

        let contributing_input_ids = primitive.contributing_input_ids().to_vec();
        let queued_context = self
            .state
            .take_turn_context_for_inputs(&contributing_input_ids)
            .await;
        let (event_tx, mut llm_identity_application) = match queued_context {
            Some(context) => context.into_executor_parts(),
            None => (None, PendingMemberTurnLlmIdentityApplication::default()),
        };
        // The runtime has already resolved handling_mode routing (Queue vs
        // Steer) before the executor fires. The session-service start_turn
        // path only supports Queue — Steer semantics are realized by the
        // runtime ingress, not by the executor. render_metadata is
        // runtime-owned and must not leak into the session-service path;
        // strip it from turn_metadata and pass None at the request level.
        let executor_turn_metadata = primitive.turn_metadata().map(|meta| {
            let mut m = meta.clone();
            m.handling_mode = Some(meerkat_core::types::HandlingMode::Queue);
            m.render_metadata = None;
            m
        });
        let mut req = StartTurnRequest {
            injected_context: Vec::new(),
            prompt: primitive.extract_content_input(),
            system_prompt: None,
            event_tx,
            runtime: meerkat_core::service::StartTurnRuntimeSemantics::new(
                meerkat_core::types::HandlingMode::Queue,
                primitive
                    .turn_metadata()
                    .and_then(|meta| meta.turn_tool_overlay.clone()),
                executor_turn_metadata,
            )
            .with_work_authorization(
                primitive
                    .turn_metadata()
                    .and_then(|meta| meta.work_authorization.clone()),
            )
            .with_typed_turn_appends(primitive.typed_turn_appends()),
        };
        meerkat::surface::inject_workgraph_attention_turn_overlay(
            self.session_service.as_ref(),
            self.workgraph_service.as_ref(),
            &self.bridge_session_id,
            &mut req,
        )
        .await
        .map_err(|error| CoreExecutorError::apply_failed_primitive_rejected(error.to_string()))?;

        // A per-turn LLM selection belongs to this exact serialized runtime
        // primitive, not to admission-time mutation of shared session state.
        // The applied signal is the canonical resolver's actual identity and
        // remains valid even if the subsequent turn or finalization fails.
        if let Some(request) = runtime_llm_reconfigure_request_from_primitive(&primitive) {
            let report = self
                .runtime_adapter
                .reconfigure_session_llm_identity_under_turn_finalization_boundary(
                    &self.bridge_session_id,
                    request,
                )
                .await
                .map_err(|error| {
                    let message = format!(
                        "failed to reconfigure member session '{}' LLM identity for run {run_id}: {error}",
                        self.bridge_session_id
                    );
                    llm_identity_application.resolve_internal_failure(message.clone());
                    member_reconfigure_apply_failure(message, &error)
                })?;
            llm_identity_application.resolve_success(Some(report.new_identity));
        } else {
            llm_identity_application.resolve_success(None);
        }

        self.session_service
            .apply_runtime_turn(
                &self.bridge_session_id,
                run_id,
                req,
                match &primitive {
                    RunPrimitive::StagedInput(staged) => staged.boundary,
                    _ => RunApplyBoundary::Immediate,
                },
                contributing_input_ids,
            )
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }

    async fn checkpoint_committed_session_snapshot(
        &mut self,
        session_snapshot: Arc<Vec<u8>>,
    ) -> Result<(), CoreExecutorError> {
        self.session_service
            .checkpoint_committed_runtime_session_snapshot_under_turn_finalization_boundary(
                &self.bridge_session_id,
                session_snapshot,
            )
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)?;
        #[cfg(feature = "openai-live")]
        self.runtime_adapter
            .notify_committed_live_context(&self.bridge_session_id);
        Ok(())
    }

    async fn acknowledge_committed_session_boundary(
        &mut self,
        authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), CoreExecutorError> {
        self.session_service
            .acknowledge_committed_runtime_session_boundary_under_turn_finalization_boundary(
                &self.bridge_session_id,
                authority,
            )
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)?;
        #[cfg(feature = "openai-live")]
        self.runtime_adapter
            .notify_committed_live_context(&self.bridge_session_id);
        Ok(())
    }

    async fn reconcile_committed_compaction_projections(
        &mut self,
        intents: &[meerkat_core::CompactionProjectionIntent],
    ) -> Result<(), CoreExecutorError> {
        self.session_service
            .reconcile_runtime_compaction_projections(&self.bridge_session_id, intents.to_vec())
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn acknowledge_compaction_finalization(
        &mut self,
        authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), CoreExecutorError> {
        self.session_service
            .acknowledge_runtime_compaction_finalization(&self.bridge_session_id, authority)
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn abort_uncommitted_compaction_projections(&mut self) -> Result<(), CoreExecutorError> {
        self.session_service
            .abort_uncommitted_compaction_projections(&self.bridge_session_id)
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn abort_rejected_run_projections(&mut self) -> Result<(), CoreExecutorError> {
        self.session_service
            .abort_rejected_runtime_run_projections(&self.bridge_session_id)
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn publish_boundary_appends_discarded(
        &mut self,
        discarded: &meerkat_core::event::BoundaryAppendsDiscarded,
    ) -> Result<(), CoreExecutorError> {
        let actor_witness = self.state.actor_witness().ok_or_else(|| {
            CoreExecutorError::control_failed_runtime(format!(
                "runtime sidecar for session '{}' has no exact actor witness for boundary discard publication",
                self.bridge_session_id,
            ))
        })?;
        self.session_service
            .publish_boundary_appends_discarded_for_actor(&actor_witness, discarded)
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }

    async fn publish_interaction_terminals(
        &mut self,
        events: &[meerkat_core::event::AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        CoreExecutorError,
    > {
        let actor_witness = self.state.actor_witness().ok_or_else(|| {
            CoreExecutorError::control_failed_runtime(format!(
                "runtime sidecar for session '{}' has no exact live actor witness for terminal publication",
                self.bridge_session_id
            ))
        })?;
        MobSessionTerminalPublicationHandle {
            session_service: Arc::clone(&self.session_service),
            actor_witness,
        }
        .publish_interaction_terminals(events)
        .await
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        self.session_service
            .cancel_current_after_boundary_with_machine_authority(
                &self.bridge_session_id,
                self.runtime_adapter.session_control_authority(),
            )
            .await
            .or_else(|err| match err {
                SessionError::NotRunning { .. } => Ok(()),
                err => Err(err),
            })
            .map_err(|err| CoreExecutorError::control_failed_runtime(err.to_string()))
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn cleanup_after_runtime_stop_terminalized(&mut self) -> Result<(), CoreExecutorError> {
        MobSessionRuntimePostStopCleanupHandle {
            session_service: Arc::clone(&self.session_service),
            bridge_session_id: self.bridge_session_id.clone(),
            state: Arc::clone(&self.state),
            runtime_sessions: Arc::clone(&self.runtime_sessions),
        }
        .cleanup_after_runtime_stop_terminalized()
        .await
    }
}

#[cfg(feature = "runtime-adapter")]
impl SessionBackend {
    /// Provision a member up to (not including) its publication: the
    /// saga of [`MobProvisioner::provision_member`] through actor creation
    /// and final built-surface verification. The returned owner finishes
    /// it.
    async fn provision_member_until_created(
        &self,
        mut req: ProvisionMemberRequest,
    ) -> Result<ProvisionFinish, MobError> {
        // Every cancellation-sensitive resource below is represented by an
        // exact RAII lease. Keep the saga in the caller task so a successful
        // receipt can never be detached and dropped without publishing its
        // rollback capability to the owning PendingProvision.
        let backend = self;
        // A held setup's bound, checked after each unbounded step below and
        // before the next effect.
        let held_bound = req.held_bound.take();
        // Members build in the mob realm, and the factory refuses WorkGraph
        // tools whose namespace grant names any other realm. The host's
        // default dispatcher is scoped to the host realm, so every member
        // build that resolves WorkGraph on receives this mob's scoped
        // service and its grant instead. A build with WorkGraph off ignores
        // both.
        if let (Some(workgraph), Some(build)) = (
            backend.workgraph_service.as_ref(),
            req.create_session.build.as_mut(),
        ) && build.workgraph_tools.is_none()
        {
            build.workgraph_namespace_grant = Some(workgraph.namespace_grant().clone());
            build.workgraph_tools = Some(Arc::new(meerkat::WorkGraphToolSurface::new(
                workgraph.clone(),
            )));
        }
        // Every member build carries its external tools inside this runtime's
        // receiver for its session, whatever the member's mob tools: the
        // agent factory binds the session's live mob operator authority to
        // the session's external tools, and the runtime's read of a member
        // session's spawn grant reads only what the receiver recorded
        // (`MemberSessionAuthorities`).
        // The receiver forwards everything else to the tools it wraps; one
        // that wraps none only observes, and the factory composes the build
        // as one with no external tools.
        if let Some(build) = req.create_session.build.as_mut()
            && let Some(session_id) = build
                .resume_session
                .as_ref()
                .map(|session| session.id().clone())
        {
            let receiver = backend
                .member_session_authorities
                .receiver(session_id, build.external_tools.take());
            build.external_tools = Some(Arc::new(receiver));
        }
        let session_origin = req.session_origin;
        let mut requested_materialization = match session_origin {
            ProvisionSessionOrigin::Fresh => {
                if req.authorized_resume.is_some() {
                    return Err(MobError::Internal(
                        "fresh provision carried durable resume authority".to_string(),
                    ));
                }
                RequestedSessionMaterialization::Fresh
            }
            ProvisionSessionOrigin::RevivedRetired => {
                return Err(MobError::Internal(
                    "RevivedRetired is a provision outcome and cannot be supplied as a cold-boot materialization intent"
                        .to_string(),
                ));
            }
            ProvisionSessionOrigin::ResumedDurable => {
                let resume_id = req
                    .create_session
                    .build
                    .as_ref()
                    .and_then(|build| build.resume_session.as_ref())
                    .map(|session| session.id().clone())
                    .ok_or_else(|| {
                        MobError::Internal(
                            "resumed durable provision omitted its resume session identity"
                                .to_string(),
                        )
                    })?;
                let authorized = match req.authorized_resume.take() {
                    Some(authorized) => authorized,
                    None => backend
                        .session_service
                        .materialize_session_resume_verdict(&resume_id)
                        .await
                        .map_err(MobError::SessionError)?
                        .into_authorized()
                        .map_err(super::session_service::SessionResumeRejection::into_mob_error)?,
                };
                if authorized.session.id() != &resume_id {
                    return Err(MobError::Internal(format!(
                        "resume authority for '{resume_id}' returned body for '{}'",
                        authorized.session.id()
                    )));
                }
                let super::session_service::AuthorizedSessionResume {
                    authority,
                    materialization,
                    session,
                    preparation,
                    ..
                } = authorized;
                if !preparation.matches_authority(&authority) {
                    return Err(MobError::Internal(format!(
                        "resume preparation receipt for '{resume_id}' was not issued for the carried authority"
                    )));
                }
                req.create_session
                    .build
                    .as_mut()
                    .ok_or_else(|| {
                        MobError::Internal(
                            "resumed durable provision lost its build configuration".to_string(),
                        )
                    })?
                    .resume_existing_session(*session);
                RequestedSessionMaterialization::Resume {
                    materialization,
                    authority,
                    preparation: Some(preparation),
                }
            }
        };
        let mut actor_materialization_route = requested_materialization.actor_route()?;
        let missing_live_revival =
            req.runtime_revival_intent == RuntimeRevivalIntent::MissingLiveMaterialization;
        let local_materialization_mode = if missing_live_revival {
            meerkat_runtime::LocalSessionMaterializationMode::MissingLiveRevival
        } else {
            meerkat_runtime::LocalSessionMaterializationMode::Ordinary
        };
        tracing::debug!(
            binding = ?req.binding,
            peer_name = %req.peer_name,
            "SessionBackend::provision_member start"
        );
        let admitted_bridge_session_id = req
            .create_session
            .build
            .as_ref()
            .and_then(|build| build.resume_session.as_ref())
            .map(|session| session.id().clone());
        // Prepare local session resources for the factory. The authoritative
        // mob binding is emitted later by the routed
        // RequestRuntimeBinding -> PrepareBindings path, after MobMachine has
        // committed the member-owned AgentRuntimeId and fence.
        // A missing-live revival replaces a runtime incarnation that is gone;
        // observe its ops binding now so the stale one can be released by
        // exact compare before the new registration is bound. A cold restore
        // whose session still holds a parent-owned binding in this process
        // (the wake of a coordinator-owned worker that was released, or whose
        // runtime tore its idle executor down, here: its binding stays with
        // the coordinator's still-open registry) is rebound the same way,
        // under the owner context that binding preserves. A cold restore in a
        // process that never bound the session (a boot) observes none, and a
        // member's own binding left by its retired registration is replaced
        // by the ordinary bind.
        let superseded_ops_binding = match req.runtime_revival_intent {
            RuntimeRevivalIntent::MissingLiveMaterialization => {
                admitted_bridge_session_id.as_ref().and_then(|session_id| {
                    backend
                        .ops_adapter
                        .capture_session_binding_witness(session_id)
                })
            }
            RuntimeRevivalIntent::ColdRestore => {
                admitted_bridge_session_id.as_ref().and_then(|session_id| {
                    backend
                        .ops_adapter
                        .capture_session_binding_witness(session_id)
                        .filter(|witness| witness.is_parent_owned(session_id))
                })
            }
            RuntimeRevivalIntent::None | RuntimeRevivalIntent::RespawnRestore => None,
        };
        let rebind_superseded_ops_binding =
            missing_live_revival || superseded_ops_binding.is_some();
        // Only a restored member's revival or boot restore settles a host
        // refusal of its registration itself; spawns keep the transaction's
        // own rollback and the host's own error.
        let restored_member =
            missing_live_revival || req.runtime_revival_intent == RuntimeRevivalIntent::ColdRestore;
        let mut restored_refusal_cleanup = restored_member.then(|| {
            let member = req
                .create_session
                .build
                .as_ref()
                .and_then(|build| build.mob_member_binding.as_ref())
                .map_or(req.peer_name.as_str(), |binding| binding.member.as_str());
            RestoredMemberRefusalCleanup {
                member_id: AgentIdentity::from(member),
                ops_adapter: Arc::clone(&backend.ops_adapter),
                superseded_ops_binding: superseded_ops_binding.clone(),
            }
        });
        let mut prepared_ops_binding: Option<(SessionId, Arc<dyn OpsLifecycleRegistry>)> = None;
        if backend.member_runtime_registration_hook.is_some() && backend.runtime_adapter.is_none() {
            return Err(MobError::Internal(
                "member registration hook requires the canonical runtime adapter".into(),
            ));
        }
        // A durable worker owes its resume gate bind on the registration its
        // owned create prepares (see `create_owned_with_route`). It is
        // resolved before anything is held, so a worker that cannot carry
        // its gate is refused before anything is created.
        let mut durable_resume = backend.durable_resume_bind(&req)?;
        let mut prepared_materialization: Option<PreparedSessionMaterialization> = None;
        let mut attached_actor_recovery: Option<(
            PreparedAttachedSessionActorRecovery,
            Arc<RuntimeSessionState>,
        )> = None;
        let mut recovered_attached_state: Option<Arc<RuntimeSessionState>> = None;
        let mut attached_surface_check: Option<(
            Arc<dyn super::MemberRuntimeRegistrationHook>,
            super::MemberRuntimeBuildIdentity,
        )> = None;
        let mut materialization_turn_boundary: Option<RuntimeTurnFinalizationBoundaryLease> = None;
        let actor_witness_slot = meerkat_session::LiveSessionActorWitnessSlot::default();
        let pre_registered_bridge_session_id = if let Some(adapter) = &backend.runtime_adapter {
            if req.create_session.build.is_none() {
                req.create_session.build =
                    Some(meerkat_core::service::SessionBuildOptions::default());
            }
            let member_bridge_session_id = req
                .create_session
                .build
                .as_ref()
                .and_then(|b| b.resume_session.as_ref())
                .map(|s| s.id().clone())
                .unwrap_or_else(|| {
                    let id = SessionId::new();
                    if let Some(ref mut build) = req.create_session.build {
                        build.mint_session_with_id(id.clone());
                    }
                    id
                });
            // A missing-live revival rebuilds the actor on this same
            // registration. An ordinary exit of its removed predecessor joins
            // the release of that predecessor's MCP router lineages. Join it
            // here, with no boundary held; the exact attachment is then
            // re-read and revalidated under B below, before M. The join is
            // not a cleanup receipt: an aborted or panicked predecessor drops
            // its router without releasing its lineages and the join reports
            // no failure, so the surface's lineage fence, not this join, is
            // what keeps the rebuilt actor's own staging and connection safe.
            // A rebuild after such an abnormal exit is unqualified: it does
            // not claim the predecessor's cleanup completed.
            if missing_live_revival {
                backend
                    .session_service
                    .await_removed_actor_exit(&member_bridge_session_id)
                    .await;
            }
            // A held setup whose bound already ended does not wait for B.
            if let Some(stop) = held_bound
                .as_ref()
                .and_then(super::held_spawn::HeldProvisionBound::ended_failure)
            {
                return Err(stop);
            }
            // Global order is B -> M -> R. Acquire the stable service boundary
            // before asking the machine to mint the exact materialization
            // claim, and retain it through actor creation, attachment commit,
            // receipt construction, or exact rollback.
            materialization_turn_boundary = Some(
                RuntimeTurnFinalizationBoundaryLease::acquire(
                    &backend.session_service,
                    &member_bridge_session_id,
                )
                .await?,
            );
            // The acquisition is not raced; once it returns, a held setup's
            // bound is checked before anything is prepared under B, which this
            // return releases.
            if let Some(stop) = held_bound
                .as_ref()
                .and_then(super::held_spawn::HeldProvisionBound::ended_failure)
            {
                return Err(stop);
            }
            // MobMachine::Spawn routes the authoritative member runtime id
            // and fence token after the bridge session exists. This call only
            // needs the session-local handle bundle for AgentFactory.
            tracing::debug!(
                bridge_session_id = %member_bridge_session_id,
                "SessionBackend::provision_member preparing local session bindings"
            );
            let current_attachment =
                if missing_live_revival && backend.reload_materialization_claim.is_none() {
                    adapter
                        .current_executor_attachment_witness(&member_bridge_session_id)
                        .await
                } else {
                    None
                };
            if let Some(witness) = current_attachment {
                let state = backend
                    .runtime_sessions
                    .read()
                    .await
                    .get(&member_bridge_session_id)
                    .cloned()
                    .ok_or_else(|| {
                        MobError::Internal(format!(
                            "missing-live actor recovery for '{member_bridge_session_id}' found an exact machine attachment without its attachment-local mob sidecar; explicit resume is required"
                        ))
                    })?;
                if state.witness() != &witness
                    || !state.attachment_is_active(&witness)
                    || state.cleanup_scheduled()
                    || !state.queued_turn_owner.is_owned_by(&witness)
                {
                    return Err(MobError::Internal(format!(
                        "missing-live actor recovery for '{member_bridge_session_id}' found stale attachment-local mob state; explicit resume is required"
                    )));
                }
                let prepared = if let Some(hook) = backend.member_runtime_registration_hook.as_ref() {
                    // The member's installed destination is checked against
                    // the host's current expectation inside the same
                    // preparation that recovers the actor, under the gate
                    // its lease retains.
                    let registration = adapter
                        .current_session_registration_witness(&member_bridge_session_id)
                        .await
                        .ok_or_else(|| {
                            MobError::Internal(format!(
                                "actor-only recovery for '{member_bridge_session_id}' lost its registration"
                            ))
                        })?;
                    let (expected, identity) = super::registration_hook::expected_target(
                        hook.as_ref(),
                        &registration,
                        &req.create_session,
                    )
                    .await?;
                    let expected_mandate = hook.expected_agent_mandate(&identity).await?;
                    // The recovered construction is selected by its host
                    // like a new member's.
                    super::registration_hook::install_member_surface_gate(
                        adapter,
                        Arc::clone(hook),
                        &registration,
                        &identity,
                        &backend.member_surface_gate_routes,
                        None,
                        None,
                    )
                    .await?;
                    attached_surface_check = Some((Arc::clone(hook), identity));
                    adapter
                        .prepare_attached_session_actor_recovery_in_scope(
                            &registration,
                            &witness,
                            &expected,
                            expected_mandate.as_ref(),
                        )
                        .await
                } else {
                    adapter
                        .prepare_attached_session_actor_recovery(&witness)
                        .await
                }
                    .map_err(|error| {
                        MobError::Internal(format!(
                            "prepare exact attached actor recovery for '{member_bridge_session_id}' failed: {error}"
                        ))
                    })?;
                let bindings = prepared.bindings_clone();
                let ops_registry = Arc::clone(bindings.ops_lifecycle());
                if let Some(ref mut build) = req.create_session.build {
                    hold_restored_member_listeners(&bindings, req.runtime_revival_intent);
                    build.runtime_build_mode =
                        meerkat_core::runtime_epoch::RuntimeBuildMode::SessionOwned(bindings);
                }
                prepared_ops_binding = Some((member_bridge_session_id.clone(), ops_registry));
                attached_actor_recovery = Some((prepared, state));
                tracing::debug!(
                    bridge_session_id = %member_bridge_session_id,
                    "SessionBackend::provision_member prepared actor-only recovery for exact attachment"
                );
            } else {
                #[cfg(test)]
                apply_provision_prepare_test_fault(adapter, &member_bridge_session_id).await?;
                #[cfg(target_arch = "wasm32")]
                let mut prepared = {
                    let adapter = Arc::clone(adapter);
                    let backend = backend.clone();
                    let bridge_session_id = member_bridge_session_id.clone();
                    let (reply_tx, reply_rx) = oneshot::channel();
                    tokio::spawn(async move {
                        let result = backend
                            .prepare_member_materialization(
                                &adapter,
                                bridge_session_id,
                                local_materialization_mode,
                            )
                            .await;
                        let _ = reply_tx.send(result);
                    });
                    reply_rx.await.map_err(|_| {
                        MobError::Internal(
                            "prepare local session bindings task was canceled".to_string(),
                        )
                    })?
                }
                .map_err(|e| {
                    backend.record_pre_effect_prepare_rejection(&e);
                    MobError::Internal(format!("prepare local session bindings failed: {e}"))
                })?;
                #[cfg(not(target_arch = "wasm32"))]
                let mut prepared = backend
                    .prepare_member_materialization(
                        adapter,
                        member_bridge_session_id.clone(),
                        local_materialization_mode,
                    )
                    .await
                    .map_err(|e| {
                        backend.record_pre_effect_prepare_rejection(&e);
                        MobError::Internal(format!(
                            "prepare local session materialization failed: {e}"
                        ))
                    })?;
                install_prepared_mob_session_executor_handles(
                    Arc::clone(&backend.session_service),
                    Arc::clone(adapter),
                    &prepared,
                    actor_witness_slot.clone(),
                )
                .await
                .map_err(|error| {
                    MobError::Internal(format!(
                        "install prepared session cleanup handles failed: {error}"
                    ))
                })?;
                tracing::debug!(
                    bridge_session_id = %member_bridge_session_id,
                    "SessionBackend::provision_member prepared exact local session materialization"
                );
                let bindings = prepared.bindings_clone();
                let ops_registry = Arc::clone(bindings.ops_lifecycle());
                if requested_materialization.requires_machine_revival() {
                    let authorization =
                        prepared.archived_resume_authorization().map_err(|error| {
                            MobError::Internal(format!(
                                "prepare exact archived-resume authorization failed: {error}"
                            ))
                        })?;
                    let resume_route = std::mem::replace(
                        &mut actor_materialization_route,
                        super::session_service::SessionActorMaterializationRoute::Fresh,
                    );
                    actor_materialization_route =
                        requested_materialization.authorize_revival(resume_route, authorization)?;
                }
                if let Some(ref mut build) = req.create_session.build {
                    hold_restored_member_listeners(&bindings, req.runtime_revival_intent);
                    build.runtime_build_mode =
                        meerkat_core::runtime_epoch::RuntimeBuildMode::SessionOwned(bindings);
                }
                prepared_ops_binding = Some((member_bridge_session_id.clone(), ops_registry));
                prepared_materialization = Some(prepared);
            }
            tracing::debug!(
                bridge_session_id = %member_bridge_session_id,
                "SessionBackend::provision_member stamping eager turn metadata"
            );
            stamp_eager_session_owned_initial_turn_metadata(&mut req.create_session);
            tracing::debug!(
                bridge_session_id = %member_bridge_session_id,
                "SessionBackend::provision_member stamped eager turn metadata"
            );
            Some(member_bridge_session_id)
        } else {
            None
        };
        let mut actor_transaction = if let Some(pre_registered_session_id) =
            pre_registered_bridge_session_id.as_ref()
        {
            if attached_actor_recovery.is_some() {
                None
            } else {
                let prepared = prepared_materialization.take().ok_or_else(|| {
                    MobError::Internal(format!(
                        "runtime-backed provision for '{pre_registered_session_id}' lost Prepared before actor creation"
                    ))
                })?;
                let boundary = materialization_turn_boundary.take().ok_or_else(|| {
                    MobError::Internal(format!(
                        "runtime-backed provision for '{pre_registered_session_id}' lost B before actor creation"
                    ))
                })?;
                let mut transaction = PreparedServiceActorTransaction::new(
                    pre_registered_session_id.clone(),
                    Arc::clone(&backend.session_service),
                    prepared,
                    boundary,
                    actor_witness_slot.clone(),
                )?;
                // Every owner task this transaction spawns now records its
                // exact cleanup outcome for `provision_member_settled`.
                transaction.record_settlement_into(backend.settlement_ledger.clone());
                // And the transaction and its owner tasks count into this
                // backend's shared work guard.
                transaction.carry_work_guard(backend.work_guards.clone());
                Some(transaction)
            }
        } else {
            None
        };
        tracing::debug!("SessionBackend::provision_member creating bridge session");
        if let Some(session_id) = admitted_bridge_session_id.as_ref() {
            let revalidation = if let Some(transaction) = actor_transaction.as_ref() {
                match transaction.prepared() {
                    Ok(prepared) => {
                        match requested_materialization
                            .revalidate_authority_after_machine_prepare(
                                &backend.session_service,
                                session_id,
                                prepared,
                            )
                            .await
                        {
                            Ok(()) => {
                                let route = std::mem::replace(
                                    &mut actor_materialization_route,
                                    super::session_service::SessionActorMaterializationRoute::Fresh,
                                );
                                match meerkat_runtime::stack_relief::box_in_own_frame(|| {
                                    route.advance_resume_preparation_after_machine_prepare(prepared)
                                })
                                .await
                                {
                                    Ok(route) => {
                                        actor_materialization_route = route;
                                        Ok(())
                                    }
                                    Err(error) => Err(MobError::SessionError(error)),
                                }
                            }
                            Err(error) => Err(error),
                        }
                    }
                    Err(error) => Err(error),
                }
            } else {
                requested_materialization
                    .revalidate_authority(&backend.session_service, session_id)
                    .await
            };
            if let Err(error) = revalidation {
                if let Some(transaction) = actor_transaction.take()
                    && let Err(cleanup_error) = transaction.abort().await
                {
                    return Err(MobError::Internal(format!(
                        "post-Prepared resume authority revalidation failed: {error}; exact actor/materialization cleanup failed: {cleanup_error}"
                    )));
                }
                return Err(error);
            }
        }
        // The last check before the owned create: a held setup whose bound
        // ended while B, the preparation or the revalidation were awaited
        // aborts the transaction that owns them (awaited, not itself bounded)
        // and keeps that abort's outcome.
        if let Some(bound) = held_bound.as_ref()
            && let Some(end) = bound.ended()
        {
            let cleanup = match actor_transaction.take() {
                Some(transaction) => transaction.abort().await.err().map(Box::new),
                None => None,
            };
            return Err(bound.failure(end, cleanup));
        }
        let reviving_retired_session = actor_materialization_route.is_revivable();
        let create_result: Result<meerkat_core::RunResult, MobError> = if let Some((
            prepared,
            state,
        )) =
            attached_actor_recovery.take()
        {
            if !requested_materialization.is_resume() {
                Err(MobError::Internal(format!(
                    "actor-only recovery for '{}' was requested by a fresh materialization",
                    prepared.witness().session_id()
                )))
            } else {
                let recovery_session_id = prepared.witness().session_id().clone();
                let boundary = materialization_turn_boundary.take().ok_or_else(|| {
                        MobError::Internal(format!(
                            "actor-only recovery for '{recovery_session_id}' lost B before actor creation"
                        ))
                    })?;
                let created = meerkat_runtime::stack_relief::box_in_own_frame(|| {
                    create_attached_session_actor_recovery_owned(
                        AttachedSessionActorRecoveryContext {
                            session_id: recovery_session_id,
                            session_service: Arc::clone(&backend.session_service),
                            prepared,
                            boundary,
                            state: Arc::clone(&state),
                            route: actor_materialization_route,
                            actor_witness_slot: actor_witness_slot.clone(),
                            req: req.create_session,
                            surface_check: attached_surface_check.take(),
                            work_guards: backend.work_guards.clone(),
                        },
                    )
                })
                .await?;
                recovered_attached_state = Some(state);
                Ok(created)
            }
        } else if let Some(transaction) = actor_transaction.take() {
            match meerkat_runtime::stack_relief::box_in_own_frame(|| {
                transaction.create_owned_with_route(
                    req.create_session,
                    actor_materialization_route,
                    backend.registration_composition(),
                    durable_resume.take(),
                    held_bound.clone(),
                    restored_refusal_cleanup.take(),
                )
            })
            .await
            {
                Ok((created, transaction)) => {
                    actor_transaction = Some(transaction);
                    Ok(created)
                }
                Err(error) => Err(error),
            }
        } else if reviving_retired_session {
            Err(MobError::Internal(
                "retired durable session revival lost its actor transaction".into(),
            ))
        } else {
            backend
                .session_service
                .create_session(req.create_session)
                .await
                .map_err(MobError::from)
        };
        let created = match create_result {
            Ok(created) => created,
            Err(error) => return Err(error),
        };
        tracing::debug!(
            bridge_session_id = %created.session_id,
            "SessionBackend::provision_member created session service session"
        );
        let created_bridge_session_id = created.session_id.clone();
        if admitted_bridge_session_id
            .as_ref()
            .is_some_and(|admitted| admitted != &created_bridge_session_id)
            || pre_registered_bridge_session_id
                .as_ref()
                .is_some_and(|prepared| prepared != &created_bridge_session_id)
        {
            // The transaction below owns an exact actor/materialization for
            // the PREPARED identity. Await its cleanup instead of dropping it
            // into a detached task, so the caller's error is a settled
            // observation rather than an unsettled cancellation.
            let mismatch = MobError::Internal(format!(
                "session service returned unexpected bridge session '{created_bridge_session_id}'; refusing SessionId-wide cleanup of the unexpected identity"
            ));
            if let Some(transaction) = actor_transaction.take()
                && let Err(cleanup_error) = transaction.abort().await
            {
                return Err(MobError::Internal(format!(
                    "{mismatch}; exact actor/materialization cleanup failed: {cleanup_error}"
                )));
            }
            return Err(mismatch);
        }
        Ok(ProvisionFinish {
            backend: backend.clone(),
            created_bridge_session_id,
            pre_registered: pre_registered_bridge_session_id.is_some(),
            reviving_retired_session,
            session_origin,
            owner_bridge_session_id: req.owner_bridge_session_id,
            ops_registry: req.ops_registry,
            generated_self_owned_operation_owner: req.generated_self_owned_operation_owner,
            prepared_ops_binding,
            superseded_ops_binding,
            rebind_superseded_ops_binding,
            missing_live_revival,
            peer_name: req.peer_name,
            recovered_attached_state,
            actor_transaction,
            held: false,
        })
    }

    /// [`MobProvisioner::provision_member_held`] for a fresh runtime-backed
    /// member whose host selects its registration (see
    /// [`HeldMemberProvision`]). Every other provision is refused: attached
    /// recovery, revival and resume keep their existing one-step paths.
    pub(super) async fn provision_member_held(
        &self,
        req: ProvisionMemberRequest,
    ) -> Result<HeldMemberProvision, MobError> {
        if req.session_origin != ProvisionSessionOrigin::Fresh
            || req.runtime_revival_intent.is_revival()
            || !matches!(req.binding, RuntimeBinding::Session)
            || self.runtime_adapter.is_none()
            || self.member_runtime_registration_hook.is_none()
            || self.reload_materialization_claim.is_some()
        {
            return Err(MobError::HeldProvisionUnsupported {
                reason: "a held provision needs a fresh runtime-backed member whose host selects its registration"
                    .into(),
            });
        }
        let finish = self.provision_member_until_created(req).await?;
        HeldMemberProvision::hold(finish).await
    }
}

/// Everything a provisioned member's publication still needs, owned
/// between its creation and its publication: the exact actor transaction
/// (B, the exact materialization claim, the actor and its cleanup) and the
/// remaining request inputs.
#[cfg(feature = "runtime-adapter")]
struct ProvisionFinish {
    backend: SessionBackend,
    created_bridge_session_id: SessionId,
    pre_registered: bool,
    reviving_retired_session: bool,
    session_origin: ProvisionSessionOrigin,
    owner_bridge_session_id: Option<SessionId>,
    ops_registry: Option<Arc<dyn OpsLifecycleRegistry>>,
    generated_self_owned_operation_owner: Option<SessionId>,
    prepared_ops_binding: Option<(SessionId, Arc<dyn OpsLifecycleRegistry>)>,
    superseded_ops_binding: Option<super::ops_adapter::SessionOpsBindingWitness>,
    /// The new registration is bound by the revival rebind, under the
    /// owner context of the binding the session held (a missing-live
    /// revival, or a cold restore whose session still held a parent-owned
    /// binding in this process).
    rebind_superseded_ops_binding: bool,
    missing_live_revival: bool,
    peer_name: String,
    recovered_attached_state: Option<Arc<RuntimeSessionState>>,
    actor_transaction: Option<PreparedServiceActorTransaction>,
    /// Held before its publication (see [`HeldMemberProvision`]).
    held: bool,
}

#[cfg(feature = "runtime-adapter")]
impl ProvisionFinish {
    /// Publish the provisioned member: bind its operation owner, prepare its
    /// provision operation and commit its attachment and operation together,
    /// then return its receipt. On failure the exact actor transaction is
    /// aborted and awaited.
    async fn finish(self) -> Result<MemberSpawnReceipt, MobError> {
        let ProvisionFinish {
            backend,
            created_bridge_session_id,
            pre_registered,
            reviving_retired_session,
            mut session_origin,
            owner_bridge_session_id,
            ops_registry,
            generated_self_owned_operation_owner,
            prepared_ops_binding,
            superseded_ops_binding,
            rebind_superseded_ops_binding,
            missing_live_revival,
            peer_name,
            mut recovered_attached_state,
            mut actor_transaction,
            held,
        } = self;
        let backend = &backend;
        // The generated binding this attempt installs (answered by the bind
        // itself: none for an exact retry of the binding the session held),
        // released if the attempt fails before it publishes its receipt.
        let mut installed_generated_binding = None;
        let binding_session_id = created_bridge_session_id.clone();
        let finalize_result = async {
        #[cfg(test)]
        provision_finish_test_hooks::wait_before_bind(&created_bridge_session_id).await;
        // Runtime-backed paths retain the exact prepared materialization for
        // the subsequent attachment transaction.
        if pre_registered {
            if reviving_retired_session {
                // The typed actor transaction has already crossed both
                // machine-owned lifecycle boundaries while it retained
                // Prepared+B. This assignment records that completed outcome
                // for the provision receipt; it does not perform a second
                // lifecycle mutation.
                session_origin = ProvisionSessionOrigin::RevivedRetired;
                if let Some(ledger) = backend.settlement_ledger.as_ref() {
                    // Retained custody must name the compensation the parent
                    // has to run; a revived attempt is restored, not archived.
                    ledger.set_attempt_origin(session_origin);
                }
            }
            tracing::debug!(
                bridge_session_id = %created_bridge_session_id,
                "SessionBackend::provision_member retained exact prepared materialization"
            );
        }
        match (
            owner_bridge_session_id,
            ops_registry,
            generated_self_owned_operation_owner,
        ) {
            (Some(owner_bridge_session_id), Some(registry), None) => {
                tracing::debug!(
                    bridge_session_id = %created_bridge_session_id,
                    "SessionBackend::provision_member binding owner session registry"
                );
                if rebind_superseded_ops_binding {
                    backend.ops_adapter.release_superseded_session_binding_for_revival(
                        &created_bridge_session_id,
                        superseded_ops_binding.as_ref(),
                    )?;
                }
                backend.ops_adapter.bind_session_registry(
                    created_bridge_session_id.clone(),
                    owner_bridge_session_id,
                    registry,
                )?;
                tracing::debug!(
                    bridge_session_id = %created_bridge_session_id,
                    "SessionBackend::provision_member bound owner session registry"
                );
            }
            (None, None, Some(generated_owner_session_id)) => {
                let Some((prepared_owner_session_id, registry)) = prepared_ops_binding else {
                    return Err(MobError::Internal(
                        "mob provisioner received generated operation owner authority without prepared generated bindings"
                            .into(),
                    ));
                };
                if generated_owner_session_id != created_bridge_session_id
                    || prepared_owner_session_id != created_bridge_session_id
                {
                    return Err(MobError::Internal(format!(
                        "generated pending spawn operation owner '{generated_owner_session_id}' did not match created bridge session '{created_bridge_session_id}'"
                    )));
                }
                tracing::debug!(
                    bridge_session_id = %created_bridge_session_id,
                    "SessionBackend::provision_member binding generated owner session registry"
                );
                if rebind_superseded_ops_binding {
                    // Rebind under the owner context observed before the
                    // revival: a parent-owned member keeps its coordinator
                    // owner and registry while that context is live, and
                    // falls back to the generated self-owned binding only
                    // through the typed ended-owner branch.
                    let revived = backend.ops_adapter.bind_session_registry_for_revival(
                        created_bridge_session_id.clone(),
                        superseded_ops_binding.as_ref(),
                        generated_owner_session_id,
                        registry,
                    )?;
                    if let super::ops_adapter::RevivedSessionOpsBinding::ParentOwnerEnded {
                        owner_bridge_session_id,
                        terminalized_operation_id,
                    } = &revived
                    {
                        tracing::info!(
                            bridge_session_id = %created_bridge_session_id,
                            owner_bridge_session_id = %owner_bridge_session_id,
                            terminalized_operation_id = ?terminalized_operation_id,
                            "a member revival found the parent owner context ended; the member is now self-owned"
                        );
                    } else {
                        tracing::debug!(
                            bridge_session_id = %created_bridge_session_id,
                            revived = ?revived,
                            "SessionBackend::provision_member rebound revived session registry"
                        );
                    }
                } else {
                    installed_generated_binding = backend
                        .ops_adapter
                        .bind_session_registry_installing(
                            created_bridge_session_id.clone(),
                            generated_owner_session_id,
                            registry,
                        )?;
                    #[cfg(test)]
                    if provision_finish_test_hooks::take(
                        &created_bridge_session_id,
                        provision_finish_test_hooks::ProvisionFinishFault::AfterGeneratedBind,
                    ) {
                        return Err(MobError::Internal(format!(
                            "injected failure of the provision of '{created_bridge_session_id}' after its generated bind"
                        )));
                    }
                }
                tracing::debug!(
                    bridge_session_id = %created_bridge_session_id,
                    "SessionBackend::provision_member bound generated owner session registry"
                );
            }
            (None, None, None) => {
                return Err(MobError::Internal(
                    "session member operation requires generated owner binding".into(),
                ));
            }
            _ => {
                return Err(MobError::Internal(
                    "mob provisioner received partial ops owner binding".into(),
                ));
            }
        }
        tracing::debug!(
            bridge_session_id = %created_bridge_session_id,
            peer_name = %peer_name,
            "SessionBackend::provision_member marking member provisioned"
        );
        let prepared_operation = backend
            .ops_adapter
            .prepare_member_provision_operation(&created_bridge_session_id, &peer_name)
            .await?;
        let exact_operation_id = prepared_operation.operation_id().clone();
        if let Some(ledger) = backend.settlement_ledger.as_ref() {
            // Retained custody carries the exact ops row a retry must abort.
            ledger.set_attempt_operation_id(exact_operation_id.clone());
        }
        tracing::debug!(
            bridge_session_id = %created_bridge_session_id,
            operation_id = %exact_operation_id,
            "SessionBackend::provision_member prepared member provision operation"
        );
        let mut rollback_authority = None;
        let committed_operation;
        if let Some(adapter) = backend.runtime_adapter.as_ref() {
            if let Some(committed_state) = recovered_attached_state.take() {
                // Actor-only recovery preserves the exact serving attachment;
                // the existing operation is a validated Running replay and is
                // committed without any second attachment publication.
                committed_operation = prepared_operation.commit()?;
                if session_origin != ProvisionSessionOrigin::Fresh {
                    rollback_authority =
                        Some(ResumedMemberRollbackAuthority::new(committed_state));
                }
            } else {
                // This is the final async transaction before receipt publication.
                // Transfer Prepared+B by value before startup can mint Pending/M;
                // caller cancellation can therefore never split their cleanup.
                let transaction = actor_transaction.take().ok_or_else(|| {
                    MobError::Internal(format!(
                        "runtime-backed provision for '{created_bridge_session_id}' lost its actor transaction at owned attachment transfer"
                    ))
                })?;
                let (committed_state, exact_committed_operation, transaction) = transaction
                    .prepare_and_commit_runtime_attachment_and_operation_owned(
                        Arc::clone(adapter),
                        backend.workgraph_service.clone(),
                        Arc::clone(&backend.runtime_sessions),
                        missing_live_revival,
                        prepared_operation,
                        held,
                    )
                    .await?;
                actor_transaction = Some(transaction);
                committed_operation = exact_committed_operation;
                if session_origin != ProvisionSessionOrigin::Fresh {
                    rollback_authority =
                        Some(ResumedMemberRollbackAuthority::new(committed_state));
                }
            }
        } else {
            committed_operation = prepared_operation.commit()?;
        }
        tracing::debug!(
            bridge_session_id = %created_bridge_session_id,
            "SessionBackend::provision_member atomically committed attachment and operation"
        );
        let operation_id = committed_operation.disarm()?;
        if let Some(transaction) = actor_transaction.as_mut() {
            transaction.commit();
        }
        Ok(MemberSpawnReceipt {
            member_ref: MemberRef::from_bridge_session_id(created_bridge_session_id),
            direct_member_fence: None,
            operation_id,
            session_origin,
            rollback_authority,
            materialized_ack: None,
            failed_restore_peer_ids: Vec::new(),
            adopted_first_turn: None,
        })
        }
        .await;
        if let Err(error) = finalize_result {
            let cleanup = match actor_transaction.take() {
                Some(transaction) => transaction.abort().await,
                None => Ok(()),
            };
            // A failed attempt leaves no generated binding it installed. The
            // operation's own rollback removes it whenever this attempt
            // registered the operation (a fresh registration holds no live
            // operation to replay), and keeps it only for a Running operation
            // a registration that was already in place replays. This release
            // covers what is left: that case, and a failure between the bind
            // and the operation claim.
            if let Some(installed) = installed_generated_binding.as_ref()
                && backend
                    .ops_adapter
                    .release_unpublished_session_binding(&binding_session_id, installed)
            {
                tracing::debug!(
                    bridge_session_id = %binding_session_id,
                    "SessionBackend::provision_member released the generated binding of a failed attempt"
                );
            }
            if let Err(cleanup_error) = cleanup {
                return Err(MobError::Internal(format!(
                    "provision failed: {error}; exact actor/materialization cleanup failed: {cleanup_error}"
                )));
            }
            return Err(error);
        }
        finalize_result
    }
}

/// Test seam: a member provision that fails at a named step of its finish.
#[cfg(test)]
pub(crate) mod provision_finish_test_hooks {
    use std::sync::{Mutex, PoisonError};

    use meerkat_core::types::SessionId;

    /// Where the provision's finish fails.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum ProvisionFinishFault {
        /// Right after it bound its generated operation owner.
        AfterGeneratedBind,
    }

    static FAULTS: Mutex<Vec<(SessionId, ProvisionFinishFault)>> = Mutex::new(Vec::new());

    /// The next provision of `session` fails at `fault`, once.
    pub(crate) fn fail(session: &SessionId, fault: ProvisionFinishFault) {
        FAULTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((session.clone(), fault));
    }

    /// Whether the failure armed for `session` at `fault` has not fired yet.
    pub(crate) fn armed(session: &SessionId, fault: ProvisionFinishFault) -> bool {
        FAULTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(armed, armed_fault)| armed == session && *armed_fault == fault)
    }

    pub(super) fn take(session: &SessionId, fault: ProvisionFinishFault) -> bool {
        let mut faults = FAULTS.lock().unwrap_or_else(PoisonError::into_inner);
        match faults
            .iter()
            .position(|(armed, armed_fault)| armed == session && *armed_fault == fault)
        {
            Some(index) => {
                faults.remove(index);
                true
            }
            None => false,
        }
    }

    /// A provision held before it binds its operation owner: its session and
    /// its comms runtime exist, its operation record is not bound.
    pub(crate) struct BindHold {
        /// Turns `true` once a provision of the session reached its bind.
        pub(crate) entered: tokio::sync::watch::Receiver<bool>,
        /// Sending `true` lets the held provision bind.
        pub(crate) release: tokio::sync::watch::Sender<bool>,
    }

    type ArmedBindHold = (
        SessionId,
        tokio::sync::watch::Sender<bool>,
        tokio::sync::watch::Receiver<bool>,
    );

    static BIND_HOLDS: Mutex<Vec<ArmedBindHold>> = Mutex::new(Vec::new());

    /// Hold every provision of `session` before it binds its operation
    /// owner, until the returned hold releases it.
    pub(crate) fn hold_before_bind(session: &SessionId) -> BindHold {
        let (entered_tx, entered_rx) = tokio::sync::watch::channel(false);
        let (release_tx, release_rx) = tokio::sync::watch::channel(false);
        BIND_HOLDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((session.clone(), entered_tx, release_rx));
        BindHold {
            entered: entered_rx,
            release: release_tx,
        }
    }

    pub(super) async fn wait_before_bind(session: &SessionId) {
        let held = BIND_HOLDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(armed, _, _)| armed == session)
            .map(|(_, entered, released)| (entered.clone(), released.clone()));
        if let Some((entered, mut released)) = held {
            entered.send_replace(true);
            let _ = released.wait_for(|released| *released).await;
        }
    }
}

/// The mob's refusal for a runtime refusal of a member's retained-run settle
/// ([`MobProvisioner::settle_member_retained_run`]). `leaving` is whether the
/// member's registration owes its unregister
/// ([`MeerkatMachine::unregister_owed`]) or is gone, read after the refusal:
/// an unregister that finished in between leaves no registration.
///
/// - The member's registration is gone from this process, drains for its
///   unregister, or owes one (the unregister's staged final transition, or
///   the teardown-only anchor a failed finalization leaves), or its
///   session's store realm lost its fence (the runtime's stale-authority
///   refusal): the member's session has no live runtime here,
///   `MemberSessionNotLive`. Nothing wakes it.
/// - The registration needs a durability reload (a settlement whose write
///   failed, which the reload loses): `MemberReloadRequired`. The host keeps
///   its hold, reloads the member and settles again.
/// - The registration no longer keeps the run, but an input bound to it
///   reads no committed terminal yet:
///   `MemberInputTerminalNotYetReadable`. The host keeps its hold and settles
///   again.
/// - Anything else stays internal.
#[cfg(feature = "runtime-adapter")]
fn retained_run_settle_refusal(
    error: meerkat_runtime::RuntimeDriverError,
    member_identity: &AgentIdentity,
    session_id: SessionId,
    leaving: bool,
) -> MobError {
    use meerkat_runtime::RuntimeDriverError;
    match error {
        RuntimeDriverError::NotReady {
            state: meerkat_runtime::RuntimeState::Destroyed,
        }
        | RuntimeDriverError::UnregisterInProgress { .. }
        | RuntimeDriverError::UnregisterFinalizationOutcomeUnknown { .. }
        | RuntimeDriverError::StaleAuthority { .. } => MobError::MemberSessionNotLive {
            agent_identity: member_identity.clone(),
            session_id,
        },
        RuntimeDriverError::ValidationFailed { .. } if leaving => MobError::MemberSessionNotLive {
            agent_identity: member_identity.clone(),
            session_id,
        },
        RuntimeDriverError::RecoveryRepairBlocked { reason, .. } => {
            MobError::MemberReloadRequired {
                member_id: member_identity.clone(),
                reason,
            }
        }
        RuntimeDriverError::InputTerminalNotYetReadable { input_id, reason } => {
            MobError::MemberInputTerminalNotYetReadable {
                member_id: member_identity.clone(),
                input_id,
                reason,
            }
        }
        error => MobError::Internal(format!(
            "settling the retained run of '{session_id}' failed: {error}"
        )),
    }
}

/// [`retained_run_settle_refusal`] for a refusal the member runtime `adapter`
/// answered, with the facts of the member's registration read after the
/// refusal: whether it owes its unregister, or is gone (an unregister that
/// finished after the refusal removed it).
#[cfg(feature = "runtime-adapter")]
async fn retained_run_settle_refusal_after_read(
    adapter: &meerkat_runtime::MeerkatMachine,
    error: meerkat_runtime::RuntimeDriverError,
    member_identity: &AgentIdentity,
    session_id: SessionId,
) -> MobError {
    let leaving = registration_unregister_owed_or_gone(adapter, &session_id).await;
    retained_run_settle_refusal(error, member_identity, session_id, leaving)
}

/// The mob's refusal for a runtime refusal of a member's compaction request
/// ([`MobProvisioner::request_member_compaction`]). `unregister_owed` is the
/// runtime's [`MeerkatMachine::unregister_owed`] for the member's session,
/// read after the refusal.
///
/// - The member's registration is gone from this process, drains for its
///   unregister, owes one, or does not serve (initializing, retired or
///   stopped): the member's session has no live runtime here to hold the
///   request, `MemberSessionNotLive`. Nothing wakes it.
/// - The registration needs a durability reload: `MemberReloadRequired`.
///   The host reloads the member and requests again.
/// - Anything else stays internal.
#[cfg(feature = "runtime-adapter")]
fn compaction_request_refusal(
    error: meerkat_runtime::RuntimeDriverError,
    member_identity: &AgentIdentity,
    session_id: SessionId,
    unregister_owed: bool,
) -> MobError {
    use meerkat_runtime::RuntimeDriverError;
    match error {
        RuntimeDriverError::NotReady { .. }
        | RuntimeDriverError::UnregisterInProgress { .. }
        | RuntimeDriverError::UnregisterFinalizationOutcomeUnknown { .. } => {
            MobError::MemberSessionNotLive {
                agent_identity: member_identity.clone(),
                session_id,
            }
        }
        RuntimeDriverError::ValidationFailed { .. } if unregister_owed => {
            MobError::MemberSessionNotLive {
                agent_identity: member_identity.clone(),
                session_id,
            }
        }
        RuntimeDriverError::RecoveryRepairBlocked { reason, .. } => {
            MobError::MemberReloadRequired {
                member_id: member_identity.clone(),
                reason,
            }
        }
        error => MobError::Internal(format!(
            "the compaction request for '{session_id}' failed: {error}"
        )),
    }
}

/// One fresh member, provisioned and held before its publication.
///
/// Its agent is built and finished, under the selection its host made from
/// the member's actual prepared surface; its built surface has been verified.
/// Its actor exists but does not serve: its runtime attachment is not
/// committed, so input may queue but nothing executes. The holder owns the
/// member's exact actor transaction (its turn-finalization boundary, exact
/// materialization claim, actor and cleanup) and nothing else.
///
/// [`Self::publish`] resumes the member's existing publication: the final
/// native attachment and operation commit, which also refuses the member if
/// its actor's incarnation was observed revoked there (a close that lands
/// after that commit is an ordinary close of a published member). [`Self::abort`] settles it instead,
/// awaited; dropping it hands the same cleanup to its owner task without
/// awaiting it. Each held member publishes or aborts on its own: nothing
/// makes a set of them publish atomically.
#[cfg(feature = "runtime-adapter")]
pub struct HeldMemberProvision {
    finish: ProvisionFinish,
    member_ref: MemberRef,
    selection: meerkat_core::ToolSurfaceSelection,
}

#[cfg(feature = "runtime-adapter")]
impl std::fmt::Debug for HeldMemberProvision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeldMemberProvision")
            .field("member_ref", &self.member_ref)
            .field("selection", &self.selection)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "runtime-adapter")]
impl HeldMemberProvision {
    async fn hold(mut finish: ProvisionFinish) -> Result<Self, MobError> {
        finish.held = true;
        let selection = finish
            .actor_transaction
            .as_ref()
            .and_then(PreparedServiceActorTransaction::finished_surface_selection);
        let Some(selection) = selection else {
            let refusal = MobError::Internal(
                "a held member must be finished under its host's surface selection".into(),
            );
            if let Some(transaction) = finish.actor_transaction
                && let Err(cleanup_error) = transaction.abort().await
            {
                return Err(MobError::Internal(format!(
                    "{refusal}; exact actor/materialization cleanup failed: {cleanup_error}"
                )));
            }
            return Err(refusal);
        };
        let member_ref =
            MemberRef::from_bridge_session_id(finish.created_bridge_session_id.clone());
        Ok(Self {
            finish,
            member_ref,
            selection,
        })
    }

    /// The held member.
    pub fn member_ref(&self) -> &MemberRef {
        &self.member_ref
    }

    /// The selection the member's agent was finished under: the host's
    /// resolved binding and the member's actual prepared surface it was made
    /// from.
    pub fn finished_surface(&self) -> &meerkat_core::ToolSurfaceSelection {
        &self.selection
    }

    /// The held member's controller route, observed from the exact client its
    /// actor pinned, under the turn-finalization boundary this hold owns
    /// (never reacquired); the same actor and client then publish. Only the
    /// observation leaves. It owns no cleanup: a caller that bounds it by its
    /// setup deadline drops it and then awaits [`Self::abort`]. A lost or
    /// replaced actor is an error.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn controller_route(
        &mut self,
    ) -> Result<super::session_service::ControllerRouteObservation, MobError> {
        match self.finish.actor_transaction.as_mut() {
            Some(transaction) => transaction.controller_route().await,
            None => Err(MobError::Internal(format!(
                "held member {:?} lost its actor transaction",
                self.member_ref
            ))),
        }
    }

    /// Publish the member through its existing attachment and operation
    /// commit. On refusal (including a member whose actor was closed while it
    /// was held) its exact cleanup is awaited before the error returns.
    pub async fn publish(self) -> Result<MemberSpawnReceipt, MobError> {
        self.finish.finish().await
    }

    /// Settle the held member without publishing it, awaited.
    pub async fn abort(self) -> Result<(), MobError> {
        match self.finish.actor_transaction {
            Some(transaction) => transaction.abort().await,
            None => Ok(()),
        }
    }
}

#[cfg(feature = "runtime-adapter")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl MobProvisioner for SessionBackend {
    fn composition_signal_dispatcher(
        &self,
    ) -> Option<meerkat_runtime::meerkat_machine::MeerkatCompositionSignalDispatcher> {
        self.composition_signal_dispatcher.clone()
    }
    fn member_session_authorities(
        &self,
    ) -> Option<Arc<super::member_session_authority::MemberSessionAuthorities>> {
        Some(Arc::clone(&self.member_session_authorities))
    }
    async fn record_reload_publication(
        &self,
        member_ref: &MemberRef,
        successor: &meerkat_runtime::RuntimeSessionRegistrationWitness,
        publication: ResumedMemberRollbackAuthority,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "retain reload publication for")?;
        let custody = self
            .reload_registrations
            .lock()
            .await
            .get(&session_id)
            .cloned()
            .ok_or_else(|| {
                MobError::Internal("reload publication lost its custody owner".to_string())
            })?;
        let mut owned = custody.lock().await;
        if !matches!(&owned.phase, ReloadRegistrationPhase::Restoring(expected) if expected == successor)
        {
            return Err(MobError::Internal(
                "reload publication has stale restoration custody".to_string(),
            ));
        }
        owned.phase = ReloadRegistrationPhase::Published {
            successor: successor.clone(),
            publication,
        };
        Ok(())
    }

    async fn finish_reload_restoration(
        &self,
        member_ref: &MemberRef,
        successor: &meerkat_runtime::RuntimeSessionRegistrationWitness,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "settle reload restoration for")?;
        let Some(custody) = self
            .reload_registrations
            .lock()
            .await
            .get(&session_id)
            .cloned()
        else {
            return Ok(());
        };
        let owned = custody.lock().await;
        let current = match &owned.phase {
            ReloadRegistrationPhase::Restoring(expected)
            | ReloadRegistrationPhase::Published {
                successor: expected,
                ..
            } => expected == successor,
            _ => false,
        };
        if !current {
            return Err(MobError::Internal(
                "reload settlement has stale restoration custody".to_string(),
            ));
        }
        self.remove_reload_custody(&session_id, &custody).await;
        Ok(())
    }

    async fn provision_member_from_reload_claim(
        &self,
        req: ProvisionMemberRequest,
        prepared: PreparedSessionMaterialization,
    ) -> Result<MemberSpawnReceipt, MobError> {
        let session_id = prepared.session_id().clone();
        let transfer = Arc::new(Mutex::new(Some(prepared)));
        let mut scoped = self.clone();
        scoped.reload_materialization_claim = Some(Arc::clone(&transfer));
        #[cfg(test)]
        let cleanup_hook = RELOAD_UNUSED_CLAIM_TEST_HOOKS
            .lock()
            .expect("unused claim hook")
            .remove(&session_id);
        #[cfg(test)]
        let req = {
            let mut req = req;
            if cleanup_hook.is_some() {
                // Fail the real initial validator after transfer, before consume.
                req.session_origin = ProvisionSessionOrigin::Fresh;
            }
            req
        };
        let result = scoped.provision_member(req).await;
        let unused = transfer.lock().await.take();
        if let Some(mut prepared) = unused {
            #[cfg(test)]
            if let Some((entered, release)) = cleanup_hook {
                let _ = entered.send(());
                let _ = release.await;
            }
            // The provisioning future has returned and released B. Do not
            // hold the transfer-slot mutex across exact runtime rollback.
            if let Err(error) = prepared.rollback_now().await {
                let detail = format!("unused reload claim cleanup remains pending: {error}");
                let failure = ProvisionAttemptFailure::retained_without_custody(
                    MobError::MemberReloadRefused {
                        session_id: session_id.clone(),
                        reason: detail.clone(),
                    },
                );
                let custody = self
                    .reload_registrations
                    .lock()
                    .await
                    .get(&session_id)
                    .cloned()
                    .ok_or_else(|| MobError::MemberReloadRefused {
                        session_id: session_id.clone(),
                        reason: format!("{detail}; restoration custody owner is unavailable"),
                    })?;
                let mut owned = custody.lock().await;
                let ReloadRegistrationPhase::Restoring(successor) = &owned.phase else {
                    return Err(MobError::MemberReloadRefused {
                        session_id,
                        reason: format!("{detail}; restoration phase changed"),
                    });
                };
                owned.phase = ReloadRegistrationPhase::ClaimCleanup {
                    successor: successor.clone(),
                    retained: Arc::new(Mutex::new(Some(RetainedReloadClaimCleanup {
                        prepared,
                        failure,
                    }))),
                };
                return Err(MobError::MemberReloadRefused {
                    session_id,
                    reason: detail,
                });
            }
        }
        result
    }

    fn supports_member_turn_llm_reconfigure(&self, member_ref: &MemberRef) -> bool {
        matches!(member_ref, MemberRef::Session { .. })
            && self.session_service.supports_runtime_turn_apply()
            && self
                .runtime_adapter
                .as_ref()
                .is_some_and(|adapter| adapter.has_session_llm_reconfigure_host())
    }

    async fn provision_member(
        &self,
        req: ProvisionMemberRequest,
    ) -> Result<MemberSpawnReceipt, MobError> {
        self.provision_member_until_created(req)
            .await?
            .finish()
            .await
    }

    async fn provision_member_held(
        &self,
        req: ProvisionMemberRequest,
    ) -> Result<HeldMemberProvision, MobError> {
        SessionBackend::provision_member_held(self, req).await
    }

    /// Settled variant of [`Self::provision_member`].
    ///
    /// The attempt runs against a clone of this backend scoped to a private
    /// settlement ledger. Every process-owned materialization task that clone
    /// spawns writes its exact cleanup outcome there — including tasks that
    /// outlive a dropped caller — so a failure is returned together with the
    /// typed proof of whether its effects were released, and with exact
    /// witness-bound custody when they were not.
    async fn provision_member_settled(
        &self,
        req: ProvisionMemberRequest,
    ) -> Result<MemberSpawnReceipt, ProvisionAttemptFailure> {
        let ledger = Arc::new(ProvisionSettlementLedger::default());
        ledger.set_attempt_origin(req.session_origin);
        let scoped = self.scoped_to_settlement_ledger(Arc::clone(&ledger));
        match scoped.provision_member(req).await {
            Ok(receipt) => Ok(receipt),
            Err(error) => Err(ledger.settle_failure(error)),
        }
    }

    /// Compensate custody this backend's own materialization owner issued.
    ///
    /// The plan is decided from the recorded facts only
    /// ([`plan_retained_cleanup`]); the chosen verb then runs against the exact
    /// attachment witness, which re-validates fail-closed and refuses if a
    /// successor incarnation owns the session. Nothing here widens into
    /// session-wide retire/archive authority, and no operation id is invented.
    async fn retry_retained_provision_cleanup(
        &self,
        retained: RetainedProvisionEffects,
        rollback_origin: RollbackOrigin,
    ) -> Result<(), RetainedProvisionCleanupFailure> {
        let plan = plan_retained_cleanup(&retained);
        if let RetainedCleanupPlan::Refuse(reason) = &plan {
            return Err(RetainedProvisionCleanupFailure::unsupported(
                retained, *reason,
            ));
        }
        let outcome = async {
            let session_id =
                Self::require_session(retained.member_ref(), "retry retained cleanup for")?;
            let expected_state = retained.rollback_authority().state().ok_or_else(|| {
                MobError::Internal(format!(
                    "retained custody for '{session_id}' carries no runtime attachment authority"
                ))
            })?;
            if expected_state.witness().session_id() != &session_id {
                return Err(MobError::Internal(format!(
                    "retained custody authority for '{}' cannot compensate session '{session_id}'",
                    expected_state.witness().session_id()
                )));
            }
            // Runtime convergence first: it tolerates an exact retirement that
            // the failed owner had already driven into Draining, and refuses a
            // successor.
            let ops_binding = self
                .ops_adapter
                .capture_session_binding_witness(&session_id);
            self.converge_retained_resume_attachment(
                &session_id,
                retained.session_origin() == ProvisionSessionOrigin::RevivedRetired,
                expected_state,
            )
            .await?;
            match &plan {
                RetainedCleanupPlan::RestoreResumedWithOperation(operation_id) => {
                    // Same ops tail as `restore_resumed_member`: abort only a
                    // still-provisioning, non-terminal row.
                    if matches!(
                        self.ops_adapter
                            .operation_status_with_terminality(&session_id, operation_id)?,
                        Some((OperationStatus::Provisioning, false))
                    ) {
                        self.ops_adapter
                            .abort_member_provision(
                                &session_id,
                                operation_id,
                                Some(
                                    "retained resume provisioning rolled back without archive"
                                        .to_string(),
                                ),
                            )
                            .await?;
                    }
                    Ok(())
                }
                // The attempt provably minted no row, so there is nothing to
                // abort and nothing may be invented.
                RetainedCleanupPlan::RestoreResumedWithoutOperation => Ok(()),
                // Refusals returned before this future was built.
                RetainedCleanupPlan::Refuse(reason) => Err(MobError::Internal(format!(
                    "retained cleanup refusal reached execution: {reason}"
                ))),
            }?;
            let attempt_operation = match &plan {
                RetainedCleanupPlan::RestoreResumedWithOperation(operation_id) => {
                    Some(operation_id)
                }
                RetainedCleanupPlan::RestoreResumedWithoutOperation
                | RetainedCleanupPlan::Refuse(_) => None,
            };
            self.release_session_binding_for_resumed_rollback(
                &session_id,
                ops_binding,
                rollback_origin,
                attempt_operation,
            )
        }
        .await;
        match outcome {
            Ok(()) => Ok(()),
            Err(error) => Err(RetainedProvisionCleanupFailure::failed(retained, error)),
        }
    }

    async fn abort_member_provision(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        reason: &str,
    ) -> Result<(), MobError> {
        let bridge_session_id = Self::require_session(member_ref, "abort provision for")?;
        match self
            .ops_adapter
            .operation_status_with_terminality(&bridge_session_id, operation_id)?
        {
            Some((OperationStatus::Provisioning, _)) => {
                match self
                    .archive_with_authority_then_unregister(&bridge_session_id)
                    .await
                {
                    Ok(_) | Err(SessionError::NotFound { .. }) => {}
                    Err(error) => return Err(error.into()),
                }
                self.ops_adapter
                    .abort_member_provision(
                        &bridge_session_id,
                        operation_id,
                        Some(reason.to_string()),
                    )
                    .await
            }
            Some((OperationStatus::Absent, _)) | None => {
                match self
                    .archive_with_authority_then_unregister(&bridge_session_id)
                    .await
                {
                    Ok(_) | Err(SessionError::NotFound { .. }) => {}
                    Err(error) => return Err(error.into()),
                }
                Ok(())
            }
            Some((_status, true)) => {
                match self
                    .archive_with_authority_then_unregister(&bridge_session_id)
                    .await
                {
                    Ok(_) | Err(SessionError::NotFound { .. }) => {}
                    Err(error) => return Err(error.into()),
                }
                Ok(())
            }
            Some((_status, false)) => self.retire_member(member_ref).await.map(|_| ()),
        }
    }

    async fn capture_resumed_member_rollback_authority(
        &self,
        member_ref: &MemberRef,
    ) -> Result<ResumedMemberRollbackAuthority, MobError> {
        let session_id =
            Self::require_session(member_ref, "capture failed-resume rollback authority for")?;
        let adapter = self.runtime_adapter.as_ref().ok_or_else(|| {
            MobError::Internal(format!(
                "cannot capture resumed rollback authority for '{session_id}' without runtime authority"
            ))
        })?;
        let state = self
            .runtime_sessions
            .read()
            .await
            .get(&session_id)
            .cloned()
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "resumed session '{session_id}' has no attachment-local rollback sidecar"
                ))
            })?;
        let current = adapter
            .current_executor_attachment_witness(&session_id)
            .await;
        if current.as_ref() != Some(state.witness()) || !state.attachment_is_active(state.witness())
        {
            return Err(MobError::Internal(format!(
                "resumed session '{session_id}' changed before exact rollback authority capture"
            )));
        }
        Ok(ResumedMemberRollbackAuthority::new(state))
    }

    async fn restore_resumed_member(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        original_origin: ProvisionSessionOrigin,
        rollback_authority: &ResumedMemberRollbackAuthority,
        rollback_origin: RollbackOrigin,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "restore failed resume for")?;
        let expected_state = rollback_authority.state().ok_or_else(|| {
            MobError::Internal(format!(
                "resumed session '{session_id}' received non-runtime rollback authority"
            ))
        })?;
        if expected_state.witness().session_id() != &session_id {
            return Err(MobError::Internal(format!(
                "rollback authority for '{}' cannot restore resumed session '{session_id}'",
                expected_state.witness().session_id()
            )));
        }
        let ops_binding = self
            .ops_adapter
            .capture_session_binding_witness(&session_id);
        self.converge_retained_resume_attachment(
            &session_id,
            original_origin == ProvisionSessionOrigin::RevivedRetired,
            expected_state,
        )
        .await?;

        if matches!(
            self.ops_adapter
                .operation_status_with_terminality(&session_id, operation_id)?,
            Some((OperationStatus::Provisioning, false))
        ) {
            self.ops_adapter
                .abort_member_provision(
                    &session_id,
                    operation_id,
                    Some("resume provisioning rolled back without archive".to_string()),
                )
                .await?;
        }
        self.release_session_binding_for_resumed_rollback(
            &session_id,
            ops_binding,
            rollback_origin,
            Some(operation_id),
        )
    }

    async fn retire_member(
        &self,
        member_ref: &MemberRef,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError> {
        self.retire_member_until(
            member_ref,
            &AgentIdentity::from("session-backed-retirement"),
            Instant::now() + MEMBER_RETIRE_TOTAL_TIMEOUT,
        )
        .await
    }

    async fn retire_member_until(
        &self,
        member_ref: &MemberRef,
        _member_identity: &AgentIdentity,
        deadline: Instant,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError> {
        self.retire_session_member_until(member_ref, deadline, false)
            .await
    }

    async fn retire_member_archive_only(
        &self,
        member_ref: &MemberRef,
        _member_identity: &AgentIdentity,
        deadline: Option<Instant>,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError> {
        self.retire_session_member_until(
            member_ref,
            deadline.unwrap_or_else(|| Instant::now() + MEMBER_RETIRE_TOTAL_TIMEOUT),
            true,
        )
        .await
    }

    async fn interrupt_member(
        &self,
        member_ref: &MemberRef,
        _expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "interrupt")?;
        if let Some(adapter) = &self.runtime_adapter {
            let expected_state = self.capture_runtime_session_state(&session_id).await;
            if adapter.contains_session(&session_id).await {
                return match LocalMobRuntimeBridge::new(adapter.clone(), session_id.clone())
                    .interrupt_member()
                    .await
                {
                    Ok(_) => Ok(()),
                    Err(error) => {
                        // Preserve bridge sidecar alignment when registration
                        // changed between contains_session and interrupt.
                        if !adapter.contains_session(&session_id).await {
                            self.remove_runtime_session_state(&session_id, expected_state.as_ref())
                                .await;
                        }
                        Err(MobError::Internal(format!(
                            "runtime-backed interrupt must resolve through MeerkatMachine for '{session_id}': {error}"
                        )))
                    }
                };
            }

            // Runtime-backed members must be interrupted through runtime
            // adapter registration truth, not direct session-service fallback.
            self.remove_runtime_session_state(&session_id, expected_state.as_ref())
                .await;
            // The registration's absence proves that no runtime turn remains
            // to cancel. Preserve that as typed `NotRunning`: shutdown may
            // converge the level-triggered request, while ordinary callers
            // still observe that their previously-live target disappeared.
            return Err(MobError::SessionError(SessionError::NotRunning {
                id: session_id,
            }));
        }
        self.session_service
            .cancel_after_boundary(&session_id)
            .await
            .or_else(|err| match err {
                SessionError::NotRunning { .. } => Ok(()),
                err => Err(err),
            })?;
        Ok(())
    }

    async fn stop_member_runtime(
        &self,
        member_ref: &MemberRef,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
        cancel_current_run: bool,
    ) -> Result<super::stop_report::MemberStopOutcome, MobError> {
        let cancel = if cancel_current_run {
            MemberRunCancel::AtBoundary
        } else {
            MemberRunCancel::Leave
        };
        self.stop_member_runtime_with(member_ref, expected_member, cancel)
            .await
    }

    async fn stop_member_runtime_now(
        &self,
        member_ref: &MemberRef,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
    ) -> Result<super::stop_report::MemberStopOutcome, MobError> {
        self.stop_member_runtime_with(member_ref, expected_member, MemberRunCancel::Now)
            .await
    }

    async fn cancel_member_admitted_work(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
    ) -> Result<(), MobError> {
        self.cancel_member_admitted_work_exact(member_ref, member_identity, expected_member)
            .await
    }

    async fn release_member_run_starts(
        &self,
        member_ref: &MemberRef,
        _expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
        reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "release run starts")?;
        let Some(adapter) = &self.runtime_adapter else {
            return Ok(());
        };
        // An unregistered runtime is released too: the release unstages the
        // reason, so its registration applies no hold for it.
        let Err(error) = adapter.release_run_starts(&session_id, reason).await else {
            return Ok(());
        };
        // A durability-degraded registration refuses the release at its
        // durability gate, after the release unstaged the reason. What the
        // release is for already holds: no registration applies the reason
        // again, the degraded one starts no run, and its own hold goes with
        // it at the reload or the discard that replaces it.
        if matches!(
            error,
            meerkat_runtime::RuntimeDriverError::RecoveryRepairBlocked { .. }
        ) && adapter
            .durability_reload_required(&session_id)
            .await
            .is_some()
        {
            return Ok(());
        }
        // A registration whose unregister is owed refuses the release the
        // same way, after the release unstaged the reason. What the release
        // is for holds here too: the leaving registration starts no run, and
        // its hold goes with it when the unregister removes it.
        if registration_unregister_owed_or_gone(adapter, &session_id).await {
            return Ok(());
        }
        Err(MobError::Internal(format!(
            "releasing run starts for '{session_id}' failed: {error}"
        )))
    }

    async fn stage_member_registration_run_start_hold(
        &self,
        member_ref: &MemberRef,
        reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "stage run-start hold")?;
        let Some(adapter) = &self.runtime_adapter else {
            return Ok(());
        };
        let Err(error) = adapter
            .stage_registration_run_start_hold(&session_id, reason)
            .await
        else {
            return Ok(());
        };
        // The reason is staged whatever the hold of the current registration
        // answered. A registration whose unregister is owed refuses that
        // hold, starts no run, and leaves the staged reason to hold the
        // registration that replaces it: what the stage is for holds.
        if registration_unregister_owed_or_gone(adapter, &session_id).await {
            return Ok(());
        }
        Err(MobError::Internal(format!(
            "staging a run-start hold for '{session_id}' failed: {error}"
        )))
    }

    async fn stage_member_registration_run_start_hold_only(
        &self,
        member_ref: &MemberRef,
        reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "stage run-start hold")?;
        if let Some(adapter) = &self.runtime_adapter {
            adapter.stage_registration_run_start_hold_only(&session_id, reason);
        }
        Ok(())
    }

    async fn unstage_member_registration_run_start_hold(
        &self,
        member_ref: &MemberRef,
        reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "unstage run-start hold")?;
        if let Some(adapter) = &self.runtime_adapter {
            adapter.unstage_registration_run_start_hold(&session_id, reason);
        }
        Ok(())
    }

    async fn hard_cancel_member(
        &self,
        member_ref: &MemberRef,
        reason: &str,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "hard cancel")?;
        if let Some(adapter) = &self.runtime_adapter {
            let expected_state = self.capture_runtime_session_state(&session_id).await;
            if adapter.contains_session(&session_id).await {
                return adapter
                    .hard_cancel_current_run(&session_id, reason)
                    .await
                    .map_err(|error| {
                        MobError::Internal(format!(
                            "runtime-backed hard cancel must resolve through MeerkatMachine for '{session_id}': {error}"
                        ))
                    });
            }

            self.remove_runtime_session_state(&session_id, expected_state.as_ref())
                .await;
            return Err(MobError::Internal(format!(
                "runtime-backed hard cancel requested for unregistered runtime session '{session_id}'"
            )));
        }
        Err(MobError::Internal(format!(
            "mob session hard cancel for '{session_id}' requires MeerkatMachine runtime authority"
        )))
    }

    async fn stop_member_run(
        &self,
        member_ref: &MemberRef,
        expected_run_id: &CoreRunId,
        reason: &str,
    ) -> Result<meerkat_contracts::WireRunStopReceipt, MobError> {
        let session_id = Self::require_session(member_ref, "stop member run")?;
        let Some(adapter) = &self.runtime_adapter else {
            return Err(MobError::Internal(format!(
                "mob session run stop for '{session_id}' requires MeerkatMachine runtime authority"
            )));
        };
        // Like hard cancel: the stop resolves only through the member
        // session's live runtime registration. An unregistered session (for
        // example a legacy peer-only member whose session lives elsewhere) is
        // a typed refusal, never a `NotCurrent` the local machine cannot vouch
        // for.
        if !adapter.contains_session(&session_id).await {
            return Err(MobError::SessionError(SessionError::NotRunning {
                id: session_id,
            }));
        }
        let receipt = adapter
            .stop_run(&session_id, expected_run_id, reason)
            .await
            .map_err(|error| {
                MobError::Internal(format!(
                    "runtime-backed run stop must resolve through MeerkatMachine for '{session_id}': {error}"
                ))
            })?;
        meerkat_runtime::run_stop_wire::wire_run_stop_receipt(&receipt).map_err(MobError::Internal)
    }

    async fn settle_member_retained_run(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
    ) -> Result<meerkat_runtime::RetainedRunSettlement, MobError> {
        let session_id = Self::require_session(member_ref, "settle retained run")?;
        let Some(adapter) = &self.runtime_adapter else {
            return Err(MobError::Internal(format!(
                "settling the retained run of '{session_id}' requires MeerkatMachine runtime authority"
            )));
        };
        match adapter.settle_retained_run(&session_id).await {
            Ok(settlement) => Ok(settlement),
            Err(error) => Err(retained_run_settle_refusal_after_read(
                adapter,
                error,
                member_identity,
                session_id,
            )
            .await),
        }
    }

    async fn request_member_compaction(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
    ) -> Result<meerkat_runtime::CompactionRequestReceipt, MobError> {
        let session_id = Self::require_session(member_ref, "request compaction")?;
        let Some(adapter) = &self.runtime_adapter else {
            return Err(MobError::Internal(format!(
                "a compaction request for '{session_id}' requires MeerkatMachine runtime authority"
            )));
        };
        match adapter.request_compaction(&session_id).await {
            Ok(receipt) => Ok(receipt),
            Err(error) => {
                let unregister_owed = adapter.unregister_owed(&session_id).await;
                Err(compaction_request_refusal(
                    error,
                    member_identity,
                    session_id,
                    unregister_owed,
                ))
            }
        }
    }

    async fn start_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "start turn")?;
        if self.runtime_adapter.is_some() {
            self.ops_adapter
                .report_member_progress(member_ref, "turn dispatched")
                .await?;
            let input = Self::runtime_input_from_turn_request(&req)?;
            return self
                .execute_runtime_input(&session_id, input, req.event_tx)
                .await;
        }

        if req.runtime.input_identity.is_some() {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "stable external input identity requires a runtime-backed member"
                    .to_string(),
            });
        }
        if req.runtime.requester.is_some() {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "a requester requires a runtime-backed member".to_string(),
            });
        }
        self.session_service
            .start_turn(&session_id, req)
            .await
            .map(|_| ())
            .map_err(|error| session_turn_error_to_mob_error(&session_id, error))
    }

    async fn admit_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
    ) -> Result<(), MobError> {
        self.admit_turn_with_admission(member_ref, req)
            .await
            .map(drop)
    }

    async fn admit_turn_with_admission(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
    ) -> Result<Option<super::handle::MemberInputAdmission>, MobError> {
        let session_id = Self::require_session(member_ref, "admit turn")?;
        if self.runtime_adapter.is_some() {
            tracing::debug!(
                session_id = %session_id,
                member_ref = ?member_ref,
                "SessionBackend::admit_turn reporting member progress"
            );
            self.ops_adapter
                .report_member_progress(member_ref, "turn dispatched")
                .await?;
            tracing::debug!(
                session_id = %session_id,
                member_ref = ?member_ref,
                "SessionBackend::admit_turn reported member progress"
            );
            tracing::debug!(
                session_id = %session_id,
                "SessionBackend::admit_turn building runtime input"
            );
            let input = Self::runtime_input_from_turn_request(&req)?;
            tracing::debug!(
                session_id = %session_id,
                input_id = %input.id(),
                "SessionBackend::admit_turn admitting runtime input"
            );
            return self
                .admit_runtime_input(&session_id, input, req.event_tx, None, None)
                .await;
        }

        if req.runtime.input_identity.is_some() {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "stable external input identity requires a runtime-backed member"
                    .to_string(),
            });
        }
        if req.runtime.requester.is_some() {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "a requester requires a runtime-backed member".to_string(),
            });
        }
        // A member that is not runtime-backed has no runtime admission.
        self.admit_direct_session_turn(session_id, req, None, None)
            .await
            .map(|()| None)
    }

    async fn admit_tracked_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
        completion_tx: super::handle::ExactTurnCompletionSender,
        llm_identity_applied_tx: Option<super::handle::MemberTurnLlmIdentityAppliedSender>,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "admit tracked turn")?;
        if self.runtime_adapter.is_some() {
            self.ops_adapter
                .report_member_progress(member_ref, "turn dispatched")
                .await?;
            let input = Self::runtime_input_from_turn_request(&req)?;
            return self
                .admit_runtime_input(
                    &session_id,
                    input,
                    req.event_tx,
                    Some(completion_tx),
                    llm_identity_applied_tx,
                )
                .await
                .map(drop);
        }

        if req.runtime.input_identity.is_some() {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "stable external input identity requires a runtime-backed member"
                    .to_string(),
            });
        }
        if req.runtime.requester.is_some() {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "a requester requires a runtime-backed member".to_string(),
            });
        }
        self.admit_direct_session_turn(
            session_id,
            req,
            Some(completion_tx),
            llm_identity_applied_tx,
        )
        .await
    }

    #[cfg(feature = "runtime-adapter")]
    async fn admit_host_human_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
        completion_tx: Option<super::handle::ExactTurnCompletionSender>,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "admit host human turn")?;
        let input = Self::runtime_input_from_turn_request(&req)?;
        self.admit_runtime_input_with_replay_policy(
            &session_id,
            input,
            req.event_tx,
            completion_tx,
            None,
            meerkat_runtime::accept::InputReplayPolicy::ExactPrompt,
            None,
        )
        .await
        .map(drop)
    }

    #[cfg(feature = "runtime-adapter")]
    async fn admit_governed_input(
        &self,
        member_ref: &MemberRef,
        input: meerkat_runtime::Input,
        completion_tx: super::handle::ExactTurnCompletionSender,
        custody: Option<super::handle::GovernedInputCustody>,
    ) -> Result<super::handle::MemberInputAdmission, MobError> {
        let session_id = Self::require_session(member_ref, "admit governed input")?;
        if self.runtime_adapter.is_none() {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "governed input requires a runtime-backed member".to_string(),
            });
        }
        // A retry must be the exact original: the replay digest and the
        // exact prompt decide replay versus conflict.
        self.admit_runtime_input_with_replay_policy(
            &session_id,
            input,
            None,
            Some(completion_tx),
            None,
            meerkat_runtime::accept::InputReplayPolicy::ExactPrompt,
            custody,
        )
        .await?
        .ok_or_else(|| {
            MobError::Internal(format!(
                "governed input admission returned no canonical input: {session_id}"
            ))
        })
    }

    async fn admit_turn_for_operation(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        req: StartTurnRequest,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "admit turn")?;
        if self.runtime_adapter.is_some() {
            tracing::debug!(
                session_id = %session_id,
                member_ref = ?member_ref,
                operation_id = %operation_id,
                "SessionBackend::admit_turn_for_operation reporting member progress"
            );
            #[cfg(target_arch = "wasm32")]
            {
                tracing::debug!(
                    session_id = %session_id,
                    member_ref = ?member_ref,
                    operation_id = %operation_id,
                    "SessionBackend::admit_turn_for_operation skipping progress report on wasm"
                );
            }
            #[cfg(not(target_arch = "wasm32"))]
            self.ops_adapter.report_member_progress_for_operation(
                member_ref,
                operation_id,
                "turn dispatched",
            )?;
            tracing::debug!(
                session_id = %session_id,
                member_ref = ?member_ref,
                operation_id = %operation_id,
                "SessionBackend::admit_turn_for_operation reported member progress"
            );
            let input = Self::runtime_input_from_turn_request(&req)?;
            tracing::debug!(
                session_id = %session_id,
                input_id = %input.id(),
                operation_id = %operation_id,
                "SessionBackend::admit_turn_for_operation admitting runtime input"
            );
            return self
                .admit_runtime_input(&session_id, input, req.event_tx, None, None)
                .await
                .map(drop);
        }

        self.admit_turn(member_ref, req).await
    }

    async fn start_flow_step(
        &self,
        member_ref: &MemberRef,
        run_id: &RunId,
        step_id: &crate::StepId,
        req: StartTurnRequest,
    ) -> Result<(), MobError> {
        let session_id = Self::require_session(member_ref, "start flow step")?;
        if self.runtime_adapter.is_some() {
            let input = meerkat_runtime::mob_adapter::create_flow_step_input(
                step_id.as_str(),
                req.prompt.clone(),
                &run_id.to_string(),
                0,
                Some({
                    // Consume the canonical carrier; flats only backfill
                    // handling/overlay.
                    let mut turn_metadata = req.runtime.turn_metadata.clone().unwrap_or_default();
                    turn_metadata.handling_mode = Some(
                        turn_metadata
                            .handling_mode
                            .unwrap_or(req.runtime.handling_mode),
                    );
                    if turn_metadata.turn_tool_overlay.is_none() {
                        turn_metadata.turn_tool_overlay = req.runtime.turn_tool_overlay.clone();
                    }
                    turn_metadata
                }),
            );
            return self
                .admit_runtime_input(&session_id, input, req.event_tx, None, None)
                .await
                .map(drop);
        }

        self.start_turn(member_ref, req).await
    }

    async fn interaction_event_injector(
        &self,
        bridge_session_id: &SessionId,
    ) -> Option<Arc<dyn SubscribableInjector>> {
        self.session_service
            .interaction_event_injector(bridge_session_id)
            .await
    }

    async fn is_member_active(&self, member_ref: &MemberRef) -> Result<Option<bool>, MobError> {
        let bridge_session_id = match member_ref.bridge_session_id() {
            Some(id) => id.clone(),
            None => return Ok(None),
        };
        match self.session_service.read(&bridge_session_id).await {
            Ok(view) => Ok(Some(view.state.is_active)),
            Err(meerkat_core::service::SessionError::NotFound { .. }) => Ok(Some(false)),
            Err(error) => Err(error.into()),
        }
    }

    async fn subscribe_member_activity(
        &self,
        member_ref: &MemberRef,
    ) -> Result<Option<super::session_service::MemberSessionActivity>, MobError> {
        let Some(bridge_session_id) = member_ref.bridge_session_id() else {
            return Ok(None);
        };
        match self
            .session_service
            .subscribe_session_activity(bridge_session_id)
            .await
        {
            Ok(activity) => Ok(Some(activity)),
            // Matches `is_member_active`: an unknown session has no turn.
            Err(meerkat_core::service::SessionError::NotFound { .. }) => Ok(Some(
                super::session_service::MemberSessionActivity::inactive(),
            )),
            Err(error) => Err(error.into()),
        }
    }

    async fn prepare_member_session_for_explicit_resume(
        &self,
        session_id: &SessionId,
        deadline: Instant,
        admission: Option<super::state::LifecycleAdmissionSignal>,
    ) -> Result<bool, MobError> {
        self.retire_exact_attachment_for_explicit_resume(session_id, deadline, admission)
            .await
    }

    async fn retire_live_member_session_for_explicit_resume(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<bool, MobError> {
        self.retire_live_attachment_for_explicit_resume(
            session_id,
            deadline,
            OwnLiveAttachment::Retire,
        )
        .await
    }

    async fn ensure_runtime_session_state(&self, member_ref: &MemberRef) -> Result<(), MobError> {
        let bridge_session_id = Self::require_session(member_ref, "ensure runtime session for")?;
        self.runtime_session_state(&bridge_session_id)
            .await?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "runtime adapter unavailable while ensuring session state for '{bridge_session_id}'"
                ))
            })?;
        Ok(())
    }

    async fn reload_degraded_runtime_registration(
        &self,
        member_ref: &MemberRef,
        deadline: Instant,
    ) -> Result<MemberRegistrationReload, MobError> {
        let session_id = Self::require_session(member_ref, "reload runtime registration for")?;
        let Some(adapter) = self.runtime_adapter.as_ref() else {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "runtime registration reload requires a runtime-backed member".to_string(),
            });
        };
        let retained = self
            .reload_registrations
            .lock()
            .await
            .get(&session_id)
            .cloned();
        let custody = match retained {
            Some(custody) => custody,
            None => {
                // The one typed attachment fact dispatch also reads (#1248):
                // durability alone does not make a registration healthy.
                let registration = match adapter.session_attachment_state(&session_id).await {
                    meerkat_runtime::RuntimeSessionAttachmentState::Unregistered => {
                        return Ok(MemberRegistrationReload::NotCurrent);
                    }
                    meerkat_runtime::RuntimeSessionAttachmentState::Attached(_) => {
                        return Ok(MemberRegistrationReload::NotDegraded);
                    }
                    meerkat_runtime::RuntimeSessionAttachmentState::Detached {
                        registration,
                        unregister,
                    } => {
                        return self
                            .release_detached_runtime_registration(
                                adapter,
                                &session_id,
                                registration,
                                &unregister,
                                deadline,
                            )
                            .await;
                    }
                    meerkat_runtime::RuntimeSessionAttachmentState::ReloadRequired {
                        registration,
                        ..
                    } => registration,
                };
                let sidecar = self
                    .capture_runtime_session_state(&session_id)
                    .await
                    .ok_or_else(|| MobError::MemberReloadRefused {
                        session_id: session_id.clone(),
                        reason: "degraded registration has no exact owned reload custody"
                            .to_string(),
                    })?;
                if !adapter
                    .executor_attachment_cleanup_is_current_for_registration(
                        sidecar.witness(),
                        &registration,
                    )
                    .await
                {
                    return Ok(MemberRegistrationReload::NotCurrent);
                }
                let actor =
                    sidecar
                        .actor_witness()
                        .ok_or_else(|| MobError::MemberReloadRefused {
                            session_id: session_id.clone(),
                            reason: "degraded attachment has no exact actor witness".to_string(),
                        })?;
                let ops_binding = MemberSessionDisposalArc::recoverable_ops_binding_witness(
                    Some(&self.ops_adapter),
                    &session_id,
                )
                .map_err(|error| session_turn_error_to_mob_error(&session_id, error))?;
                let candidate = Arc::new(Mutex::new(ReloadRegistrationCustody {
                    registration,
                    attachment: sidecar.witness().clone(),
                    actor,
                    ops_binding,
                    phase: ReloadRegistrationPhase::Degraded,
                }));
                self.reload_registrations
                    .lock()
                    .await
                    .entry(session_id.clone())
                    .or_insert(candidate)
                    .clone()
            }
        };
        let mut owned = custody.lock().await;
        if let ReloadRegistrationPhase::ClaimCleanup {
            successor,
            retained,
        } = owned.phase.clone()
        {
            let mut pending =
                retained
                    .lock()
                    .await
                    .take()
                    .ok_or_else(|| MobError::MemberReloadRefused {
                        session_id: session_id.clone(),
                        reason: "exact reload claim cleanup is already owned".to_string(),
                    })?;
            match pending.prepared.rollback_now().await {
                Ok(_) => {
                    owned.phase = ReloadRegistrationPhase::Restoring(successor);
                }
                Err(error) => {
                    let reason =
                        format!("{}; exact rollback retry failed: {error}", pending.failure);
                    *retained.lock().await = Some(pending);
                    return Err(MobError::MemberReloadRefused { session_id, reason });
                }
            }
        }
        match &owned.phase {
            ReloadRegistrationPhase::Restoring(successor) => {
                return Ok(MemberRegistrationReload::Discarded {
                    successor: successor.clone(),
                });
            }
            ReloadRegistrationPhase::Published {
                successor,
                publication,
            } => {
                return Ok(MemberRegistrationReload::Published {
                    successor: successor.clone(),
                    publication: publication.clone(),
                });
            }
            ReloadRegistrationPhase::Degraded | ReloadRegistrationPhase::ColdSuccessor(_) => {}
            ReloadRegistrationPhase::ClaimCleanup { .. } => {
                return Err(MobError::MemberReloadRefused {
                    session_id,
                    reason: "exact reload claim cleanup remains owned".to_string(),
                });
            }
        }
        // The durable probe precedes cleanup. A failed cold preparation later
        // retains these same capabilities even after the sidecar was removed.
        if !self.session_service.supports_persistent_sessions() {
            return Err(MobError::MemberReloadRefused {
                session_id: session_id.clone(),
                reason: "session service holds no durable session authority to reload from"
                    .to_string(),
            });
        }
        let authority = self
            .session_service
            .observe_session_resume_authority(&session_id)
            .await
            .map_err(|error| MobError::MemberReloadRefused {
                session_id: session_id.clone(),
                reason: format!("durable session authority is not readable: {error}"),
            })?;
        match authority.lifecycle() {
            super::session_service::SessionResumeLifecycle::Active { .. } => {}
            lifecycle => {
                return Err(MobError::MemberReloadRefused {
                    session_id: session_id.clone(),
                    reason: format!(
                        "durable session authority is not resumable ({lifecycle:?}); the live shell is retained"
                    ),
                });
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(MobError::MemberReloadTimedOut {
                session_id: session_id.clone(),
                stage: "durability_reload_discard",
            });
        }
        // The actor bounds the caller's observation while retaining its
        // admission lane. Await actual runtime settlement: timing out this
        // observer would leave the process-owned discard running after the
        // member's lane was released.
        let successor = match owned.phase.clone() {
            ReloadRegistrationPhase::ColdSuccessor(successor) => successor,
            ReloadRegistrationPhase::Degraded => {
                let settlement = adapter
                    .reload_required_registration_until_settled_if_current(
                        &owned.registration,
                        &owned.attachment,
                        owned
                            .ops_binding
                            .as_ref()
                            .map(|witness| witness.retention_request()),
                    )
                    .await
                    .map_err(|error| {
                        MobError::Internal(format!(
                            "durability-reload disposal failed for {session_id}: {error}"
                        ))
                    })?;
                match settlement {
                    meerkat_runtime::ReloadRequiredRegistrationSettlement::Discarded {
                        successor,
                    } => {
                        owned.phase = ReloadRegistrationPhase::ColdSuccessor(successor.clone());
                        successor
                    }
                    meerkat_runtime::ReloadRequiredRegistrationSettlement::NotDegraded => {
                        self.remove_reload_custody(&session_id, &custody).await;
                        return Ok(MemberRegistrationReload::NotDegraded);
                    }
                    meerkat_runtime::ReloadRequiredRegistrationSettlement::NotCurrent => {
                        self.remove_reload_custody(&session_id, &custody).await;
                        return Ok(MemberRegistrationReload::NotCurrent);
                    }
                }
            }
            ReloadRegistrationPhase::Restoring(_)
            | ReloadRegistrationPhase::Published { .. }
            | ReloadRegistrationPhase::ClaimCleanup { .. } => {
                return Err(MobError::Internal(
                    "reload restoration advanced during exclusive custody".to_string(),
                ));
            }
        };
        // Runtime teardown is already terminal before B is acquired. Fence
        // both executor publication and registration replacement while the
        // service compares/removes the captured predecessor actor. The order
        // is B -> T -> optional L -> M -> persistent service R; no runtime
        // teardown join is permitted while these cleanup guards are held.
        let boundary = self
            .session_service
            .acquire_runtime_turn_finalization_guard(&session_id)
            .await
            .map_err(MobError::SessionError)?;
        let registration_lease = match adapter
            .lock_ownerless_registration_for_actor_cleanup(&successor)
            .await
            .map_err(|error| {
                MobError::Internal(format!("reload successor cleanup admission: {error}"))
            })? {
            meerkat_runtime::RuntimeOwnerlessRegistrationAdmission::Acquired(lease) => lease,
            meerkat_runtime::RuntimeOwnerlessRegistrationAdmission::NotCurrent => {
                self.remove_reload_custody(&session_id, &custody).await;
                return Ok(MemberRegistrationReload::NotCurrent);
            }
            meerkat_runtime::RuntimeOwnerlessRegistrationAdmission::CurrentButOwned => {
                return Err(MobError::MemberReloadRefused {
                    session_id: session_id.clone(),
                    reason: "the exact recovered registration has another owner; reload custody is retained".to_string(),
                });
            }
        };
        // The member keeps its adapter-local operation binding across the
        // reload (same binding incarnation, same operation identity); only
        // its machine-owned registry follows the exact cold successor, into
        // which the retention request reloaded the operation. Without this
        // rebind the re-materialization would find a binding pinned to the
        // discarded registry and refuse it as a different incarnation.
        let prepared_ops_rebind = if let Some(prior_ops_binding) = owned.ops_binding.as_ref() {
            let successor_registry = adapter
                .ops_lifecycle_registry_if_current_registration(&successor)
                .await
                .ok_or_else(|| {
                    MobError::Internal(format!(
                        "durability-reload cold successor registration for {session_id} changed before its operation registry could be rebound"
                    ))
                })?;
            Some(
                self.ops_adapter
                    .prepare_session_registry_rebind_after_reload_discard(
                        &session_id,
                        prior_ops_binding,
                        successor_registry as Arc<dyn OpsLifecycleRegistry>,
                    )?,
            )
        } else {
            None
        };
        self.session_service
            .discard_live_session_actor_after_durability_reload_required(&owned.actor)
            .await
            .map_err(MobError::SessionError)?;
        if let Some(prepared_ops_rebind) = prepared_ops_rebind {
            prepared_ops_rebind.commit();
        }
        owned.phase = ReloadRegistrationPhase::Restoring(successor.clone());
        drop(registration_lease);
        drop(boundary);
        drop(owned);
        #[cfg(test)]
        pause_reload_before_warm_claim_for_test(&session_id).await;
        Ok(MemberRegistrationReload::Discarded { successor })
    }

    async fn comms_runtime(&self, member_ref: &MemberRef) -> Option<Arc<dyn CoreCommsRuntime>> {
        let bridge_session_id = member_ref.bridge_session_id()?;
        self.session_service.comms_runtime(bridge_session_id).await
    }

    async fn trusted_peer_spec(
        &self,
        member_ref: &MemberRef,
        fallback_name: &str,
        fallback_peer_id: &str,
    ) -> Result<TrustedPeerDescriptor, MobError> {
        let trusted_peer = if let Some(session_id) = member_ref.bridge_session_id() {
            match self.session_service.comms_runtime(session_id).await {
                Some(runtime) => {
                    if let Some(spec) =
                        Self::trusted_peer_spec_from_runtime(fallback_name, &*runtime)?
                    {
                        spec
                    } else {
                        Self::trusted_peer_spec(fallback_name, fallback_peer_id)?
                    }
                }
                None => Self::trusted_peer_spec(fallback_name, fallback_peer_id)?,
            }
        } else {
            Self::trusted_peer_spec(fallback_name, fallback_peer_id)?
        };
        tracing::debug!(
            fallback_name,
            "SessionBackend::trusted_peer_spec marking member peer ready"
        );
        self.ops_adapter
            .mark_member_peer_ready(member_ref, fallback_name, trusted_peer.clone())
            .await?;
        tracing::debug!(
            fallback_name,
            "SessionBackend::trusted_peer_spec marked member peer ready"
        );
        Ok(trusted_peer)
    }

    async fn trusted_peer_spec_for_operation(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        fallback_name: &str,
        fallback_peer_id: &str,
    ) -> Result<TrustedPeerDescriptor, MobError> {
        let trusted_peer = if let Some(session_id) = member_ref.bridge_session_id() {
            match self.session_service.comms_runtime(session_id).await {
                Some(runtime) => {
                    if let Some(spec) =
                        Self::trusted_peer_spec_from_runtime(fallback_name, &*runtime)?
                    {
                        spec
                    } else {
                        Self::trusted_peer_spec(fallback_name, fallback_peer_id)?
                    }
                }
                None => Self::trusted_peer_spec(fallback_name, fallback_peer_id)?,
            }
        } else {
            Self::trusted_peer_spec(fallback_name, fallback_peer_id)?
        };
        tracing::debug!(
            fallback_name,
            operation_id = %operation_id,
            "SessionBackend::trusted_peer_spec_for_operation marking member peer ready"
        );
        self.ops_adapter.mark_member_peer_ready_for_operation(
            member_ref,
            operation_id,
            fallback_name,
            trusted_peer.clone(),
        )?;
        tracing::debug!(
            fallback_name,
            operation_id = %operation_id,
            "SessionBackend::trusted_peer_spec_for_operation marked member peer ready"
        );
        Ok(trusted_peer)
    }

    async fn publish_trusted_peer_spec_for_operation(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        trusted_peer: TrustedPeerDescriptor,
    ) -> Result<(), MobError> {
        let peer_name = trusted_peer.name.as_str().to_string();
        tracing::debug!(
            peer_name,
            operation_id = %operation_id,
            "SessionBackend::publish_trusted_peer_spec_for_operation publishing exact member peer readiness"
        );
        self.ops_adapter.mark_member_peer_ready_for_operation(
            member_ref,
            operation_id,
            &peer_name,
            trusted_peer,
        )
    }

    async fn active_operation_id_for_member(&self, member_ref: &MemberRef) -> Option<OperationId> {
        let bridge_session_id = member_ref.bridge_session_id()?;
        self.ops_adapter
            .active_operation_id_for_session(bridge_session_id)
            .await
    }

    async fn bind_member_owner_context(
        &self,
        member_ref: &MemberRef,
        owner_bridge_session_id: SessionId,
        ops_registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<(), MobError> {
        let Some(bridge_session_id) = member_ref.bridge_session_id().cloned() else {
            return Err(MobError::Internal(
                "member has no session bridge for canonical ops binding".into(),
            ));
        };
        self.ops_adapter.bind_session_registry(
            bridge_session_id,
            owner_bridge_session_id,
            ops_registry,
        )?;
        Ok(())
    }

    async fn settle_session_ops_binding_for_explicit_resume_repoint(
        &self,
        superseded_session_id: &SessionId,
        successor_session_id: &SessionId,
    ) -> Result<(), MobError> {
        let repointed = self
            .ops_adapter
            .repoint_parent_owned_session_binding(superseded_session_id, successor_session_id)?;
        match &repointed {
            super::ops_adapter::SessionRepointOpsBinding::NoRetainedBinding
            | super::ops_adapter::SessionRepointOpsBinding::NotParentOwned => tracing::debug!(
                superseded_session_id = %superseded_session_id,
                successor_session_id = %successor_session_id,
                repointed = ?repointed,
                "explicit-resume repoint left no parent-owned operation binding to move"
            ),
            _ => tracing::info!(
                superseded_session_id = %superseded_session_id,
                successor_session_id = %successor_session_id,
                repointed = ?repointed,
                "explicit-resume repoint settled the parent-owned operation binding of the superseded session"
            ),
        }
        Ok(())
    }

    async fn restore_member_owner_context_for_explicit_resume(
        &self,
        member_ref: &MemberRef,
        owner_bridge_session_id: SessionId,
        ops_registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<(), MobError> {
        let Some(bridge_session_id) = member_ref.bridge_session_id().cloned() else {
            return Err(MobError::Internal(
                "member has no session bridge for canonical ops binding".into(),
            ));
        };
        let restored = self
            .ops_adapter
            .restore_session_binding_for_explicit_resume(
                bridge_session_id.clone(),
                owner_bridge_session_id,
                ops_registry,
            )?;
        if let super::ops_adapter::ExplicitResumeSessionBindingRestore::RetainedOwnerContext {
            owner_bridge_session_id,
        } = &restored
        {
            tracing::debug!(
                member_session_id = %bridge_session_id,
                owner_bridge_session_id = %owner_bridge_session_id,
                "explicit resume retained the coordinator-owned operation binding of a parent-owned member"
            );
        }
        Ok(())
    }

    async fn rearm_all_checkpointers(&self) {
        self.session_service.rearm_all_checkpointers().await;
    }
}

#[cfg(feature = "runtime-adapter")]
#[derive(Clone)]
pub struct MultiBackendProvisioner {
    session: SessionBackend,
    /// Presence carrier: a definition that never declared an external
    /// backend cannot spawn peer-only members (the former `ExternalBackend`
    /// unit wrapper is deleted — the config IS the fact).
    external: Option<ExternalBackendConfig>,
    supervisor_bridge: Arc<super::MobSupervisorBridge>,
    binding_persistence: Option<ProvisionerBindingPersistence>,
}

#[cfg(feature = "runtime-adapter")]
struct ExternalBindingTarget {
    peer_name: String,
    peer_id: String,
    address: String,
    bootstrap_token: Option<super::bridge_protocol::BridgeBootstrapToken>,
    /// Ed25519 signing pubkey of the external process. Propagated into the
    /// supervisor's trust store so inbound signed-envelope replies admit past
    /// ingress `is_trusted` gating.
    pubkey: [u8; 32],
    direct_member_incarnation: super::bridge_protocol::BridgeDirectMemberIncarnation,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Clone)]
struct ProvisionerBindingPersistence {
    mob_id: crate::MobId,
    runtime_metadata: Arc<dyn crate::store::MobRuntimeMetadataStore>,
}

#[cfg(feature = "runtime-adapter")]
type PeerOnlyBindingParts<'a> = (&'a str, &'a str, Option<&'a str>, [u8; 32]);

#[cfg(feature = "runtime-adapter")]
impl MultiBackendProvisioner {
    /// Whether a remote command failed because the peer is not bound to this
    /// supervisor right now (it rebinds later).
    fn peer_not_bound(error: &MobError) -> bool {
        matches!(
            error,
            MobError::BridgeCommandRejected {
                cause: super::bridge_protocol::BridgeRejectionCause::NotBound
                    | super::bridge_protocol::BridgeRejectionCause::StaleSupervisor
                    | super::bridge_protocol::BridgeRejectionCause::SenderMismatch,
                ..
            }
        )
    }

    /// Release a peer that has just bound while the mob's run-start posture is
    /// Released (#1500). A failure is retried by the peer's next bind.
    async fn release_run_starts_on_bound_peer(
        &self,
        peer: &TrustedPeerDescriptor,
        peer_id: &str,
        timeout: Duration,
    ) {
        let released = async {
            let supervisor = self.bridge_supervisor_payload_for_recipient(peer).await?;
            let command = super::bridge_protocol::BridgeCommand::ReleaseRunStarts(
                super::bridge_protocol::BridgeRunStartReleasePayload {
                    supervisor: supervisor.supervisor,
                    epoch: supervisor.epoch,
                    protocol_version: supervisor.protocol_version,
                    expected_member: None,
                },
            );
            self.send_bridge_command_typed::<super::bridge_protocol::BridgeAck>(
                peer, &command, timeout,
            )
            .await
            .map(|_| ())
        }
        .await;
        if let Err(error) = released {
            tracing::warn!(
                peer_id,
                error = %error,
                "releasing a rebound member's run-start hold failed; its next bind retries"
            );
        }
    }

    /// Hold a peer that has just bound while the mob's run-start posture is
    /// Held (#1500). A failure is retried by the peer's next bind.
    async fn hold_run_starts_on_bound_peer(
        &self,
        peer: &TrustedPeerDescriptor,
        peer_id: &str,
        timeout: Duration,
    ) {
        let held = async {
            let supervisor = self.bridge_supervisor_payload_for_recipient(peer).await?;
            let command = super::bridge_protocol::BridgeCommand::HoldRunStarts(
                super::bridge_protocol::BridgeRunStartHoldPayload {
                    supervisor: supervisor.supervisor,
                    epoch: supervisor.epoch,
                    protocol_version: supervisor.protocol_version,
                    expected_member: None,
                    cancel_current_run: false,
                },
            );
            self.send_bridge_command_typed::<super::bridge_protocol::BridgeRunStartHoldResponse>(
                peer, &command, timeout,
            )
            .await
            .map(|_| ())
        }
        .await;
        if let Err(error) = held {
            tracing::warn!(
                peer_id,
                error = %error,
                "holding a rebound member's run starts failed; its next bind retries"
            );
        }
    }

    /// Authorize the supervisor at a remote member host and return the peer
    /// and the supervisor payload for a member-addressed command.
    async fn authorized_remote_member_peer(
        &self,
        peer_id: &str,
        address: &str,
        pubkey: [u8; 32],
        bootstrap_token: Option<&super::bridge_protocol::BridgeBootstrapToken>,
        context: &str,
    ) -> Result<
        (
            TrustedPeerDescriptor,
            super::bridge_protocol::BridgeSupervisorPayload,
        ),
        MobError,
    > {
        let peer = Self::peer_only_spec_from_parts(peer_id, address, pubkey)?;
        let authorization = self
            .ensure_supervisor_authorized(
                &peer,
                Some((
                    peer_id,
                    address,
                    bootstrap_token.map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                    pubkey,
                )),
                None,
            )
            .await?;
        if let Some(observation) = authorization.rebind_required {
            return Err(MobError::BridgeCommandRejected {
                cause: observation.rejection_cause,
                reason: format!("peer-only {context} was rejected by the remote member"),
            });
        }
        let peer = authorization.peer;
        let supervisor = self.bridge_supervisor_payload_for_recipient(&peer).await?;
        Ok((peer, supervisor))
    }

    pub fn new(
        session_service: Arc<dyn MobSessionService>,
        runtime_adapter: Option<Arc<MeerkatMachine>>,
        workgraph_service: Option<meerkat::WorkGraphService>,
        external: Option<ExternalBackendConfig>,
        supervisor_bridge: Arc<super::MobSupervisorBridge>,
    ) -> Self {
        let session =
            SessionBackend::new(session_service.clone(), runtime_adapter, workgraph_service);
        Self {
            session,
            external,
            supervisor_bridge,
            binding_persistence: None,
        }
    }

    pub(super) async fn retire_exact_attachment_for_explicit_resume(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, MobError> {
        let deadline = Instant::now() + EXPLICIT_RESUME_RETIRE_TOTAL_TIMEOUT;
        self.session
            .retire_exact_attachment_for_explicit_resume(session_id, deadline, None)
            .await
    }

    /// Release this provisioner's own live exact attachment of `session_id`
    /// with no rebuild after it: the live materialization of a seat session
    /// a retryable wake keeps. The attachment is retired as
    /// [`MobProvisioner::retire_live_member_session_for_explicit_resume`]
    /// retires one, except that the inputs queued on its registration end as
    /// stopped instead of staying queued: no rebuild follows to run them,
    /// and the member stays Dormant until its next wake. Returns `true` once
    /// the attachment was retired, `false` when nothing was retired (no
    /// runtime adapter participates).
    pub(super) async fn release_live_member_session_without_rebuild(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<bool, MobError> {
        self.session
            .retire_live_attachment_for_explicit_resume(
                session_id,
                deadline,
                OwnLiveAttachment::Release,
            )
            .await
    }

    /// The exact session-operation binding authority owned by this
    /// provisioner's session backend. The actor's pre-retire runtime quiesce
    /// path consults it so a durability-reload discard retains the exact
    /// bound operation identity.
    pub(super) fn session_ops_adapter(&self) -> Arc<super::ops_adapter::MobOpsAdapter> {
        self.session.session_ops_adapter()
    }

    pub fn with_member_runtime_registration_hook(
        mut self,
        hook: Arc<dyn super::MemberRuntimeRegistrationHook>,
    ) -> Self {
        self.session = self.session.with_member_runtime_registration_hook(hook);
        self
    }

    pub fn with_durable_resume_gate(mut self, gate: Arc<dyn super::DurableResumeGate>) -> Self {
        self.session = self.session.with_durable_resume_gate(gate);
        self
    }

    pub(super) fn with_composition_signal_dispatcher(
        mut self,
        dispatcher: Option<meerkat_runtime::meerkat_machine::MeerkatCompositionSignalDispatcher>,
    ) -> Self {
        self.session.composition_signal_dispatcher = dispatcher;
        self
    }

    /// Count the detached owners of this provisioner's session backend into
    /// the mob actor's shared work guard (see `work_guard`).
    pub(super) fn with_work_guards(
        mut self,
        work_guards: super::work_guard::WorkGuardCounter,
    ) -> Self {
        self.session = self.session.with_work_guards(work_guards);
        self
    }

    pub fn with_binding_persistence(
        mut self,
        mob_id: crate::MobId,
        runtime_metadata: Arc<dyn crate::store::MobRuntimeMetadataStore>,
    ) -> Self {
        self.binding_persistence = Some(ProvisionerBindingPersistence {
            mob_id,
            runtime_metadata,
        });
        self
    }

    async fn peer_only_spec(
        &self,
        member_ref: &MemberRef,
    ) -> Result<TrustedPeerDescriptor, MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                peer_id,
                address,
                pubkey,
                session_id: None,
                ..
            } => Self::peer_only_spec_from_parts(peer_id, address, *pubkey),
            _ => Err(MobError::Internal(
                "peer-only spec requested for non-peer-only member".to_string(),
            )),
        }
    }

    async fn direct_member_binding_for_ref(
        &self,
        member_ref: &MemberRef,
        expected_identity: Option<&AgentIdentity>,
    ) -> Result<crate::store::ExternalBindingOverlayRecord, MobError> {
        let persistence =
            self.binding_persistence
                .as_ref()
                .ok_or_else(|| MobError::UnsupportedForMode {
                    mode: crate::MobRuntimeMode::TurnDriven,
                    reason: "peer-only V5 retirement requires durable direct-bind authority"
                        .to_string(),
                })?;
        let authority = persistence
            .runtime_metadata
            .load_supervisor_authority(&persistence.mob_id)
            .await?
            .ok_or_else(|| {
                MobError::Internal(
                    "peer-only retirement has no durable supervisor authority".to_string(),
                )
            })?;
        if authority.protocol_version < super::bridge_protocol::BridgeProtocolVersion::V5 {
            return Err(MobError::SupervisorProtocolUpgradeRequired {
                operation: "retire_member".to_string(),
                current: authority.protocol_version,
                required: super::bridge_protocol::BridgeProtocolVersion::V5,
            });
        }
        let mut matches = persistence
            .runtime_metadata
            .list_external_binding_overlays(&persistence.mob_id)
            .await?
            .into_iter()
            .filter(|record| {
                record.status == crate::store::ExternalBindingOverlayStatus::DirectBindBound
                    && matches!(
                        (record.normalized_member_ref.as_ref(), member_ref),
                        (
                            Some(MemberRef::BackendPeer {
                                peer_id: stored_peer_id,
                                address: stored_address,
                                pubkey: stored_pubkey,
                                session_id: stored_session_id,
                                ..
                            }),
                            MemberRef::BackendPeer {
                                peer_id,
                                address,
                                pubkey,
                                session_id,
                                ..
                            }
                        ) if stored_peer_id == peer_id
                            && stored_address == address
                            && stored_pubkey == pubkey
                            && stored_session_id == session_id
                    )
                    && expected_identity.is_none_or(|identity| record.agent_identity == *identity)
            });
        let record = matches.next().ok_or_else(|| MobError::UnsupportedForMode {
            mode: crate::MobRuntimeMode::TurnDriven,
            reason: "peer-only member has no exact V5 direct-bind fence".to_string(),
        })?;
        if matches.next().is_some() {
            return Err(MobError::ExternalMemberCleanupUncertain {
                reason: "peer-only member resolves to multiple direct-bind fences".to_string(),
            });
        }
        if record.direct_member_fence.is_none() {
            return Err(MobError::ExternalMemberCleanupUncertain {
                reason: "bound direct-member authority has no runtime fence".to_string(),
            });
        }
        Ok(record)
    }

    async fn delete_exact_direct_member_binding(
        &self,
        expected: &crate::store::ExternalBindingOverlayRecord,
    ) -> Result<(), MobError> {
        let persistence = self.binding_persistence.as_ref().ok_or_else(|| {
            MobError::ExternalMemberCleanupUncertain {
                reason: "exact direct-member cleanup lost its durable binding store".to_string(),
            }
        })?;
        let deleted = persistence
            .runtime_metadata
            .compare_and_delete_external_direct_bind(&persistence.mob_id, expected)
            .await?;
        if !deleted {
            return Err(MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "direct-member cleanup for '{}' generation {} observed a newer durable fence and retained it",
                    expected.agent_identity,
                    expected.generation.get()
                ),
            });
        }
        Ok(())
    }

    fn peer_only_spec_from_parts(
        peer_id: &str,
        address: &str,
        pubkey: [u8; 32],
    ) -> Result<TrustedPeerDescriptor, MobError> {
        let peer_name = address
            .strip_prefix("inproc://")
            .map(|value| value.split('?').next().unwrap_or(value).to_string())
            .unwrap_or_else(|| format!("mob_member/backend_peer/{peer_id}"));
        let result = TrustedPeerDescriptor::unsigned_with_pubkey(
            peer_name,
            peer_id.to_string(),
            pubkey,
            address.to_string(),
        );
        result.map_err(|error| MobError::WiringError(format!("invalid peer-only spec: {error}")))
    }

    fn validated_external_peer_spec(
        peer_name: &str,
        peer_id: &str,
        address: &str,
        pubkey: [u8; 32],
    ) -> Result<TrustedPeerDescriptor, MobError> {
        let result = TrustedPeerDescriptor::unsigned_with_pubkey(
            peer_name.to_string(),
            peer_id.to_string(),
            pubkey,
            address.to_string(),
        );
        result.map_err(|error| {
            MobError::WiringError(format!(
                "invalid external peer spec for '{peer_name}': {error}"
            ))
        })
    }

    fn bridge_bootstrap_token_from_binding(
        address: &str,
        bootstrap_token: Option<&str>,
    ) -> Result<super::bridge_protocol::BridgeBootstrapToken, MobError> {
        bootstrap_token
            .filter(|token| !token.is_empty())
            .map(super::bridge_protocol::BridgeBootstrapToken::new)
            .ok_or_else(|| {
                MobError::WiringError(format!(
                    "external runtime binding for '{address}' is missing typed bootstrap_token field"
                ))
            })
    }

    async fn bridge_supervisor_payload(
        &self,
    ) -> Result<super::bridge_protocol::BridgeSupervisorPayload, MobError> {
        let authority = self.supervisor_bridge.authority().await;
        let spec = self.supervisor_bridge.supervisor_spec().await?;
        Ok(super::bridge_protocol::BridgeSupervisorPayload {
            supervisor: spec.into(),
            epoch: authority.epoch,
            protocol_version: authority.protocol_version,
        })
    }

    async fn bridge_supervisor_payload_for_recipient(
        &self,
        recipient: &TrustedPeerDescriptor,
    ) -> Result<super::bridge_protocol::BridgeSupervisorPayload, MobError> {
        let authority = self.supervisor_bridge.authority().await;
        let spec = self
            .supervisor_bridge
            .supervisor_spec_for_recipient(recipient)
            .await?;
        Ok(super::bridge_protocol::BridgeSupervisorPayload {
            supervisor: spec.into(),
            epoch: authority.epoch,
            protocol_version: authority.protocol_version,
        })
    }

    fn bridge_rejection_reply(
        protocol_version: super::bridge_protocol::BridgeProtocolVersion,
        value: &serde_json::Value,
    ) -> Option<super::bridge_protocol::BridgeRejectionReply> {
        super::bridge_protocol::decode_bridge_rejection_reply(protocol_version, value)
    }

    fn bridge_rejection_error(rejection: super::bridge_protocol::BridgeRejectionReply) -> MobError {
        MobError::from(rejection)
    }

    /// `trust_recipient` mutates the supervisor bridge DSL before reconciling
    /// the live comms row.  Its error therefore cannot certify that trust is
    /// absent.  The provisioner cannot close the actor-owned
    /// `pending_recipient_trust` obligation, so surface the existing typed
    /// cleanup-uncertain class and let the machine owner retain/fail-stop it.
    fn uncertain_recipient_trust_install(error: MobError) -> MobError {
        MobError::ExternalMemberCleanupUncertain {
            reason: format!(
                "recipient trust install failed after its declarative projection may have committed: {error}; trust state and the machine-owned pending obligation must be retained for cold repair"
            ),
        }
    }

    async fn ensure_supervisor_authorized(
        &self,
        peer: &TrustedPeerDescriptor,
        binding: Option<PeerOnlyBindingParts<'_>>,
        rebind_authority: Option<&PeerOnlyRebindAuthority>,
    ) -> Result<PeerOnlySupervisorAuthorization, MobError> {
        if let Some((current, pending)) = self.pending_supervisor_rotation().await?
            && pending
                .accepted_peer_ids
                .iter()
                .any(|peer_id| peer_id == &peer.peer_id.to_string())
        {
            return Err(Self::pending_supervisor_rotation_blocks_rebind(
                &current, &pending, peer,
            ));
        }
        let payload = self.bridge_supervisor_payload_for_recipient(peer).await?;
        let protocol_version = payload.protocol_version;
        let command = super::bridge_protocol::BridgeCommand::AuthorizeSupervisor(payload);
        // Transport requires the recipient be trusted before the request can be
        // routed (see comms admission), so trust is installed before the send.
        // The invariant is enforced by rolling trust newly installed by THIS
        // attempt back on every path where this `peer` is not a CONFIRMED,
        // ACCEPTED supervisor (fail closed). Trust that pre-existed the call
        // was established by an earlier confirmed terminality and is left in
        // place. The corresponding MobMachine `pending_recipient_trust`
        // obligation is owned by the actor around external provisioning. The
        // provisioner can read the durable pending rotation to refuse an old-
        // authority rebind, but cannot rewrite that MobMachine-owned fact.
        let install = self
            .supervisor_bridge
            .trust_recipient(peer)
            .await
            .map_err(Self::uncertain_recipient_trust_install)?;
        // 60s (not 30s): the requester must tolerate the same async
        // trust/peer-registration propagation lag the live peer waits out
        // before replying (see `spawn_live_external_peer`, 60s). It bounds only
        // genuine failure-lag — the happy path returns as soon as the reply
        // lands. Under high-parallelism RBE, loopback registration can lag tens
        // of seconds; in real deployments it propagates in milliseconds.
        let value = match self
            .supervisor_bridge
            .send_bridge_command(peer, &command, Duration::from_mins(1))
            .await
        {
            Ok(value) => value,
            Err(send_error) => {
                return Err(self
                    .rollback_supervisor_recipient_trust(peer, install, send_error)
                    .await);
            }
        };
        if let Some(rejection) = Self::bridge_rejection_reply(protocol_version, &value) {
            // The provisioner does NOT own the recoverable-vs-fatal verdict for
            // a rejection cause — that is a MobMachine-owned fact. When a
            // binding is present we hoist the raw typed cause up to the
            // machine-owning caller (resume builder) instead of self-classifying.
            // When `rebind_authority` is already present, the caller has classified
            // the cause as recoverable and minted the rebind authority, so we
            // proceed with the inline bind path.
            if let Some(cause) = rejection.typed_cause()
                && let Some((peer_id, address, bootstrap_token, pubkey)) = binding
            {
                let effective_bootstrap_token =
                    match Self::bridge_bootstrap_token_from_binding(address, bootstrap_token) {
                        Ok(token) => token,
                        Err(binding_error) => {
                            return Err(self
                                .rollback_supervisor_recipient_trust(peer, install, binding_error)
                                .await);
                        }
                    };
                let expected_address = super::bridge_protocol::canonicalize_bridge_address(address);
                let expected_peer =
                    match Self::peer_only_spec_from_parts(peer_id, &expected_address, pubkey) {
                        Ok(peer) => peer,
                        Err(peer_error) => {
                            return Err(self
                                .rollback_supervisor_recipient_trust(peer, install, peer_error)
                                .await);
                        }
                    };
                let Some(rebind_authority) = rebind_authority else {
                    // No rebind authority yet: hoist the observation so the
                    // machine-owning caller can classify and re-attempt. Trust
                    // newly installed for this rejected attempt must not
                    // survive between attempts; pre-existing confirmed trust
                    // is left in place.
                    if install == super::supervisor_bridge::RecipientTrustInstall::NewlyInstalled
                        && let Err(untrust_error) =
                            self.supervisor_bridge.untrust_recipient(peer).await
                    {
                        return Err(MobError::ExternalMemberCleanupUncertain {
                            reason: format!(
                                "AuthorizeSupervisor rejection for '{peer_id}' could not roll back rejected recipient trust: {untrust_error}; trust and the machine-owned pending obligation must be retained"
                            ),
                        });
                    }
                    return Ok(PeerOnlySupervisorAuthorization {
                        peer: expected_peer.clone(),
                        rebind_required: Some(PeerOnlyRebindObservation {
                            observed_peer: expected_peer,
                            bootstrap_token: effective_bootstrap_token,
                            rejection_cause: cause,
                        }),
                        direct_member_fence: None,
                    });
                };
                let pending_rotation = match self.pending_supervisor_rotation().await {
                    Ok(pending_rotation) => pending_rotation,
                    Err(load_error) => {
                        return Err(self
                            .rollback_supervisor_recipient_trust(peer, install, load_error)
                            .await);
                    }
                };
                if let Some((current, pending)) = pending_rotation {
                    let pending_error =
                        Self::pending_supervisor_rotation_blocks_rebind(&current, &pending, peer);
                    return Err(self
                        .rollback_supervisor_recipient_trust(peer, install, pending_error)
                        .await);
                }
                if rebind_authority.peer.name != expected_peer.name
                    || rebind_authority.peer.peer_id != expected_peer.peer_id
                    || rebind_authority.peer.address != expected_peer.address
                    || rebind_authority.peer.pubkey != expected_peer.pubkey
                {
                    // The rejected recipient cannot be rebound to a matching
                    // authority, so it is not a confirmed supervisor and its
                    // trust must not survive.
                    let mismatch = MobError::WiringError(format!(
                        "peer-only rebind authority for '{peer_id}' does not match MobMachine member peer endpoint"
                    ));
                    return Err(self
                        .rollback_supervisor_recipient_trust(peer, install, mismatch)
                        .await);
                }
                // Re-bind the same peer (the bind observes/reuses the outer
                // recipient trust). A certified pre-send failure or rejection
                // rolls that trust back; sent-but-unterminated ambiguity keeps
                // it as exact reconciliation authority.
                let bind: super::bridge_protocol::BridgeBindResponse = match self
                    .bind_peer_only_member(
                        peer,
                        peer_id,
                        address,
                        bootstrap_token,
                        rebind_authority.direct_member_incarnation.clone(),
                    )
                    .await
                {
                    Ok((bind, _bind_trust_install)) => bind,
                    Err(bind_error) if bind_error.external_member_cleanup_is_uncertain() => {
                        // The inner BindMember reused the outer trust edge
                        // (`AlreadyTrusted`) and crossed its send boundary.
                        // Rolling back the outer `NewlyInstalled` token here
                        // would remove the very trust retained for exact
                        // rebind reconciliation.
                        return Err(bind_error);
                    }
                    Err(bind_error) => {
                        return Err(self
                            .rollback_supervisor_recipient_trust(peer, install, bind_error)
                            .await);
                    }
                };
                let returned_address =
                    super::bridge_protocol::canonicalize_bridge_address(&bind.address);
                if bind.peer_id != peer_id || returned_address != expected_address {
                    return Err(MobError::ExternalMemberCleanupUncertain {
                        reason: format!(
                            "peer-only rebind committed remotely but returned a different endpoint for '{peer_id}'; recipient trust retained for machine-authorized exact reconciliation"
                        ),
                    });
                }
                if bind.member_fence.incarnation() != rebind_authority.direct_member_incarnation {
                    return Err(MobError::ExternalMemberCleanupUncertain {
                        reason: format!(
                            "peer-only rebind for '{peer_id}' returned a different semantic incarnation"
                        ),
                    });
                }
                let persistence = self.binding_persistence.as_ref().ok_or_else(|| {
                    MobError::ExternalMemberCleanupUncertain {
                        reason: format!(
                            "peer-only rebind for '{peer_id}' returned an exact fence without a durable binding store"
                        ),
                    }
                })?;
                let current = persistence
                    .runtime_metadata
                    .list_external_binding_overlays(&persistence.mob_id)
                    .await?
                    .into_iter()
                    .find(|record| {
                        record.agent_identity.as_str()
                            == rebind_authority.direct_member_incarnation.agent_identity
                            && record.generation.get()
                                == rebind_authority.direct_member_incarnation.generation
                    })
                    .ok_or_else(|| MobError::ExternalMemberCleanupUncertain {
                        reason: format!(
                            "peer-only rebind for '{peer_id}' lost its durable direct-bind authority"
                        ),
                    })?;
                if !matches!(
                    current.status,
                    crate::store::ExternalBindingOverlayStatus::DirectBindPending
                        | crate::store::ExternalBindingOverlayStatus::DirectBindBound
                ) || current.direct_member_incarnation.as_ref()
                    != Some(&rebind_authority.direct_member_incarnation)
                    || !matches!(
                        current.normalized_member_ref.as_ref(),
                        Some(MemberRef::BackendPeer {
                            peer_id: stored_peer_id,
                            address: stored_address,
                            pubkey: stored_pubkey,
                            session_id: None,
                            ..
                        }) if stored_peer_id == peer_id
                            && super::bridge_protocol::canonicalize_bridge_address(stored_address)
                                == expected_address
                            && *stored_pubkey == pubkey
                    )
                {
                    return Err(MobError::ExternalMemberCleanupUncertain {
                        reason: format!(
                            "peer-only rebind for '{peer_id}' found non-matching durable direct-bind authority"
                        ),
                    });
                }
                let mut bound = current.clone();
                bound.status = crate::store::ExternalBindingOverlayStatus::DirectBindBound;
                bound.direct_member_fence = Some(bind.member_fence.clone());
                bound.updated_at = chrono::Utc::now();
                if !persistence
                    .runtime_metadata
                    .compare_and_set_external_direct_bind(&persistence.mob_id, &current, &bound)
                    .await?
                {
                    return Err(MobError::ExternalMemberCleanupUncertain {
                        reason: format!(
                            "peer-only rebind for '{peer_id}' was superseded before exact Bound persistence"
                        ),
                    });
                }
                return Ok(PeerOnlySupervisorAuthorization {
                    peer: expected_peer,
                    rebind_required: None,
                    direct_member_fence: Some(bind.member_fence),
                });
            }
            return Err(self
                .rollback_supervisor_recipient_trust(
                    peer,
                    install,
                    Self::bridge_rejection_error(rejection),
                )
                .await);
        }
        let _ack = match super::bridge_protocol::decode_bridge_ack(
            &command,
            value,
            "authorize supervisor response",
        ) {
            Ok(ack) => ack,
            Err(decode_error) => {
                return Err(self
                    .rollback_supervisor_recipient_trust(peer, install, decode_error)
                    .await);
            }
        };
        Ok(PeerOnlySupervisorAuthorization {
            peer: peer.clone(),
            rebind_required: None,
            direct_member_fence: None,
        })
    }

    /// Revalidate a peer that already has a durable DirectBindBound trust
    /// anchor without starting another trust mutation. The bridge transport
    /// owns its request timeout, so reaching the retirement deadline does not
    /// cancel an in-flight custom trust/store future or discard exact retry
    /// authority.
    async fn authorize_pretrusted_peer_before(
        &self,
        peer: &TrustedPeerDescriptor,
        deadline: Instant,
    ) -> Result<(), MobError> {
        let payload = self.bridge_supervisor_payload_for_recipient(peer).await?;
        let command = super::bridge_protocol::BridgeCommand::AuthorizeSupervisor(payload);
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(MobError::BridgeRequestTimedOut {
                request_envelope_id: "retirement-authorize-not-dispatched".to_string(),
                timeout_ms: 0,
            });
        }
        let value = self
            .supervisor_bridge
            .send_bridge_command(peer, &command, remaining.min(Duration::from_secs(10)))
            .await?;
        if let Some(rejection) = Self::bridge_rejection_reply(command.protocol_version(), &value) {
            return Err(Self::bridge_rejection_error(rejection));
        }
        let _ack = super::bridge_protocol::decode_bridge_ack(
            &command,
            value,
            "pretrusted retirement supervisor authorization",
        )?;
        Ok(())
    }

    async fn adopt_pretrusted_direct_member_before(
        &self,
        member_ref: &MemberRef,
        incarnation: super::bridge_protocol::BridgeDirectMemberIncarnation,
        deadline: Instant,
    ) -> Result<super::bridge_protocol::BridgeDirectMemberFence, MobError> {
        let MemberRef::BackendPeer {
            peer_id,
            address,
            bootstrap_token,
            pubkey,
            session_id: None,
            ..
        } = member_ref
        else {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "direct-member adoption requires a peer-only member".to_string(),
            });
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(MobError::BridgeRequestTimedOut {
                request_envelope_id: "retirement-bind-not-dispatched".to_string(),
                timeout_ms: 0,
            });
        }
        let peer = self.peer_only_spec(member_ref).await?;
        let (bind, _existing_trust) = self
            .bind_peer_only_member_with_trust(
                &peer,
                peer_id,
                address,
                bootstrap_token
                    .as_ref()
                    .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                incarnation.clone(),
                remaining.min(Duration::from_secs(10)),
                false,
            )
            .await?;
        self.persist_adopted_direct_member_fence(member_ref, &incarnation, &bind)
            .await
    }

    /// Fail-closed rollback for supervisor recipient trust installed ahead of an
    /// `AuthorizeSupervisor` send. The recipient was trusted only so the bridge
    /// request could be routed; if authorization did not terminate in a
    /// confirmed accept, trust newly installed by this attempt must not
    /// survive. Trust that pre-existed the attempt was established by an
    /// earlier confirmed terminality and is left in place. The authorization
    /// `original_error` is preserved; an untrust failure is folded into a typed
    /// `MobError` rather than silently dropped.
    async fn rollback_supervisor_recipient_trust(
        &self,
        peer: &TrustedPeerDescriptor,
        install: super::supervisor_bridge::RecipientTrustInstall,
        original_error: MobError,
    ) -> MobError {
        if install == super::supervisor_bridge::RecipientTrustInstall::NewlyInstalled
            && let Err(untrust_error) = self.supervisor_bridge.untrust_recipient(peer).await
        {
            return MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "supervisor authorization failed ({original_error}); additionally failed to roll back installed recipient trust: {untrust_error}"
                ),
            };
        }
        original_error
    }

    async fn pending_supervisor_rotation(
        &self,
    ) -> Result<
        Option<(
            crate::store::SupervisorAuthorityRecord,
            crate::store::SupervisorPendingRotationRecord,
        )>,
        MobError,
    > {
        let Some(persistence) = self.binding_persistence.as_ref() else {
            return Ok(None);
        };
        let Some(current) = persistence
            .runtime_metadata
            .load_supervisor_authority(&persistence.mob_id)
            .await?
        else {
            return Ok(None);
        };
        let Some(pending) = current.pending_rotation.clone() else {
            return Ok(None);
        };
        Ok(Some((current, pending)))
    }

    fn pending_supervisor_rotation_blocks_rebind(
        current: &crate::store::SupervisorAuthorityRecord,
        pending: &crate::store::SupervisorPendingRotationRecord,
        peer: &TrustedPeerDescriptor,
    ) -> MobError {
        let operation = pending.operation_id.map_or_else(
            || "legacy operation awaiting migration".to_string(),
            |operation_id| format!("operation {operation_id}"),
        );
        MobError::SupervisorRotationIncomplete {
            previous_epoch: current.epoch,
            attempted_epoch: pending.epoch,
            attempted_public_peer_id: pending.public_peer_id.clone(),
            rotated_peer_count: pending.accepted_peer_ids.len(),
            rollback_succeeded: false,
            pending_authority_recorded: true,
            rollback_error: None,
            reason: format!(
                "supervisor rotation {operation} remains pending; refusing to reauthorize old authority for peer '{}'",
                peer.peer_id
            ),
        }
    }

    async fn send_bridge_command_typed<R: super::bridge_protocol::FromBridgeReply>(
        &self,
        peer: &TrustedPeerDescriptor,
        command: &super::bridge_protocol::BridgeCommand,
        timeout: Duration,
    ) -> Result<R, MobError> {
        self.send_bridge_command_typed_with_trust_install(peer, command, timeout)
            .await
            .map(|(response, _)| response)
    }

    /// Typed bridge request for a peer whose recipient trust is already a
    /// durable retry anchor. This never installs or rolls back trust, which is
    /// essential for deadline-bounded retirement observation.
    async fn send_bridge_command_typed_pretrusted<R: super::bridge_protocol::FromBridgeReply>(
        &self,
        peer: &TrustedPeerDescriptor,
        command: &super::bridge_protocol::BridgeCommand,
        timeout: Duration,
    ) -> Result<R, MobError> {
        let value = self
            .supervisor_bridge
            .send_bridge_command(peer, command, timeout)
            .await?;
        if let Some(rejection) = Self::bridge_rejection_reply(command.protocol_version(), &value) {
            return Err(Self::bridge_rejection_error(rejection));
        }
        super::bridge_protocol::decode_bridge_payload(command, value, "pretrusted command")
    }

    async fn send_bridge_command_typed_with_trust_install<
        R: super::bridge_protocol::FromBridgeReply,
    >(
        &self,
        peer: &TrustedPeerDescriptor,
        command: &super::bridge_protocol::BridgeCommand,
        timeout: Duration,
    ) -> Result<(R, super::supervisor_bridge::RecipientTrustInstall), MobError> {
        // Trust is installed ahead of the routed send (comms admission).
        // Every non-confirmed outcome — send failure, terminal rejection,
        // decode failure — rolls trust newly installed by THIS call back
        // fail-closed, mirroring the actor's `ensure_supervisor_authorized`;
        // pre-existing confirmed trust is left in place. The MobMachine
        // `pending_recipient_trust` obligation for this window is owned by
        // the actor around external provisioning (the provisioner cannot
        // reach MobMachine authority).
        let install = self
            .supervisor_bridge
            .trust_recipient(peer)
            .await
            .map_err(Self::uncertain_recipient_trust_install)?;
        let value = match self
            .supervisor_bridge
            .send_bridge_command(peer, command, timeout)
            .await
        {
            Ok(value) => value,
            Err(send_error) => {
                return Err(self
                    .rollback_supervisor_recipient_trust(peer, install, send_error)
                    .await);
            }
        };
        if let Some(rejection) = Self::bridge_rejection_reply(command.protocol_version(), &value) {
            return Err(self
                .rollback_supervisor_recipient_trust(
                    peer,
                    install,
                    Self::bridge_rejection_error(rejection),
                )
                .await);
        }
        match super::bridge_protocol::decode_bridge_payload(command, value, "command") {
            Ok(payload) => Ok((payload, install)),
            Err(decode_error) => Err(self
                .rollback_supervisor_recipient_trust(peer, install, decode_error)
                .await),
        }
    }

    /// [`Self::send_bridge_command_typed`] variant surfacing the request
    /// envelope id (DEC-P6E-19) with the same trust install/rollback
    /// discipline.
    async fn send_bridge_command_typed_with_receipt<R: super::bridge_protocol::FromBridgeReply>(
        &self,
        peer: &TrustedPeerDescriptor,
        command: &super::bridge_protocol::BridgeCommand,
        timeout: Duration,
    ) -> Result<(R, uuid::Uuid), MobError> {
        let install = self
            .supervisor_bridge
            .trust_recipient(peer)
            .await
            .map_err(Self::uncertain_recipient_trust_install)?;
        let (value, envelope_id) = match self
            .supervisor_bridge
            .send_bridge_command_with_receipt(peer, command, timeout)
            .await
        {
            Ok(reply) => reply,
            Err(send_error) => {
                return Err(self
                    .rollback_supervisor_recipient_trust(peer, install, send_error)
                    .await);
            }
        };
        if let Some(rejection) = Self::bridge_rejection_reply(command.protocol_version(), &value) {
            return Err(self
                .rollback_supervisor_recipient_trust(
                    peer,
                    install,
                    Self::bridge_rejection_error(rejection),
                )
                .await);
        }
        match super::bridge_protocol::decode_bridge_payload(command, value, "command") {
            Ok(payload) => Ok((payload, envelope_id)),
            Err(decode_error) => Err(self
                .rollback_supervisor_recipient_trust(peer, install, decode_error)
                .await),
        }
    }

    async fn bind_peer_only_member(
        &self,
        peer: &TrustedPeerDescriptor,
        peer_id: &str,
        address: &str,
        bootstrap_token: Option<&str>,
        direct_member_incarnation: super::bridge_protocol::BridgeDirectMemberIncarnation,
    ) -> Result<
        (
            super::bridge_protocol::BridgeBindResponse,
            super::supervisor_bridge::RecipientTrustInstall,
        ),
        MobError,
    > {
        self.bind_peer_only_member_with_trust(
            peer,
            peer_id,
            address,
            bootstrap_token,
            direct_member_incarnation,
            Duration::from_mins(1),
            true,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn bind_peer_only_member_with_trust(
        &self,
        peer: &TrustedPeerDescriptor,
        peer_id: &str,
        address: &str,
        bootstrap_token: Option<&str>,
        direct_member_incarnation: super::bridge_protocol::BridgeDirectMemberIncarnation,
        timeout: Duration,
        install_recipient_trust: bool,
    ) -> Result<
        (
            super::bridge_protocol::BridgeBindResponse,
            super::supervisor_bridge::RecipientTrustInstall,
        ),
        MobError,
    > {
        let bootstrap_token = Self::bridge_bootstrap_token_from_binding(address, bootstrap_token)?;
        let authority = self.supervisor_bridge.authority().await;
        if authority.protocol_version < super::bridge_protocol::BridgeProtocolVersion::V5 {
            return Err(MobError::SupervisorProtocolUpgradeRequired {
                operation: "bind_member".to_string(),
                current: authority.protocol_version,
                required: super::bridge_protocol::BridgeProtocolVersion::V5,
            });
        }
        let sup_spec = self
            .supervisor_bridge
            .supervisor_spec_for_recipient(peer)
            .await?;
        let command = super::bridge_protocol::BridgeCommand::BindMember(
            super::bridge_protocol::BridgeBindPayload {
                supervisor: sup_spec.into(),
                epoch: authority.epoch,
                // Peer-only members negotiate no per-recipient protocol
                // version. BindMember's V5 shape remains valid under newer
                // supervisor authority and preserves compatibility with V5
                // peers.
                protocol_version: super::bridge_protocol::BridgeProtocolVersion::V5,
                expected_peer_id: peer_id.to_string(),
                expected_address: address.to_string(),
                bootstrap_token,
                member: direct_member_incarnation,
            },
        );
        // Initial Bind installs recipient trust before send. Retirement
        // refreshes use a previously confirmed DirectBindBound row, whose
        // recipient trust is retained as exact retry authority; those callers
        // deliberately skip this potentially mutating wait and never roll it
        // back on a bounded observation failure.
        let install = if install_recipient_trust {
            self.supervisor_bridge
                .trust_recipient(peer)
                .await
                .map_err(Self::uncertain_recipient_trust_install)?
        } else {
            super::supervisor_bridge::RecipientTrustInstall::AlreadyTrusted
        };
        let value = match self
            .supervisor_bridge
            .send_bridge_command_classified(peer, &command, timeout)
            .await
        {
            Ok(value) => value,
            Err(super::supervisor_bridge::BridgeRequestFailure::BeforeSend(error)) => {
                return Err(self
                    .rollback_supervisor_recipient_trust(peer, install, error)
                    .await);
            }
            Err(super::supervisor_bridge::BridgeRequestFailure::AfterSend(error)) => {
                // The receiver may have committed BindMember before its
                // terminal response was lost. Keep both recipient trust and
                // the caller's exact PeerId reservation available for cold
                // cleanup; rolling either back would falsely certify absence.
                return Err(MobError::ExternalMemberCleanupUncertain {
                    reason: format!(
                        "BindMember request was sent but no authenticated terminal response confirmed its outcome: {error}; recipient trust retained"
                    ),
                });
            }
        };
        if let Some(rejection) = Self::bridge_rejection_reply(command.protocol_version(), &value) {
            if matches!(
                rejection.typed_cause(),
                Some(
                    super::bridge_protocol::BridgeRejectionCause::BindAdmissionOutcomeUnknown
                        | super::bridge_protocol::BridgeRejectionCause::Internal
                        | super::bridge_protocol::BridgeRejectionCause::Unavailable
                )
            ) {
                return Err(MobError::ExternalMemberCleanupUncertain {
                    reason: format!(
                        "BindMember admission outcome is ambiguous after send: {}; exact pending authority and recipient trust retained",
                        rejection.reason()
                    ),
                });
            }
            // Only typed pre-admission causes certify that BindMember made no
            // mutation. Ambiguous process-owned outcomes above retain trust.
            return Err(self
                .rollback_supervisor_recipient_trust(
                    peer,
                    install,
                    Self::bridge_rejection_error(rejection),
                )
                .await);
        }
        match super::bridge_protocol::decode_bridge_payload::<
            super::bridge_protocol::BridgeBindResponse,
        >(&command, value, "BindMember command")
        {
            Ok(payload) => {
                // Capabilities choose the rotation observation path later.
                self.supervisor_bridge.record_peer_rotation_observe_hold(
                    &payload.peer_id,
                    payload.capabilities.rotation_observe_hold,
                );
                self.supervisor_bridge.record_peer_run_start_hold(
                    &payload.peer_id,
                    payload.capabilities.run_start_hold,
                );
                // Every bind delivers the mob's run-start posture (#1500), so
                // a peer that was unbound when a Stop held or a Resume
                // released gets it now, and a supervisor restart (which
                // restores the posture from the durable mob phase) loses
                // nothing. Both commands are idempotent on the host.
                if payload.capabilities.run_start_hold {
                    match self.supervisor_bridge.member_run_start_posture() {
                        super::supervisor_bridge::MemberRunStartPosture::Held => {
                            self.hold_run_starts_on_bound_peer(peer, &payload.peer_id, timeout)
                                .await;
                        }
                        super::supervisor_bridge::MemberRunStartPosture::Released => {
                            self.release_run_starts_on_bound_peer(peer, &payload.peer_id, timeout)
                                .await;
                        }
                    }
                }
                Ok((payload, install))
            }
            Err(error) => Err(MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "BindMember returned an unauthenticated or undecodable terminal response after send: {error}; recipient trust retained"
                ),
            }),
        }
    }

    async fn persist_adopted_direct_member_fence(
        &self,
        member_ref: &MemberRef,
        incarnation: &super::bridge_protocol::BridgeDirectMemberIncarnation,
        bind: &super::bridge_protocol::BridgeBindResponse,
    ) -> Result<super::bridge_protocol::BridgeDirectMemberFence, MobError> {
        let MemberRef::BackendPeer {
            peer_id,
            address,
            pubkey,
            session_id: None,
            ..
        } = member_ref
        else {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "direct-member adoption requires a peer-only member".to_string(),
            });
        };
        if bind.member_fence.incarnation() != *incarnation
            || bind.peer_id != *peer_id
            || super::bridge_protocol::canonicalize_bridge_address(&bind.address)
                != super::bridge_protocol::canonicalize_bridge_address(address)
        {
            return Err(MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "V5 direct-member adoption for '{}' returned authority outside the reserved incarnation/endpoint",
                    incarnation.agent_identity
                ),
            });
        }
        let persistence = self.binding_persistence.as_ref().ok_or_else(|| {
            MobError::ExternalMemberCleanupUncertain {
                reason: "V5 direct-member adoption has no durable binding store".to_string(),
            }
        })?;
        let current = persistence
            .runtime_metadata
            .list_external_binding_overlays(&persistence.mob_id)
            .await
            .map_err(|error| MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "V5 direct-member adoption committed remotely but durable authority could not be read: {error}"
                ),
            })?
            .into_iter()
            .find(|record| {
                record.agent_identity.as_str() == incarnation.agent_identity
                    && record.generation.get() == incarnation.generation
            })
            .ok_or_else(|| MobError::ExternalMemberCleanupUncertain {
                reason: "V5 direct-member adoption committed remotely without its Pending authority"
                    .to_string(),
            })?;
        if current.direct_member_incarnation.as_ref() != Some(incarnation) {
            return Err(MobError::ExternalMemberCleanupUncertain {
                reason: "V5 direct-member adoption found a conflicting durable incarnation"
                    .to_string(),
            });
        }
        if !matches!(
            current.status,
            crate::store::ExternalBindingOverlayStatus::DirectBindPending
                | crate::store::ExternalBindingOverlayStatus::DirectBindBound
        ) || (current.status == crate::store::ExternalBindingOverlayStatus::DirectBindPending
            && current.direct_member_fence.is_some())
        {
            return Err(MobError::ExternalMemberCleanupUncertain {
                reason: "V5 direct-member adoption found a superseded durable receipt".to_string(),
            });
        }
        let mut bound = current.clone();
        bound.status = crate::store::ExternalBindingOverlayStatus::DirectBindBound;
        bound.direct_member_fence = Some(bind.member_fence.clone());
        bound.updated_at = chrono::Utc::now();
        if !persistence
            .runtime_metadata
            .compare_and_set_external_direct_bind(&persistence.mob_id, &current, &bound)
            .await
            .map_err(|error| MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "V5 direct-member adoption committed remotely but Bound CAS failed: {error}"
                ),
            })?
        {
            return Err(MobError::ExternalMemberCleanupUncertain {
                reason: "V5 direct-member adoption Bound CAS observed a successor authority"
                    .to_string(),
            });
        }
        let _ = pubkey;
        Ok(bind.member_fence.clone())
    }

    #[allow(clippy::too_many_arguments)]
    async fn compensate_failed_external_member_after_bind(
        &self,
        peer: &TrustedPeerDescriptor,
        member_ref: &MemberRef,
        owner_bridge_session_id: &SessionId,
        peer_name: &str,
        operation_source: &OperationSource,
        operation_id: &OperationId,
        member_fence: &super::bridge_protocol::BridgeDirectMemberFence,
        trust_install: super::supervisor_bridge::RecipientTrustInstall,
        original_error: MobError,
    ) -> MobError {
        let retire_result = match self.bridge_supervisor_payload_for_recipient(peer).await {
            Ok(payload) => async {
                let command = super::bridge_protocol::BridgeCommand::RetireMember(
                    super::bridge_protocol::BridgeRetirePayload {
                        supervisor: payload.supervisor.clone(),
                        epoch: payload.epoch,
                        protocol_version: super::bridge_protocol::BridgeProtocolVersion::V5,
                        member_fence: member_fence.clone(),
                    },
                );
                let reply = self.send_bridge_command_typed::<super::bridge_protocol::BridgeRetireResponse>(
                    peer,
                    &command,
                    Duration::from_secs(10),
                )
                .await?;
                match reply.outcome {
                    super::bridge_protocol::BridgeRetireOutcome::Retired { .. } => Ok(()),
                    super::bridge_protocol::BridgeRetireOutcome::Stale { current, .. } => {
                        let refresh_presented = current.as_ref().is_none_or(|current| {
                            current.mob_id == member_fence.mob_id
                                && current.agent_identity == member_fence.agent_identity
                                && current.generation == member_fence.generation
                                && current.fence_token == member_fence.fence_token
                        });
                        if !refresh_presented {
                            Ok(())
                        } else {
                            let refreshed = self
                                .adopt_peer_only_direct_member(
                                    member_ref,
                                    member_fence.incarnation(),
                                )
                                .await?;
                            let retry = super::bridge_protocol::BridgeCommand::RetireMember(
                                super::bridge_protocol::BridgeRetirePayload {
                                    supervisor: payload.supervisor,
                                    epoch: payload.epoch,
                                    protocol_version:
                                        super::bridge_protocol::BridgeProtocolVersion::V5,
                                    member_fence: refreshed,
                                },
                            );
                            let retry = self
                                .send_bridge_command_typed::<
                                    super::bridge_protocol::BridgeRetireResponse,
                                >(peer, &retry, Duration::from_secs(10))
                                .await?;
                            if matches!(
                                retry.outcome,
                                super::bridge_protocol::BridgeRetireOutcome::Retired { .. }
                            ) {
                                Ok(())
                            } else {
                                Err(MobError::ExternalMemberCleanupUncertain {
                                    reason: format!(
                                        "compensating retirement for operation '{operation_id}' remained stale after exact rebind"
                                    ),
                                })
                            }
                        }
                    }
                }
            }
            .await,
            Err(error) => Err(error),
        };
        if let Err(error) = retire_result {
            // BindMember may have committed remotely. The exact operation and
            // PeerId binding are the quarantine authority until RetireMember
            // is confirmed; trust stays installed so cleanup can be retried.
            return MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "external member provisioning failed after BindMember ({original_error}); compensating RetireMember was not confirmed: {error}; exact operation '{operation_id}' and PeerId reservation retained"
                ),
            };
        }

        // Cleanup ordering is deliberate: a residual trusted peer must not be
        // allowed to reuse this PeerId after the exact reservation is cleared.
        // Therefore confirmed remote retirement is followed by confirmed
        // rollback of trust newly installed by this attempt, and only then by
        // exact local operation terminalization/binding removal.
        if trust_install == super::supervisor_bridge::RecipientTrustInstall::NewlyInstalled
            && let Err(error) = self.supervisor_bridge.untrust_recipient(peer).await
        {
            return MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "external member provisioning failed after BindMember ({original_error}); remote RetireMember confirmed but recipient trust cleanup failed: {error}; exact operation '{operation_id}' and PeerId reservation retained"
                ),
            };
        }

        if let Err(error) = self
            .session
            .ops_adapter
            .abort_generic_member_provision_exact(
                member_ref,
                owner_bridge_session_id,
                peer_name,
                operation_source,
                operation_id,
                "external provisioning failed after BindMember",
            )
        {
            return MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "external member provisioning failed after BindMember ({original_error}); remote retirement and recipient trust cleanup confirmed but exact operation cleanup failed: {error}; PeerId reservation retained"
                ),
            };
        }
        let persistence = match self.binding_persistence.as_ref() {
            Some(persistence) => persistence,
            None => {
                return MobError::ExternalMemberCleanupUncertain {
                    reason: format!(
                        "external member provisioning failed after BindMember ({original_error}); remote retirement and local cleanup confirmed but exact durable fence cleanup has no binding store"
                    ),
                };
            }
        };
        let expected = match persistence
            .runtime_metadata
            .list_external_binding_overlays(&persistence.mob_id)
            .await
        {
            Ok(records) => records.into_iter().find(|record| {
                record.direct_member_incarnation.as_ref() == Some(&member_fence.incarnation())
                    && record.status == crate::store::ExternalBindingOverlayStatus::DirectBindBound
            }),
            Err(error) => {
                return MobError::ExternalMemberCleanupUncertain {
                    reason: format!(
                        "external member provisioning failed after BindMember ({original_error}); cleanup confirmed but durable exact fence could not be reobserved: {error}"
                    ),
                };
            }
        };
        let Some(expected) = expected else {
            return MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "external member provisioning failed after BindMember ({original_error}); cleanup confirmed but exact Bound authority was absent or superseded"
                ),
            };
        };
        match persistence
            .runtime_metadata
            .compare_and_delete_external_direct_bind(&persistence.mob_id, &expected)
            .await
        {
            Ok(true) => {}
            Ok(false) => {
                return MobError::ExternalMemberCleanupUncertain {
                    reason: format!(
                        "external member provisioning failed after BindMember ({original_error}); delayed cleanup retained a newer durable direct-member fence"
                    ),
                };
            }
            Err(error) => {
                return MobError::ExternalMemberCleanupUncertain {
                    reason: format!(
                        "external member provisioning failed after BindMember ({original_error}); exact durable fence cleanup failed: {error}"
                    ),
                };
            }
        }
        original_error
    }

    async fn external_member_ref(
        &self,
        _create_session: CreateSessionRequest,
        owner_bridge_session_id: SessionId,
        ops_registry: Arc<dyn OpsLifecycleRegistry>,
        target: ExternalBindingTarget,
    ) -> Result<MemberSpawnReceipt, MobError> {
        let ExternalBindingTarget {
            peer_name,
            peer_id: real_peer_id,
            address: real_address,
            bootstrap_token,
            pubkey,
            direct_member_incarnation,
        } = target;
        let effective_bootstrap_token = Self::bridge_bootstrap_token_from_binding(
            &real_address,
            bootstrap_token
                .as_ref()
                .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
        )?;
        if peer_name.parse::<meerkat_core::MemberCommsName>().is_err() {
            return Err(MobError::WiringError(format!(
                "invalid external peer name '{peer_name}': expected '<mob>/<profile>/<meerkat>' using identifier-safe segments"
            )));
        }
        tracing::debug!(
            peer_name = %peer_name,
            "MultiBackendProvisioner::external_member_ref start"
        );
        let _external = self
            .external
            .as_ref()
            .ok_or_else(|| MobError::WiringError("external backend is not configured".into()))?;
        tracing::debug!(
            peer_id = %real_peer_id,
            address = %real_address,
            "MultiBackendProvisioner::external_member_ref success (real identity)"
        );
        let canonical_requested_address =
            super::bridge_protocol::canonicalize_bridge_address(&real_address);
        let peer = Self::validated_external_peer_spec(
            &peer_name,
            &real_peer_id,
            &canonical_requested_address,
            pubkey,
        )?;
        let operation_source = OperationSource::backend_peer(peer.peer_id, peer.address.clone());
        let bind_bootstrap_token = effective_bootstrap_token.clone();
        let member_ref = MemberRef::BackendPeer {
            peer_id: peer.peer_id.to_string(),
            address: peer.address.to_string(),
            pubkey,
            bootstrap_token: Some(effective_bootstrap_token),
            session_id: None,
        };
        // Reserve the canonical PeerId/endpoint in the local operation adapter
        // before BindMember installs trust or remote supervisor authority.
        // Collision denial is therefore certified no-side-effect.
        let operation_id = self.session.ops_adapter.reserve_generic_member_provision(
            &member_ref,
            owner_bridge_session_id.clone(),
            Arc::clone(&ops_registry),
            peer_name.clone(),
            operation_source.clone(),
        )?;
        let (bind_response, trust_install) = match self
            .bind_peer_only_member(
                &peer,
                &real_peer_id,
                &canonical_requested_address,
                Some(bind_bootstrap_token.as_str()),
                direct_member_incarnation.clone(),
            )
            .await
        {
            Ok(response) => response,
            Err(error) if error.external_member_cleanup_is_uncertain() => {
                // The BindMember request crossed the send boundary (or its
                // trust rollback itself became uncertain). The exact generic
                // operation is the durable PeerId quarantine authority and
                // must survive for cold cleanup/reconciliation.
                return Err(error);
            }
            Err(error) => {
                if let Err(cleanup_error) = self
                    .session
                    .ops_adapter
                    .abort_generic_member_provision_exact(
                        &member_ref,
                        &owner_bridge_session_id,
                        &peer_name,
                        &operation_source,
                        &operation_id,
                        "BindMember was not confirmed",
                    )
                {
                    let reason = format!(
                        "external BindMember failed ({error}); additionally failed to abort exact pre-side-effect PeerId reservation: {cleanup_error}"
                    );
                    return Err(MobError::ExternalMemberCleanupUncertain { reason });
                }
                return Err(error);
            }
        };
        let canonical_address =
            super::bridge_protocol::canonicalize_bridge_address(&bind_response.address);
        let validated_bind_response = match Self::validated_external_peer_spec(
            &peer_name,
            &bind_response.peer_id,
            &canonical_address,
            pubkey,
        ) {
            Ok(validated) => validated,
            Err(error) => {
                return Err(self
                    .compensate_failed_external_member_after_bind(
                        &peer,
                        &member_ref,
                        &owner_bridge_session_id,
                        &peer_name,
                        &operation_source,
                        &operation_id,
                        &bind_response.member_fence,
                        trust_install,
                        error,
                    )
                    .await);
            }
        };
        if validated_bind_response.peer_id != peer.peer_id
            || validated_bind_response.address != peer.address
        {
            let error = MobError::WiringError(format!(
                "external BindMember response for '{peer_name}' changed the reserved PeerId/address tuple"
            ));
            return Err(self
                .compensate_failed_external_member_after_bind(
                    &peer,
                    &member_ref,
                    &owner_bridge_session_id,
                    &peer_name,
                    &operation_source,
                    &operation_id,
                    &bind_response.member_fence,
                    trust_install,
                    error,
                )
                .await);
        }
        if bind_response.member_fence.incarnation() != direct_member_incarnation {
            let error = MobError::WiringError(format!(
                "external BindMember response for '{peer_name}' changed the durably reserved Mob incarnation"
            ));
            return Err(self
                .compensate_failed_external_member_after_bind(
                    &peer,
                    &member_ref,
                    &owner_bridge_session_id,
                    &peer_name,
                    &operation_source,
                    &operation_id,
                    &bind_response.member_fence,
                    trust_install,
                    error,
                )
                .await);
        }
        let persistence = self.binding_persistence.as_ref().ok_or_else(|| {
            MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "BindMember for '{peer_name}' returned an exact runtime fence but no durable Mob binding store is configured"
                ),
            }
        })?;
        let current = persistence
            .runtime_metadata
            .list_external_binding_overlays(&persistence.mob_id)
            .await
            .map_err(|error| MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "BindMember for '{peer_name}' committed remotely but its pending durable authority could not be read: {error}"
                ),
            })?
            .into_iter()
            .find(|record| {
                record.agent_identity.as_str() == direct_member_incarnation.agent_identity
                    && record.generation.get() == direct_member_incarnation.generation
            })
            .ok_or_else(|| MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "BindMember for '{peer_name}' committed remotely but its pending durable authority is absent"
                ),
            })?;
        if current.direct_member_incarnation.as_ref() != Some(&direct_member_incarnation) {
            return Err(MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "BindMember for '{peer_name}' committed remotely but its durable semantic authority changed before fence persistence"
                ),
            });
        }
        if !matches!(
            current.status,
            crate::store::ExternalBindingOverlayStatus::DirectBindPending
                | crate::store::ExternalBindingOverlayStatus::DirectBindBound
        ) || (current.status == crate::store::ExternalBindingOverlayStatus::DirectBindPending
            && current.direct_member_fence.is_some())
        {
            return Err(MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "BindMember for '{peer_name}' committed remotely but its exact durable authority is neither the expected pending row nor an identical bound replay"
                ),
            });
        }
        let mut bound = current.clone();
        bound.status = crate::store::ExternalBindingOverlayStatus::DirectBindBound;
        bound.direct_member_fence = Some(bind_response.member_fence.clone());
        bound.updated_at = chrono::Utc::now();
        let persisted = persistence
            .runtime_metadata
            .compare_and_set_external_direct_bind(&persistence.mob_id, &current, &bound)
            .await
            .map_err(|error| MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "BindMember for '{peer_name}' committed remotely but its exact fence could not be persisted: {error}"
                ),
            })?;
        if !persisted {
            return Err(MobError::ExternalMemberCleanupUncertain {
                reason: format!(
                    "BindMember for '{peer_name}' committed remotely but its pending durable authority was superseded before exact fence persistence"
                ),
            });
        }
        if let Err(error) = self
            .session
            .ops_adapter
            .complete_generic_member_provision_exact(
                &member_ref,
                &owner_bridge_session_id,
                &peer_name,
                &operation_source,
                &operation_id,
            )
        {
            return Err(self
                .compensate_failed_external_member_after_bind(
                    &peer,
                    &member_ref,
                    &owner_bridge_session_id,
                    &peer_name,
                    &operation_source,
                    &operation_id,
                    &bind_response.member_fence,
                    trust_install,
                    error,
                )
                .await);
        }
        Ok(MemberSpawnReceipt {
            member_ref,
            direct_member_fence: Some(bind_response.member_fence),
            operation_id,
            session_origin: ProvisionSessionOrigin::Fresh,
            rollback_authority: None,
            materialized_ack: None,
            failed_restore_peer_ids: Vec::new(),
            adopted_first_turn: None,
        })
    }
}

#[cfg(feature = "runtime-adapter")]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl MobProvisioner for MultiBackendProvisioner {
    fn composition_signal_dispatcher(
        &self,
    ) -> Option<meerkat_runtime::meerkat_machine::MeerkatCompositionSignalDispatcher> {
        self.session.composition_signal_dispatcher.clone()
    }
    fn member_session_authorities(
        &self,
    ) -> Option<Arc<super::member_session_authority::MemberSessionAuthorities>> {
        Some(Arc::clone(&self.session.member_session_authorities))
    }
    async fn record_reload_publication(
        &self,
        member_ref: &MemberRef,
        successor: &meerkat_runtime::RuntimeSessionRegistrationWitness,
        publication: ResumedMemberRollbackAuthority,
    ) -> Result<(), MobError> {
        self.session
            .record_reload_publication(member_ref, successor, publication)
            .await
    }

    async fn finish_reload_restoration(
        &self,
        member_ref: &MemberRef,
        successor: &meerkat_runtime::RuntimeSessionRegistrationWitness,
    ) -> Result<(), MobError> {
        self.session
            .finish_reload_restoration(member_ref, successor)
            .await
    }

    async fn provision_member_from_reload_claim(
        &self,
        req: ProvisionMemberRequest,
        prepared: PreparedSessionMaterialization,
    ) -> Result<MemberSpawnReceipt, MobError> {
        self.session
            .provision_member_from_reload_claim(req, prepared)
            .await
    }

    fn supports_member_turn_llm_reconfigure(&self, member_ref: &MemberRef) -> bool {
        match member_ref {
            MemberRef::Session { .. } => self
                .session
                .supports_member_turn_llm_reconfigure(member_ref),
            MemberRef::BackendPeer { .. } => false,
        }
    }

    /// Route the settled provisioning seam to the owner that can prove
    /// settlement. Session-bound provisioning delegates to the session backend
    /// (which certifies its own owner tasks). Peer-only provisioning has no
    /// local materialization owner, so its typed
    /// [`MobError::ExternalMemberCleanupUncertain`] is projected onto
    /// `RetainedUncertain` and every other failure stays `Unproven` — never a
    /// fabricated "no effects".
    async fn provision_member_settled(
        &self,
        mut req: ProvisionMemberRequest,
    ) -> Result<MemberSpawnReceipt, ProvisionAttemptFailure> {
        if matches!(req.binding, RuntimeBinding::Session) {
            req.direct_member_incarnation = None;
            return self.session.provision_member_settled(req).await;
        }
        self.provision_member(req)
            .await
            .map_err(classify_external_provision_failure)
    }

    /// Retained custody is only ever issued by the session backend's local
    /// materialization owner, so route it back there. Peer-only member refs
    /// have no such owner and are refused explicitly.
    async fn retry_retained_provision_cleanup(
        &self,
        retained: RetainedProvisionEffects,
        rollback_origin: RollbackOrigin,
    ) -> Result<(), RetainedProvisionCleanupFailure> {
        match retained.member_ref() {
            MemberRef::Session { .. } => {
                self.session
                    .retry_retained_provision_cleanup(retained, rollback_origin)
                    .await
            }
            MemberRef::BackendPeer { .. } => Err(RetainedProvisionCleanupFailure::unsupported(
                retained,
                "peer-only members have no local materialization owner; their compensation belongs to the external release path",
            )),
        }
    }

    #[cfg(feature = "runtime-adapter")]
    async fn provision_member_held(
        &self,
        mut req: ProvisionMemberRequest,
    ) -> Result<HeldMemberProvision, MobError> {
        if !matches!(req.binding, RuntimeBinding::Session) {
            return Err(MobError::HeldProvisionUnsupported {
                reason: "only a session-bound member can be held before its publication".into(),
            });
        }
        req.direct_member_incarnation = None;
        self.session.provision_member_held(req).await
    }

    async fn provision_member(
        &self,
        mut req: ProvisionMemberRequest,
    ) -> Result<MemberSpawnReceipt, MobError> {
        match req.binding {
            RuntimeBinding::Session => {
                // Built in its own boxed frame: the request and the session
                // backend's saga are large at opt-level 0 (#1462).
                meerkat_runtime::stack_relief::box_in_own_frame(|| {
                    self.session.provision_member(ProvisionMemberRequest {
                        create_session: req.create_session,
                        authorized_resume: req.authorized_resume,
                        session_origin: req.session_origin,
                        binding: RuntimeBinding::Session,
                        peer_name: req.peer_name,
                        owner_bridge_session_id: req.owner_bridge_session_id,
                        ops_registry: req.ops_registry,
                        generated_self_owned_operation_owner: req
                            .generated_self_owned_operation_owner,
                        runtime_revival_intent: req.runtime_revival_intent,
                        direct_member_incarnation: None,
                        held_bound: req.held_bound,
                        continuity_intent: req.continuity_intent,
                    })
                })
                .await
            }
            RuntimeBinding::External {
                peer_id,
                address,
                bootstrap_token,
                pubkey,
            } => {
                let direct_member_incarnation =
                    req.direct_member_incarnation.take().ok_or_else(|| {
                        MobError::UnsupportedForMode {
                        mode: crate::MobRuntimeMode::TurnDriven,
                        reason:
                            "peer-only V5 provisioning requires a durably reserved Mob incarnation"
                                .to_string(),
                    }
                    })?;
                let (owner_bridge_session_id, ops_registry) =
                    match (req.owner_bridge_session_id.take(), req.ops_registry.take()) {
                        (Some(owner_bridge_session_id), Some(ops_registry)) => {
                            (owner_bridge_session_id, ops_registry)
                        }
                        (None, None) => {
                            return Err(MobError::Internal(
                            "external peer-only member operation requires generated owner binding"
                                .into(),
                        ));
                        }
                        _ => {
                            return Err(MobError::Internal(
                                "mob provisioner received partial ops owner binding".into(),
                            ));
                        }
                    };
                self.external_member_ref(
                    req.create_session,
                    owner_bridge_session_id,
                    ops_registry,
                    ExternalBindingTarget {
                        peer_name: req.peer_name,
                        peer_id,
                        address,
                        bootstrap_token,
                        pubkey,
                        direct_member_incarnation,
                    },
                )
                .await
            }
            RuntimeBinding::HostMaterialized { host } => Err(MobError::Internal(format!(
                "host-materialized members are materialized via the bridge (host '{}'), never provisioned locally",
                host.as_str()
            ))),
        }
    }

    async fn materialize_member(
        &self,
        req: MaterializeMemberRequest,
    ) -> Result<MaterializedSpawnReceipt, MobError> {
        let MaterializeMemberRequest {
            host_peer,
            payload,
            peer_name,
            owner_bridge_session_id,
            ops_registry,
            provision_operation_id,
            operation_anchor,
            timeout,
        } = req;
        if peer_name.parse::<meerkat_core::MemberCommsName>().is_err() {
            return Err(MobError::WiringError(format!(
                "invalid member peer name '{peer_name}': expected '<mob>/<profile>/<meerkat>' using identifier-safe segments"
            )));
        }
        let host_peer_id = host_peer.peer_id.to_string();
        let supervisor_peer_id = payload.supervisor.peer_id.clone();
        let resume_launch = matches!(
            payload.launch,
            super::bridge_protocol::MaterializeLaunchMode::Resume { .. }
        );
        let report_adopted_first_turn = payload.report_adopted_first_turn;
        let command = super::bridge_protocol::BridgeCommand::MaterializeMember(payload);
        // ADJ-4: exactly ONE resend of the byte-identical command at the
        // same idempotency tuple, only on send-timeout / wire `Unavailable`
        // (host-side Replay admission makes the resend safe by
        // construction). Every other cause is terminal.
        let ack: super::bridge_protocol::BridgeMaterializedResponse = match self
            .send_bridge_command_typed(&host_peer, &command, timeout)
            .await
        {
            Ok(ack) => ack,
            Err(error) if idempotent_bridge_resend_class(&error) => {
                tracing::warn!(
                    peer_name = %peer_name,
                    error = %error,
                    "MaterializeMember send failed transient; resending once at the same tuple"
                );
                self.send_bridge_command_typed(&host_peer, &command, timeout)
                    .await?
            }
            Err(error) => return Err(error),
        };

        // Transport-integrity validation (fail closed, before any ops
        // write): canonical address, pubkey decode + peer-id derivation,
        // non-empty session id. Digest/engine echoes are machine guards.
        validate_materialized_member_principal_disjointness(
            &peer_name,
            &ack.member_peer_id,
            &host_peer_id,
            &supervisor_peer_id,
        )?;
        // A spawn's ack must answer the launch it sent. A revival re-sends a
        // committed member's tuple as a Resume and takes the recorded ack,
        // whatever launch built it, so it is not checked here.
        if matches!(operation_anchor, PlacedProvisionOperationAnchor::NewPending) {
            validate_materialized_launch_ack(
                &peer_name,
                resume_launch,
                report_adopted_first_turn,
                &ack,
            )?;
        }
        let canonical_address =
            super::bridge_protocol::canonicalize_bridge_address(&ack.advertised_address);
        let member_pubkey = decode_ack_member_pubkey(&ack.member_pubkey)?;
        let member_peer = TrustedPeerDescriptor::unsigned_with_pubkey(
            peer_name.clone(),
            ack.member_peer_id.clone(),
            member_pubkey,
            canonical_address.clone(),
        )
        .map_err(|error| {
            MobError::WiringError(format!(
                "materialize ack for '{peer_name}' does not form a canonical member peer descriptor: {error}"
            ))
        })?;
        let session_id = SessionId::parse(&ack.session_id).map_err(|error| {
            MobError::WiringError(format!(
                "materialize ack for '{peer_name}' carries an invalid session id '{}': {error}",
                ack.session_id
            ))
        })?;

        // DEC-P3-6: the shell ref carries PEER facts only; the remote
        // session binding is machine truth (`member_session_bindings` via
        // the remote commit) — session_id: None keeps every local-session
        // inference honest.
        let member_ref = MemberRef::BackendPeer {
            peer_id: ack.member_peer_id.clone(),
            address: canonical_address,
            pubkey: member_pubkey,
            bootstrap_token: None,
            session_id: None,
        };
        let operation_source =
            OperationSource::backend_peer(member_peer.peer_id, member_peer.address.clone());
        self.session
            .ops_adapter
            .bind_member_registry_for_exact_operation(
                &member_ref,
                owner_bridge_session_id.clone(),
                ops_registry,
                peer_name.clone(),
                operation_source,
                provision_operation_id.clone(),
            )?;
        let operation_id = match operation_anchor {
            PlacedProvisionOperationAnchor::NewPending => {
                self.session
                    .ops_adapter
                    .mark_member_provisioned_for_member_exact(
                        &member_ref,
                        &peer_name,
                        &provision_operation_id,
                    )
                    .await?
            }
            PlacedProvisionOperationAnchor::ExistingCommitted => {
                self.session
                    .ops_adapter
                    .verify_running_placed_member_operation_exact(
                        &member_ref,
                        &owner_bridge_session_id,
                        &peer_name,
                        &provision_operation_id,
                    )
                    .await?;
                provision_operation_id.clone()
            }
        };
        Ok(MaterializedSpawnReceipt {
            receipt: MemberSpawnReceipt {
                member_ref,
                direct_member_fence: None,
                operation_id,
                session_origin: ProvisionSessionOrigin::Fresh,
                rollback_authority: None,
                materialized_ack: Some(Box::new(MaterializedMemberAck {
                    member_peer,
                    session_id,
                    spec_digest_echo: ack.spec_digest.clone(),
                    engine_version: ack.engine_version.clone(),
                    launch_outcome: ack.launch_outcome,
                    resolved_auth_binding: ack.resolved_auth_binding.clone().map(|wire| {
                        meerkat_core::AuthBindingRef {
                            realm: wire.realm,
                            binding: wire.binding,
                            profile: wire.profile,
                            origin: Default::default(),
                        }
                    }),
                    adopted_first_turn: ack.adopted_first_turn,
                })),
                failed_restore_peer_ids: Vec::new(),
                adopted_first_turn: None,
            },
        })
    }

    async fn release_host_member(
        &self,
        request: HostMemberReleaseRequest,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError> {
        let HostMemberReleaseRequest {
            mob_id,
            agent_identity,
            generation,
            fence_token,
            supervisor_authority,
            supervisor,
            binding_generation,
            host,
        } = request;
        let retirement_member_id = agent_identity.clone();
        let command = super::bridge_protocol::BridgeCommand::ReleaseMember(
            super::bridge_protocol::BridgeReleasePayload {
                supervisor,
                epoch: supervisor_authority.epoch,
                binding_generation,
                // Keep the detached release on the exact immutable supervisor
                // authority snapshot used to sign and send it.
                protocol_version: supervisor_authority.protocol_version,
                mob_id: mob_id.to_string(),
                agent_identity,
                generation,
                fence_token,
            },
        );
        let value = self
            .supervisor_bridge
            .send_bridge_command_as_authority(
                &supervisor_authority,
                &host,
                &command,
                HOST_RELEASE_TIMEOUT,
            )
            .await?;
        if let Some(rejection) = Self::bridge_rejection_reply(command.protocol_version(), &value) {
            if let Some(
                super::bridge_protocol::BridgeRejectionCause::RuntimeRetirementInProgress { stage },
            ) = rejection.typed_cause()
            {
                return Err(MobError::MemberRetirementInProgress {
                    member_id: AgentIdentity::from(retirement_member_id.as_str()),
                    stage,
                });
            }
            return Err(Self::bridge_rejection_error(rejection));
        }
        let released: super::bridge_protocol::BridgeMemberReleasedResponse =
            super::bridge_protocol::decode_bridge_payload(
                &command,
                value,
                "ReleaseMember command",
            )?;
        Ok(super::bridge_protocol::member_session_disposal_from_wire(
            &released.disposal,
        ))
    }

    async fn abort_placed_provision_operation(
        &self,
        operation_owner_session_id: &SessionId,
        provision_operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        let runtime_adapter = self.session.runtime_adapter.as_ref().ok_or_else(|| {
            MobError::Internal(
                "placed provision operation cleanup requires MeerkatMachine runtime authority"
                    .to_string(),
            )
        })?;
        let bindings = runtime_adapter
            .prepare_local_session_bindings(operation_owner_session_id.clone())
            .await
            .map_err(|error| {
                MobError::Internal(format!(
                    "failed to resolve placed operation-owner session '{operation_owner_session_id}': {error}"
                ))
            })?;
        if bindings.session_id() != operation_owner_session_id
            || !meerkat_runtime::session_runtime_bindings_have_machine_authority(&bindings)
        {
            return Err(MobError::Internal(format!(
                "placed operation-owner bindings did not match machine-authorized session '{operation_owner_session_id}'"
            )));
        }
        super::ops_adapter::MobOpsAdapter::abort_placed_provision_operation_exact(
            bindings.ops_lifecycle().as_ref(),
            operation_owner_session_id,
            provision_operation_id,
            display_name,
            Some("placed materialization did not commit".to_string()),
        )?;
        self.session.ops_adapter.clear_placed_member_binding_exact(
            operation_owner_session_id,
            provision_operation_id,
            display_name,
        )
    }

    async fn ensure_committed_placed_provision_operation(
        &self,
        operation_owner_session_id: &SessionId,
        provision_operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        let runtime_adapter = self.session.runtime_adapter.as_ref().ok_or_else(|| {
            MobError::Internal(
                "committed placed operation validation requires MeerkatMachine runtime authority"
                    .to_string(),
            )
        })?;
        let bindings = runtime_adapter
            .prepare_local_session_bindings(operation_owner_session_id.clone())
            .await
            .map_err(|error| {
                MobError::Internal(format!(
                    "failed to resolve committed placed operation-owner session '{operation_owner_session_id}': {error}"
                ))
            })?;
        if bindings.session_id() != operation_owner_session_id
            || !meerkat_runtime::session_runtime_bindings_have_machine_authority(&bindings)
        {
            return Err(MobError::Internal(format!(
                "committed placed operation-owner bindings did not match machine-authorized session '{operation_owner_session_id}'"
            )));
        }
        super::ops_adapter::MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            bindings.ops_lifecycle().as_ref(),
            operation_owner_session_id,
            provision_operation_id,
            display_name,
        )
    }

    async fn clear_placed_member_binding_exact(
        &self,
        operation_owner_session_id: &SessionId,
        provision_operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        self.session.ops_adapter.clear_placed_member_binding_exact(
            operation_owner_session_id,
            provision_operation_id,
            display_name,
        )
    }

    async fn retire_committed_placed_provision_operation(
        &self,
        operation_owner_session_id: &SessionId,
        provision_operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        let runtime_adapter = self.session.runtime_adapter.as_ref().ok_or_else(|| {
            MobError::Internal(
                "committed placed operation retirement requires MeerkatMachine runtime authority"
                    .to_string(),
            )
        })?;
        let bindings = runtime_adapter
            .prepare_local_session_bindings(operation_owner_session_id.clone())
            .await
            .map_err(|error| {
                MobError::Internal(format!(
                    "failed to resolve retiring placed operation-owner session '{operation_owner_session_id}': {error}"
                ))
            })?;
        if bindings.session_id() != operation_owner_session_id
            || !meerkat_runtime::session_runtime_bindings_have_machine_authority(&bindings)
        {
            return Err(MobError::Internal(format!(
                "retiring placed operation-owner bindings did not match machine-authorized session '{operation_owner_session_id}'"
            )));
        }
        super::ops_adapter::MobOpsAdapter::retire_committed_placed_provision_operation_exact(
            bindings.ops_lifecycle().as_ref(),
            operation_owner_session_id,
            provision_operation_id,
            display_name,
        )?;
        self.session.ops_adapter.clear_placed_member_binding_exact(
            operation_owner_session_id,
            provision_operation_id,
            display_name,
        )
    }

    async fn abort_member_provision(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        reason: &str,
    ) -> Result<(), MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                session_id: None, ..
            } => {
                self.session
                    .ops_adapter
                    .abort_member_provision_for_member(
                        member_ref,
                        operation_id,
                        Some(reason.to_string()),
                    )
                    .await
            }
            _ => {
                self.session
                    .abort_member_provision(member_ref, operation_id, reason)
                    .await
            }
        }
    }

    async fn capture_resumed_member_rollback_authority(
        &self,
        member_ref: &MemberRef,
    ) -> Result<ResumedMemberRollbackAuthority, MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                session_id: None, ..
            } => Err(MobError::Internal(
                "peer-only provision cannot carry resumed session rollback authority".into(),
            )),
            _ => {
                self.session
                    .capture_resumed_member_rollback_authority(member_ref)
                    .await
            }
        }
    }

    async fn restore_resumed_member(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        original_origin: ProvisionSessionOrigin,
        rollback_authority: &ResumedMemberRollbackAuthority,
        rollback_origin: RollbackOrigin,
    ) -> Result<(), MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                session_id: None, ..
            } => Err(MobError::Internal(
                "peer-only provision cannot be classified as a resumed durable session".into(),
            )),
            _ => {
                self.session
                    .restore_resumed_member(
                        member_ref,
                        operation_id,
                        original_origin,
                        rollback_authority,
                        rollback_origin,
                    )
                    .await
            }
        }
    }

    async fn retire_member(
        &self,
        member_ref: &MemberRef,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError> {
        tracing::debug!(
            member_ref = ?member_ref,
            "CompositeProvisioner::retire_member start"
        );
        match member_ref {
            MemberRef::BackendPeer {
                peer_id,
                address,
                pubkey,
                bootstrap_token,
                session_id: None,
                ..
            } => {
                let mut binding = self.direct_member_binding_for_ref(member_ref, None).await?;
                let peer = self.peer_only_spec(member_ref).await?;
                // The authorization and both bridge sends are built in their
                // own frames: at opt-level 0 each awaited future reserved
                // twice its size in this poll frame, beneath every retirement.
                let authorization = meerkat_runtime::stack_relief::box_in_own_frame(|| {
                    self.ensure_supervisor_authorized(
                        &peer,
                        Some((
                            peer_id.as_str(),
                            address.as_str(),
                            bootstrap_token
                                .as_ref()
                                .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                            *pubkey,
                        )),
                        None,
                    )
                })
                .await?;
                if let Some(observation) = authorization.rebind_required {
                    // No MobMachine authority is reachable on the retire path,
                    // so any rejection is bubbled up uniformly. The recoverable-
                    // vs-fatal verdict is MobMachine-owned and not re-derived
                    // here; the raw rejection cause is surfaced as-is.
                    return Err(MobError::BridgeCommandRejected {
                        cause: observation.rejection_cause,
                        reason: "peer-only retire was rejected by the remote member".to_string(),
                    });
                }
                let peer = authorization.peer;
                let payload = self.bridge_supervisor_payload_for_recipient(&peer).await?;
                let member_fence = binding.direct_member_fence.clone().ok_or_else(|| {
                    MobError::ExternalMemberCleanupUncertain {
                        reason: "bound direct-member authority lost its exact runtime fence"
                            .to_string(),
                    }
                })?;
                let presented_fence = member_fence.clone();
                let command = super::bridge_protocol::BridgeCommand::RetireMember(
                    super::bridge_protocol::BridgeRetirePayload {
                        supervisor: payload.supervisor.clone(),
                        epoch: payload.epoch,
                        protocol_version: super::bridge_protocol::BridgeProtocolVersion::V5,
                        member_fence,
                    },
                );
                let retire: super::bridge_protocol::BridgeRetireResponse =
                    meerkat_runtime::stack_relief::box_in_own_frame(|| {
                        self.send_bridge_command_typed::<super::bridge_protocol::BridgeRetireResponse>(
                            &peer,
                            &command,
                            Duration::from_secs(10),
                        )
                    })
                    .await?;
                match retire.outcome {
                    super::bridge_protocol::BridgeRetireOutcome::Retired { .. } => {}
                    super::bridge_protocol::BridgeRetireOutcome::Stale { current, .. } => {
                        let refresh_presented = current.as_ref().is_none_or(|current| {
                            current.mob_id == presented_fence.mob_id
                                && current.agent_identity == presented_fence.agent_identity
                                && current.generation == presented_fence.generation
                                && current.fence_token == presented_fence.fence_token
                        });
                        if refresh_presented {
                            let refreshed = self
                                .adopt_peer_only_direct_member(
                                    member_ref,
                                    presented_fence.incarnation(),
                                )
                                .await?;
                            binding = self.direct_member_binding_for_ref(member_ref, None).await?;
                            let retry = super::bridge_protocol::BridgeCommand::RetireMember(
                                super::bridge_protocol::BridgeRetirePayload {
                                    supervisor: payload.supervisor.clone(),
                                    epoch: payload.epoch,
                                    protocol_version:
                                        super::bridge_protocol::BridgeProtocolVersion::V5,
                                    member_fence: refreshed,
                                },
                            );
                            let retry: super::bridge_protocol::BridgeRetireResponse =
                                meerkat_runtime::stack_relief::box_in_own_frame(|| {
                                    self.send_bridge_command_typed::<
                                        super::bridge_protocol::BridgeRetireResponse,
                                    >(
                                        &peer, &retry, Duration::from_secs(10)
                                    )
                                })
                                .await?;
                            if !matches!(
                                retry.outcome,
                                super::bridge_protocol::BridgeRetireOutcome::Retired { .. }
                            ) {
                                return Err(MobError::MemberRetirementInProgress {
                                    member_id: binding.agent_identity.clone(),
                                    stage: "peer_retirement_rotated_fence".to_string(),
                                });
                            }
                        }
                        // A different semantic incarnation proves the exact
                        // predecessor absent. Never retarget the successor.
                    }
                }
                self.session
                    .ops_adapter
                    .mark_member_retired_if_bound(member_ref)
                    .await?;
                self.delete_exact_direct_member_binding(&binding).await?;
                // The controlling side only asked the remote member's own host
                // to retire its runtime; the member's durable session (if any)
                // is owned by that host and no archive happened here.
                Ok(
                    crate::machines::mob_machine::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned,
                )
            }
            _ => self.session.retire_member(member_ref).await,
        }
    }

    async fn retire_member_until(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
        deadline: Instant,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                session_id: None, ..
            } => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(MobError::MemberRetirementInProgress {
                        member_id: member_identity.clone(),
                        stage: "peer_retirement_dispatch".to_string(),
                    });
                }
                let mut binding = self
                    .direct_member_binding_for_ref(member_ref, Some(member_identity))
                    .await?;
                let peer = self.peer_only_spec(member_ref).await?;
                if let Err(error) = self.authorize_pretrusted_peer_before(&peer, deadline).await {
                    return match error {
                        MobError::BridgeRequestTimedOut { .. } => {
                            Err(MobError::MemberRetirementInProgress {
                                member_id: member_identity.clone(),
                                stage: "peer_retirement_authorization".to_string(),
                            })
                        }
                        error => Err(error),
                    };
                }
                let payload = self.bridge_supervisor_payload_for_recipient(&peer).await?;
                let member_fence = binding.direct_member_fence.clone().ok_or_else(|| {
                    MobError::ExternalMemberCleanupUncertain {
                        reason: "bound direct-member authority lost its exact runtime fence"
                            .to_string(),
                    }
                })?;
                let presented_fence = member_fence.clone();
                let command = super::bridge_protocol::BridgeCommand::RetireMember(
                    super::bridge_protocol::BridgeRetirePayload {
                        supervisor: payload.supervisor.clone(),
                        epoch: payload.epoch,
                        protocol_version: super::bridge_protocol::BridgeProtocolVersion::V5,
                        member_fence,
                    },
                );
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(MobError::MemberRetirementInProgress {
                        member_id: member_identity.clone(),
                        stage: "peer_retirement_authorization".to_string(),
                    });
                }
                match self
                    .send_bridge_command_typed_pretrusted::<
                        super::bridge_protocol::BridgeRetireResponse,
                    >(
                        &peer,
                        &command,
                        remaining.min(Duration::from_secs(10)),
                    )
                    .await
                {
                    Ok(retire) => match retire.outcome {
                        super::bridge_protocol::BridgeRetireOutcome::Retired { .. } => {}
                        super::bridge_protocol::BridgeRetireOutcome::Stale { current, .. } => {
                            let refresh_presented = current.as_ref().is_none_or(|current| {
                                current.mob_id == presented_fence.mob_id
                                    && current.agent_identity == presented_fence.agent_identity
                                    && current.generation == presented_fence.generation
                                    && current.fence_token == presented_fence.fence_token
                            });
                            if refresh_presented {
                                let refreshed = self
                                    .adopt_pretrusted_direct_member_before(
                                        member_ref,
                                        presented_fence.incarnation(),
                                        deadline,
                                    )
                                    .await
                                    .map_err(|error| match error {
                                        MobError::BridgeRequestTimedOut { .. } => {
                                            MobError::MemberRetirementInProgress {
                                                member_id: member_identity.clone(),
                                                stage: "peer_retirement_rebind".to_string(),
                                            }
                                        }
                                        error => error,
                                    })?;
                                binding = self
                                    .direct_member_binding_for_ref(
                                        member_ref,
                                        Some(member_identity),
                                    )
                                    .await?;
                                let remaining = deadline.saturating_duration_since(Instant::now());
                                if remaining.is_zero() {
                                    return Err(MobError::MemberRetirementInProgress {
                                        member_id: member_identity.clone(),
                                        stage: "peer_retirement_rotated_fence".to_string(),
                                    });
                                }
                                let retry = super::bridge_protocol::BridgeCommand::RetireMember(
                                    super::bridge_protocol::BridgeRetirePayload {
                                        supervisor: payload.supervisor.clone(),
                                        epoch: payload.epoch,
                                        protocol_version:
                                            super::bridge_protocol::BridgeProtocolVersion::V5,
                                        member_fence: refreshed,
                                    },
                                );
                                let retry = self
                                    .send_bridge_command_typed_pretrusted::<
                                        super::bridge_protocol::BridgeRetireResponse,
                                    >(
                                        &peer,
                                        &retry,
                                        remaining.min(Duration::from_secs(10)),
                                    )
                                    .await?;
                                if !matches!(
                                    retry.outcome,
                                    super::bridge_protocol::BridgeRetireOutcome::Retired { .. }
                                ) {
                                    return Err(MobError::MemberRetirementInProgress {
                                        member_id: member_identity.clone(),
                                        stage: "peer_retirement_rotated_fence".to_string(),
                                    });
                                }
                            }
                        }
                    },
                    Err(MobError::BridgeRequestTimedOut { .. }) => {
                        return Err(MobError::MemberRetirementInProgress {
                            member_id: member_identity.clone(),
                            stage: "peer_retirement_reply".to_string(),
                        });
                    }
                    Err(error) => return Err(error),
                }
                // Remote success is a partial effect. Finish the exact local
                // idempotent projection even when the observation deadline has
                // elapsed; the actor-side process-owned saga retains authority.
                self.session
                    .ops_adapter
                    .mark_member_retired_if_bound(member_ref)
                    .await?;
                self.delete_exact_direct_member_binding(&binding).await?;
                Ok(
                    crate::machines::mob_machine::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned,
                )
            }
            _ => {
                self.session
                    .retire_member_until(member_ref, member_identity, deadline)
                    .await
            }
        }
    }

    async fn retire_member_archive_only(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
        deadline: Option<Instant>,
    ) -> Result<crate::machines::mob_machine::MemberSessionDisposal, MobError> {
        match member_ref {
            // A peer-only member has no session here: it is retired as any
            // peer-only member.
            MemberRef::BackendPeer {
                session_id: None, ..
            } => match deadline {
                Some(deadline) => {
                    self.retire_member_until(member_ref, member_identity, deadline)
                        .await
                }
                None => self.retire_member(member_ref).await,
            },
            _ => {
                self.session
                    .retire_member_archive_only(member_ref, member_identity, deadline)
                    .await
            }
        }
    }

    async fn interrupt_member(
        &self,
        member_ref: &MemberRef,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
    ) -> Result<(), MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                peer_id,
                address,
                pubkey,
                bootstrap_token,
                session_id,
                ..
            } if expected_member.is_some() || session_id.is_none() => {
                // Placement authority, not the optional session copy on the
                // roster ref, selects the remote control lane. A materialized
                // member carries its host-resident session id for exact
                // fencing; submitting that id to the controller's local
                // session backend would target the wrong owner.
                let peer = Self::peer_only_spec_from_parts(peer_id, address, *pubkey)?;
                let authorization = self
                    .ensure_supervisor_authorized(
                        &peer,
                        Some((
                            peer_id.as_str(),
                            address.as_str(),
                            bootstrap_token
                                .as_ref()
                                .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                            *pubkey,
                        )),
                        None,
                    )
                    .await?;
                if let Some(observation) = authorization.rebind_required {
                    // No MobMachine authority is reachable on the interrupt
                    // path, so any rejection is bubbled up uniformly without
                    // re-deriving the MobMachine-owned recovery verdict.
                    return Err(MobError::BridgeCommandRejected {
                        cause: observation.rejection_cause,
                        reason: "peer-only interrupt was rejected by the remote member".to_string(),
                    });
                }
                let peer = authorization.peer;
                let supervisor = self.bridge_supervisor_payload_for_recipient(&peer).await?;
                let payload = super::bridge_protocol::BridgeInterruptPayload {
                    supervisor: supervisor.supervisor,
                    epoch: supervisor.epoch,
                    protocol_version: supervisor.protocol_version,
                    expected_member: expected_member.cloned(),
                };
                let command = super::bridge_protocol::BridgeCommand::InterruptMember(payload);
                let _ack: super::bridge_protocol::BridgeAck = self
                    .send_bridge_command_typed(&peer, &command, Duration::from_secs(5))
                    .await?;
                Ok(())
            }
            _ => {
                self.session
                    .interrupt_member(member_ref, expected_member)
                    .await
            }
        }
    }

    async fn stop_member_runtime(
        &self,
        member_ref: &MemberRef,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
        cancel_current_run: bool,
    ) -> Result<super::stop_report::MemberStopOutcome, MobError> {
        use super::stop_report::{MemberRunStarts, MemberStopOutcome, MemberStopRun};
        match member_ref {
            MemberRef::BackendPeer {
                peer_id,
                address,
                pubkey,
                bootstrap_token,
                session_id,
                ..
            } if expected_member.is_some() || session_id.is_none() => {
                // A remote member is held through its host when the host
                // supports it (#1500); otherwise it is interrupted as before
                // and reported as not holdable. A peer that is not bound to
                // this supervisor cannot be held now: its next bind delivers
                // the mob's Held posture.
                let not_bound_outcome = || {
                    Ok(MemberStopOutcome {
                        run: MemberStopRun::NoRun,
                        starts: MemberRunStarts::NotBound,
                    })
                };
                if self.supervisor_bridge.peer_run_start_hold(peer_id) != Some(false) {
                    let (peer, supervisor) = match self
                        .authorized_remote_member_peer(
                            peer_id,
                            address,
                            *pubkey,
                            bootstrap_token.as_ref(),
                            "run-start hold",
                        )
                        .await
                    {
                        Ok(authorized) => authorized,
                        Err(error) if Self::peer_not_bound(&error) => return not_bound_outcome(),
                        Err(error) => return Err(error),
                    };
                    let command = super::bridge_protocol::BridgeCommand::HoldRunStarts(
                        super::bridge_protocol::BridgeRunStartHoldPayload {
                            supervisor: supervisor.supervisor,
                            epoch: supervisor.epoch,
                            protocol_version: supervisor.protocol_version,
                            expected_member: expected_member.cloned(),
                            cancel_current_run,
                        },
                    );
                    match self
                        .send_bridge_command_typed::<super::bridge_protocol::BridgeRunStartHoldResponse>(
                            &peer,
                            &command,
                            Duration::from_secs(5),
                        )
                        .await
                    {
                        Ok(response) => {
                            let run = match response.run {
                                super::bridge_protocol::BridgeHeldRun::NoRun => MemberStopRun::NoRun,
                                super::bridge_protocol::BridgeHeldRun::CancelledAtBoundary {
                                    run_id,
                                } => MemberStopRun::CancelledAtBoundary { run_id },
                                super::bridge_protocol::BridgeHeldRun::RunEndedBeforeCancel {
                                    run_id,
                                } => MemberStopRun::RunEndedBeforeCancel { run_id },
                                super::bridge_protocol::BridgeHeldRun::LeftRunning { run_id } => {
                                    MemberStopRun::LeftRunning { run_id }
                                }
                                other => {
                                    return Err(MobError::Internal(format!(
                                        "remote member returned an unknown held-run outcome: {other:?}"
                                    )));
                                }
                            };
                            return Ok(MemberStopOutcome {
                                run,
                                starts: MemberRunStarts::Held,
                            });
                        }
                        // A host that predates the command rejects it.
                        Err(MobError::BridgeCommandRejected {
                            cause: super::bridge_protocol::BridgeRejectionCause::Unsupported,
                            ..
                        }) => {
                            self.supervisor_bridge
                                .record_peer_run_start_hold(peer_id, false);
                        }
                        Err(error) if Self::peer_not_bound(&error) => return not_bound_outcome(),
                        Err(error) => return Err(error),
                    }
                }
                if cancel_current_run {
                    self.interrupt_member(member_ref, expected_member).await?;
                }
                Ok(MemberStopOutcome {
                    run: MemberStopRun::Interrupted,
                    starts: MemberRunStarts::NotHoldable {
                        reason: super::stop_report::NotHoldableReason::PeerLacksCapability,
                    },
                })
            }
            _ => {
                self.session
                    .stop_member_runtime(member_ref, expected_member, cancel_current_run)
                    .await
            }
        }
    }

    async fn stop_member_runtime_now(
        &self,
        member_ref: &MemberRef,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
    ) -> Result<super::stop_report::MemberStopOutcome, MobError> {
        match member_ref {
            // A remote member is held and cancelled through its host, at the
            // boundary its host serves.
            MemberRef::BackendPeer { session_id, .. }
                if expected_member.is_some() || session_id.is_none() =>
            {
                self.stop_member_runtime(member_ref, expected_member, true)
                    .await
            }
            _ => {
                self.session
                    .stop_member_runtime_now(member_ref, expected_member)
                    .await
            }
        }
    }

    async fn cancel_member_admitted_work(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
    ) -> Result<(), MobError> {
        match member_ref {
            // A remote member's run is cancelled through its host.
            MemberRef::BackendPeer { session_id, .. }
                if expected_member.is_some() || session_id.is_none() =>
            {
                self.interrupt_member(member_ref, expected_member).await
            }
            _ => {
                self.session
                    .cancel_member_admitted_work(member_ref, member_identity, expected_member)
                    .await
            }
        }
    }

    async fn release_member_run_starts(
        &self,
        member_ref: &MemberRef,
        expected_member: Option<&super::bridge_protocol::BridgeMemberIncarnation>,
        reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                peer_id,
                address,
                pubkey,
                bootstrap_token,
                session_id,
                ..
            } if expected_member.is_some() || session_id.is_none() => {
                // A remote member is only ever held by a mob Stop: no other
                // reason reaches it, so releasing one is a no-op.
                if reason != meerkat_runtime::RunStartHoldReason::MobStop
                    || self.supervisor_bridge.peer_run_start_hold(peer_id) == Some(false)
                {
                    return Ok(());
                }
                let (peer, supervisor) = match self
                    .authorized_remote_member_peer(
                        peer_id,
                        address,
                        *pubkey,
                        bootstrap_token.as_ref(),
                        "run-start release",
                    )
                    .await
                {
                    Ok(authorized) => authorized,
                    Err(error) if Self::peer_not_bound(&error) => {
                        // The peer is not bound to this supervisor right now:
                        // its next bind delivers the Released posture.
                        return Ok(());
                    }
                    Err(error) => return Err(error),
                };
                let command = super::bridge_protocol::BridgeCommand::ReleaseRunStarts(
                    super::bridge_protocol::BridgeRunStartReleasePayload {
                        supervisor: supervisor.supervisor,
                        epoch: supervisor.epoch,
                        protocol_version: supervisor.protocol_version,
                        expected_member: expected_member.cloned(),
                    },
                );
                match self
                    .send_bridge_command_typed::<super::bridge_protocol::BridgeAck>(
                        &peer,
                        &command,
                        Duration::from_secs(5),
                    )
                    .await
                {
                    Ok(_ack) => Ok(()),
                    Err(MobError::BridgeCommandRejected {
                        cause: super::bridge_protocol::BridgeRejectionCause::Unsupported,
                        ..
                    }) => {
                        self.supervisor_bridge
                            .record_peer_run_start_hold(peer_id, false);
                        Ok(())
                    }
                    // Its next bind delivers the Released posture.
                    Err(error) if Self::peer_not_bound(&error) => Ok(()),
                    Err(error) => Err(error),
                }
            }
            _ => {
                self.session
                    .release_member_run_starts(member_ref, expected_member, reason)
                    .await
            }
        }
    }

    async fn stage_member_registration_run_start_hold(
        &self,
        member_ref: &MemberRef,
        reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        match member_ref {
            // A remote member's runtime registers on its host, not here.
            MemberRef::BackendPeer { session_id, .. } if session_id.is_none() => Ok(()),
            _ => {
                self.session
                    .stage_member_registration_run_start_hold(member_ref, reason)
                    .await
            }
        }
    }

    async fn stage_member_registration_run_start_hold_only(
        &self,
        member_ref: &MemberRef,
        reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        match member_ref {
            // A remote member's runtime registers on its host, not here.
            MemberRef::BackendPeer { session_id, .. } if session_id.is_none() => Ok(()),
            _ => {
                self.session
                    .stage_member_registration_run_start_hold_only(member_ref, reason)
                    .await
            }
        }
    }

    async fn unstage_member_registration_run_start_hold(
        &self,
        member_ref: &MemberRef,
        reason: meerkat_runtime::RunStartHoldReason,
    ) -> Result<(), MobError> {
        match member_ref {
            // A remote member's runtime registers on its host, not here.
            MemberRef::BackendPeer { session_id, .. } if session_id.is_none() => Ok(()),
            _ => {
                self.session
                    .unstage_member_registration_run_start_hold(member_ref, reason)
                    .await
            }
        }
    }

    async fn hard_cancel_member(
        &self,
        member_ref: &MemberRef,
        reason: &str,
    ) -> Result<(), MobError> {
        // The UNPLACED lane: the local runtime-authority path. A legacy
        // peer-only external has no local session, so this stays a typed
        // reject (DEC-P6E-8's non-placed posture) — the bridge lane is the
        // separate placed verb below, selected by the actor's machine
        // placement fact (ADJ-24: never the ref shape).
        self.session.hard_cancel_member(member_ref, reason).await
    }

    async fn hard_cancel_placed_member(
        &self,
        member_ref: &MemberRef,
        expected_member: &super::bridge_protocol::BridgeMemberIncarnation,
        reason: &str,
    ) -> Result<(), MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                peer_id,
                address,
                pubkey,
                bootstrap_token,
                ..
            } => {
                // DEC-P6E-8: the placed branch sends the explicit
                // `HardCancelMember` bridge command (the `interrupt_member`
                // peer-branch shape). The controlling actor has already
                // gated on the recorded host `hard_cancel_member` capability
                // fact BEFORE dispatch (FLAG-P6E-8); the member drain's
                // machine-admitted arm is the receiver. The ref-carried
                // session id (if any) names the REMOTE resident session and
                // is irrelevant to the send.
                let peer = Self::peer_only_spec_from_parts(peer_id, address, *pubkey)?;
                let authorization = self
                    .ensure_supervisor_authorized(
                        &peer,
                        Some((
                            peer_id.as_str(),
                            address.as_str(),
                            bootstrap_token
                                .as_ref()
                                .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                            *pubkey,
                        )),
                        None,
                    )
                    .await?;
                if let Some(observation) = authorization.rebind_required {
                    return Err(MobError::BridgeCommandRejected {
                        cause: observation.rejection_cause,
                        reason: "hard cancel was rejected by the remote member".to_string(),
                    });
                }
                let peer = authorization.peer;
                let authority = self.supervisor_bridge.authority().await;
                let sup_spec = self
                    .supervisor_bridge
                    .supervisor_spec_for_recipient(&peer)
                    .await?;
                // Pin the current run BEFORE constructing the cancel. The
                // receiver compares this exact id under the runtime mutation
                // gate, so a run-A observation racing run-B startup can only
                // converge as "A already terminal" — it can never interrupt B.
                let observation_command = super::bridge_protocol::BridgeCommand::ObserveMember(
                    super::bridge_protocol::BridgeSupervisorPayload {
                        supervisor: sup_spec.clone().into(),
                        epoch: authority.epoch,
                        protocol_version: authority.protocol_version,
                    },
                );
                let observation: super::bridge_protocol::BridgeObservationResponse = self
                    .send_bridge_command_typed(
                        &peer,
                        &observation_command,
                        HARD_CANCEL_BRIDGE_TIMEOUT,
                    )
                    .await?;
                let expected_run_id =
                    observation
                        .current_run_id
                        .ok_or_else(|| MobError::BridgeCommandRejected {
                            cause: super::bridge_protocol::BridgeRejectionCause::Unavailable,
                            reason: "remote member has no current run to hard-cancel".to_string(),
                        })?;
                let expected_run_id = CoreRunId::from_uuid(
                    uuid::Uuid::parse_str(&expected_run_id).map_err(|error| {
                        MobError::Internal(format!(
                            "remote member returned invalid current_run_id '{expected_run_id}': {error}"
                        ))
                    })?,
                );
                let operation_id = OperationId::new();
                let command = super::bridge_protocol::BridgeCommand::HardCancelMember(
                    super::bridge_protocol::BridgeHardCancelPayload {
                        supervisor: sup_spec.into(),
                        epoch: authority.epoch,
                        protocol_version: super::bridge_protocol::BridgeProtocolVersion::V4,
                        expected_member: expected_member.clone(),
                        operation_id: operation_id.clone(),
                        expected_run_id: expected_run_id.clone(),
                        reason: reason.to_string(),
                    },
                );
                // Exactly one resend for reply loss / transient unavailability,
                // always byte-identical at the same operation_id and
                // expected_run_id. If run A ended and run B started after the
                // first reply was lost, the replay ACKs A's terminal truth and
                // leaves B untouched.
                let _ack: super::bridge_protocol::BridgeAck = match self
                    .send_bridge_command_typed(&peer, &command, HARD_CANCEL_BRIDGE_TIMEOUT)
                    .await
                {
                    Ok(ack) => ack,
                    Err(error) if idempotent_bridge_resend_class(&error) => {
                        tracing::warn!(
                            operation_id = %operation_id,
                            expected_run_id = %expected_run_id,
                            error = %error,
                            "HardCancelMember send failed transiently; resending the exact run-fenced operation once"
                        );
                        self.send_bridge_command_typed(&peer, &command, HARD_CANCEL_BRIDGE_TIMEOUT)
                            .await?
                    }
                    Err(error) => return Err(error),
                };
                Ok(())
            }
            _ => self.session.hard_cancel_member(member_ref, reason).await,
        }
    }

    async fn stop_member_run(
        &self,
        member_ref: &MemberRef,
        expected_run_id: &CoreRunId,
        reason: &str,
    ) -> Result<meerkat_contracts::WireRunStopReceipt, MobError> {
        // The UNPLACED lane: local runtime authority. The placed lane is the
        // separate bridge verb below, selected by the actor's machine
        // placement fact (ADJ-24: never the ref shape). A legacy unplaced
        // peer-only member has no local runtime to stop: typed refusal.
        if matches!(member_ref, MemberRef::BackendPeer { .. }) {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "a legacy peer-only member has no local runtime to stop; run-fenced stop \
                         reaches remote members only through host placement"
                    .to_string(),
            });
        }
        self.session
            .stop_member_run(member_ref, expected_run_id, reason)
            .await
    }

    async fn settle_member_retained_run(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
    ) -> Result<meerkat_runtime::RetainedRunSettlement, MobError> {
        // A legacy unplaced peer-only member has no local runtime to settle.
        if matches!(member_ref, MemberRef::BackendPeer { .. }) {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "a legacy peer-only member has no local runtime whose retained run \
                         could be settled"
                    .to_string(),
            });
        }
        self.session
            .settle_member_retained_run(member_ref, member_identity)
            .await
    }

    async fn request_member_compaction(
        &self,
        member_ref: &MemberRef,
        member_identity: &AgentIdentity,
    ) -> Result<meerkat_runtime::CompactionRequestReceipt, MobError> {
        // A legacy unplaced peer-only member has no local runtime to ask.
        if matches!(member_ref, MemberRef::BackendPeer { .. }) {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "a legacy peer-only member has no local runtime whose compaction \
                         could be requested"
                    .to_string(),
            });
        }
        self.session
            .request_member_compaction(member_ref, member_identity)
            .await
    }

    async fn stop_placed_member_run(
        &self,
        member_ref: &MemberRef,
        expected_member: &super::bridge_protocol::BridgeMemberIncarnation,
        expected_run_id: &CoreRunId,
        reason: &str,
    ) -> Result<meerkat_contracts::WireRunStopReceipt, MobError> {
        let MemberRef::BackendPeer {
            peer_id,
            address,
            pubkey,
            bootstrap_token,
            ..
        } = member_ref
        else {
            return self
                .session
                .stop_member_run(member_ref, expected_run_id, reason)
                .await;
        };
        let peer = Self::peer_only_spec_from_parts(peer_id, address, *pubkey)?;
        let authorization = self
            .ensure_supervisor_authorized(
                &peer,
                Some((
                    peer_id.as_str(),
                    address.as_str(),
                    bootstrap_token
                        .as_ref()
                        .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                    *pubkey,
                )),
                None,
            )
            .await?;
        if let Some(observation) = authorization.rebind_required {
            return Err(MobError::BridgeCommandRejected {
                cause: observation.rejection_cause,
                reason: "run stop was rejected by the remote member".to_string(),
            });
        }
        let peer = authorization.peer;
        let authority = self.supervisor_bridge.authority().await;
        let sup_spec = self
            .supervisor_bridge
            .supervisor_spec_for_recipient(&peer)
            .await?;
        let operation_id = OperationId::new();
        // The caller supplies the exact run; the member host compares it
        // under its session mutation gate, so a stale request yields the
        // typed `not_current` receipt and never touches a newer run.
        let command = super::bridge_protocol::BridgeCommand::StopMemberRun(
            super::bridge_protocol::BridgeStopMemberRunPayload {
                supervisor: sup_spec.into(),
                epoch: authority.epoch,
                protocol_version: super::bridge_protocol::BridgeProtocolVersion::V4,
                expected_member: expected_member.clone(),
                operation_id: operation_id.clone(),
                expected_run_id: expected_run_id.clone(),
                reason: reason.to_string(),
            },
        );
        // The host keys the stop by `operation_id`: a byte-identical resend
        // joins the in-flight stop or reads its cached receipt, so the stop
        // runs once and every reply carries the same receipt. A transport
        // timeout therefore never reports a committed stop as failed: the
        // controller resends the same operation and waits for the typed
        // receipt. `Unavailable` keeps the single ADJ-4 resend; any other
        // failure (including a send that cannot reach the host) surfaces.
        let mut unavailable_resent = false;
        let response: super::bridge_protocol::BridgeMemberRunStopResponse = loop {
            match self
                .send_bridge_command_typed(&peer, &command, STOP_MEMBER_RUN_BRIDGE_TIMEOUT)
                .await
            {
                Ok(response) => break response,
                Err(MobError::BridgeRequestTimedOut { .. }) => {
                    tracing::debug!(
                        operation_id = %operation_id,
                        expected_run_id = %expected_run_id,
                        "StopMemberRun receipt still pending; resending the same operation"
                    );
                }
                Err(error) if idempotent_bridge_resend_class(&error) && !unavailable_resent => {
                    unavailable_resent = true;
                    tracing::warn!(
                        operation_id = %operation_id,
                        error = %error,
                        "StopMemberRun host unavailable; resending the same operation once"
                    );
                }
                Err(error) => return Err(error),
            }
        };
        if &response.expected_member != expected_member || response.operation_id != operation_id {
            return Err(MobError::Internal(
                "remote run-stop reply echoed a different member residency or operation"
                    .to_string(),
            ));
        }
        Ok(response.receipt)
    }

    async fn cancel_tracked_placed_input(
        &self,
        member_ref: &MemberRef,
        expected_member: &super::bridge_protocol::BridgeMemberIncarnation,
        input_id: &str,
    ) -> Result<super::bridge_protocol::BridgeTrackedInputCancelResponse, MobError> {
        let MemberRef::BackendPeer {
            peer_id,
            address,
            pubkey,
            bootstrap_token,
            session_id: route_session_id,
        } = member_ref
        else {
            return Err(MobError::Internal(
                "tracked placed-input cancellation requires a BackendPeer transport route"
                    .to_string(),
            ));
        };
        if !placed_route_session_matches_machine(
            route_session_id.as_ref(),
            &expected_member.member_session_id,
        ) {
            return Err(MobError::Internal(format!(
                "tracked placed-input cancellation session '{}' does not match its member route",
                expected_member.member_session_id
            )));
        }
        let parsed_input_id = uuid::Uuid::parse_str(input_id).map_err(|_| {
            MobError::Internal(
                "tracked placed-input cancellation input_id is not a UUID".to_string(),
            )
        })?;
        if parsed_input_id.is_nil() || parsed_input_id.to_string() != input_id {
            return Err(MobError::Internal(
                "tracked placed-input cancellation input_id must be a canonical non-nil UUID"
                    .to_string(),
            ));
        }
        let peer = Self::peer_only_spec_from_parts(peer_id, address, *pubkey)?;
        let authorization = self
            .ensure_supervisor_authorized(
                &peer,
                Some((
                    peer_id.as_str(),
                    address.as_str(),
                    bootstrap_token
                        .as_ref()
                        .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                    *pubkey,
                )),
                None,
            )
            .await?;
        if let Some(observation) = authorization.rebind_required {
            return Err(MobError::BridgeCommandRejected {
                cause: observation.rejection_cause,
                reason: "tracked input cancellation was rejected by the remote member".to_string(),
            });
        }
        let peer = authorization.peer;
        let authority = self.supervisor_bridge.authority().await;
        let supervisor = self
            .supervisor_bridge
            .supervisor_spec_for_recipient(&peer)
            .await?;
        let command = super::bridge_protocol::BridgeCommand::CancelTrackedMemberInput(
            super::bridge_protocol::BridgeTrackedInputCancelPayload {
                supervisor: supervisor.into(),
                epoch: authority.epoch,
                protocol_version: authority.protocol_version,
                expected_member: expected_member.clone(),
                input_id: input_id.to_string(),
            },
        );
        // Cancellation is level-triggered at the exact residency/key. A lost
        // first reply is ambiguous, so repeat the byte-identical command once;
        // never resend the work input and never mint a new cancellation key.
        let response: super::bridge_protocol::BridgeTrackedInputCancelResponse = match self
            .send_bridge_command_typed(&peer, &command, TRACKED_INPUT_CANCEL_BRIDGE_TIMEOUT)
            .await
        {
            Ok(response) => response,
            Err(error) if idempotent_bridge_resend_class(&error) => {
                self.send_bridge_command_typed(&peer, &command, TRACKED_INPUT_CANCEL_BRIDGE_TIMEOUT)
                    .await?
            }
            Err(error) => return Err(error),
        };
        validate_tracked_input_cancel_response(expected_member, input_id, &response)?;
        Ok(response)
    }

    async fn start_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
    ) -> Result<(), MobError> {
        self.start_turn_with_receipt(member_ref, req)
            .await
            .map(|_| ())
    }

    async fn start_turn_with_receipt(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
    ) -> Result<Option<String>, MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                peer_id,
                address,
                pubkey,
                bootstrap_token,
                session_id: None,
                ..
            } => {
                if req.event_tx.is_some() {
                    return Err(MobError::UnsupportedForMode {
                        mode: crate::MobRuntimeMode::TurnDriven,
                        reason: "tracked turn event streams are not supported for peer-only members in phase 1".to_string(),
                    });
                }
                // The bridge delivery has no requester to carry: refuse one
                // instead of delivering the turn without it.
                if req.runtime.requester.is_some() {
                    return Err(MobError::UnsupportedForMode {
                        mode: crate::MobRuntimeMode::TurnDriven,
                        reason: "a requester is not carried to peer-only members".to_string(),
                    });
                }
                let peer = self.peer_only_spec(member_ref).await?;
                let authorization = self
                    .ensure_supervisor_authorized(
                        &peer,
                        Some((
                            peer_id.as_str(),
                            address.as_str(),
                            bootstrap_token
                                .as_ref()
                                .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                            *pubkey,
                        )),
                        None,
                    )
                    .await?;
                if let Some(observation) = authorization.rebind_required {
                    // start_turn runs in a detached task with no MobMachine
                    // authority reachable, so any rejection is bubbled up
                    // uniformly without re-deriving the MobMachine-owned
                    // recovery verdict.
                    return Err(MobError::BridgeCommandRejected {
                        cause: observation.rejection_cause,
                        reason: "peer-only turn delivery was rejected by the remote member"
                            .to_string(),
                    });
                }
                let peer = authorization.peer;
                let authority = self.supervisor_bridge.authority().await;
                let sup_spec = self
                    .supervisor_bridge
                    .supervisor_spec_for_recipient(&peer)
                    .await?;
                let command = super::bridge_protocol::BridgeCommand::DeliverMemberInput(
                    plain_delivery_payload(
                        sup_spec.into(),
                        authority.epoch,
                        authority.protocol_version,
                        meerkat_core::time_compat::new_uuid_v7().to_string(),
                        None,
                        None,
                        None,
                        None,
                        &req,
                    ),
                );
                // DEC-P6E-19: surface the request envelope id — the member
                // stamps it as the accepted input's InteractionId, so the
                // pumped interaction terminals carry it and the remote
                // completion waiter can resolve on it.
                let (response, envelope_id): (
                    super::bridge_protocol::BridgeDeliveryResponse,
                    uuid::Uuid,
                ) = self
                    .send_bridge_command_typed_with_receipt(&peer, &command, Duration::from_secs(5))
                    .await?;
                match response.outcome {
                    super::bridge_protocol::BridgeDeliveryOutcome::Accepted
                    | super::bridge_protocol::BridgeDeliveryOutcome::Deduplicated { .. } => {}
                    super::bridge_protocol::BridgeDeliveryOutcome::Rejected { cause, reason } => {
                        return Err(MobError::BridgeDeliveryRejected {
                            cause: Box::new(cause),
                            reason,
                        });
                    }
                }
                if let Err(error) = self
                    .session
                    .ops_adapter
                    .report_member_progress(member_ref, "turn dispatched")
                    .await
                {
                    tracing::warn!(
                        member_ref = ?member_ref,
                        error = %error,
                        "turn was accepted but controller progress bookkeeping failed"
                    );
                }
                Ok(Some(envelope_id.to_string()))
            }
            _ => self
                .session
                .start_turn(member_ref, req)
                .await
                .map(|()| None),
        }
    }

    async fn start_turn_with_correlation(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
        placed: Option<PlacedTurnDeliveryContext>,
    ) -> Result<Option<String>, MobError> {
        let Some(placed) = placed else {
            // Explicitly preserves the two non-placed realizations:
            // Session-backed members stay local, and BackendPeer(None) is
            // the legacy peer-only bridge lane.
            return self.start_turn_with_receipt(member_ref, req).await;
        };
        let MemberRef::BackendPeer {
            peer_id,
            address,
            pubkey,
            bootstrap_token,
            session_id: route_session_id,
        } = member_ref
        else {
            return Err(MobError::Internal(
                "placed turn context requires a BackendPeer transport route".to_string(),
            ));
        };
        validate_placed_delivery_context_ids(&placed)?;
        if !placed_route_session_matches_machine(
            route_session_id.as_ref(),
            &placed.expected_member.member_session_id,
        ) {
            let route_session = route_session_id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| "<sessionless>".to_string());
            return Err(MobError::Internal(format!(
                "placed turn context session '{}' does not match member ref session '{}'",
                placed.expected_member.member_session_id, route_session
            )));
        }
        if req.event_tx.is_some() {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "tracked turn event streams are not supported for placed members"
                    .to_string(),
            });
        }
        // The bridge delivery has no requester to carry: refuse one instead
        // of delivering the turn without it.
        if req.runtime.requester.is_some() {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "a requester is not carried to remotely hosted members".to_string(),
            });
        }
        let peer = Self::peer_only_spec_from_parts(peer_id, address, *pubkey)?;
        let authorization = self
            .ensure_supervisor_authorized(
                &peer,
                Some((
                    peer_id.as_str(),
                    address.as_str(),
                    bootstrap_token
                        .as_ref()
                        .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                    *pubkey,
                )),
                None,
            )
            .await?;
        if let Some(observation) = authorization.rebind_required {
            return Err(MobError::BridgeCommandRejected {
                cause: observation.rejection_cause,
                reason: "placed turn delivery was rejected by the remote member".to_string(),
            });
        }
        let peer = authorization.peer;
        let authority = self.supervisor_bridge.authority().await;
        let sup_spec = self
            .supervisor_bridge
            .supervisor_spec_for_recipient(&peer)
            .await?;
        let command =
            super::bridge_protocol::BridgeCommand::DeliverMemberInput(plain_delivery_payload(
                sup_spec.into(),
                authority.epoch,
                super::bridge_protocol::BridgeProtocolVersion::V4,
                placed.input_id.clone(),
                placed.transcript_interaction_id.clone(),
                Some(placed.expected_member.clone()),
                placed.outcome_tracking,
                placed.bounded_result_spec.clone(),
                &req,
            ));
        // First response loss is ambiguous: resend the byte-identical command
        // once. The payload input_id, not either transport envelope id, is the
        // runtime InputId and waiter correlation.
        let response: super::bridge_protocol::BridgeDeliveryResponse = match self
            .send_bridge_command_typed(&peer, &command, Duration::from_secs(5))
            .await
        {
            Ok(response) => response,
            Err(error) if idempotent_bridge_resend_class(&error) => {
                match self
                    .send_bridge_command_typed(&peer, &command, Duration::from_secs(5))
                    .await
                {
                    Ok(response) => response,
                    Err(error) => {
                        return Err(deliver_member_input_error_to_delivery_semantics(error));
                    }
                }
            }
            Err(error) => {
                return Err(deliver_member_input_error_to_delivery_semantics(error));
            }
        };
        validate_placed_plain_delivery_response(&placed.input_id, &response)?;
        match response.outcome {
            super::bridge_protocol::BridgeDeliveryOutcome::Accepted
            | super::bridge_protocol::BridgeDeliveryOutcome::Deduplicated { .. } => {}
            super::bridge_protocol::BridgeDeliveryOutcome::Rejected { cause, reason } => {
                return Err(MobError::BridgeDeliveryRejected {
                    cause: Box::new(cause),
                    reason,
                });
            }
        }
        // Operation progress remains controller-owned, but it is keyed by the
        // exact placed peer binding (`MemberOpsKey::BackendPeer`) installed at
        // materialization. `MobOpsAdapter` deliberately ignores the projected
        // remote session copy and validates the pre-minted owner-session
        // operation before reporting progress.
        if let Err(error) = self
            .session
            .ops_adapter
            .report_member_progress(member_ref, "turn dispatched")
            .await
        {
            tracing::warn!(
                member_ref = ?member_ref,
                input_id = %placed.input_id,
                error = %error,
                "placed turn was accepted but controller progress bookkeeping failed"
            );
        }
        Ok(Some(placed.input_id))
    }

    async fn deliver_turn_directive(
        &self,
        member_ref: &MemberRef,
        request: super::remote_flow_ticket::TurnDirectiveDelivery,
    ) -> Result<super::remote_flow_ticket::BridgeDeliveryOutcomeReceipt, MobError> {
        // The machine classified this dispatch RemoteTurnDirective (the
        // placement fact); the ref only supplies the transport tuple. Its
        // optional session copy is irrelevant to the send (ADJ-24).
        let MemberRef::BackendPeer {
            peer_id,
            address,
            pubkey,
            bootstrap_token,
            ..
        } = member_ref
        else {
            // A non-peer ref here is a wiring fault, never a fallback path.
            return Err(MobError::Internal(format!(
                "turn directive dispatched for a member without a placed peer binding \
                 (member ref: {member_ref:?})"
            )));
        };
        let peer = Self::peer_only_spec_from_parts(peer_id, address, *pubkey)?;
        let authorization = self
            .ensure_supervisor_authorized(
                &peer,
                Some((
                    peer_id.as_str(),
                    address.as_str(),
                    bootstrap_token
                        .as_ref()
                        .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                    *pubkey,
                )),
                None,
            )
            .await?;
        if let Some(observation) = authorization.rebind_required {
            return Err(MobError::BridgeCommandRejected {
                cause: observation.rejection_cause,
                reason: "turn directive delivery was rejected by the remote member".to_string(),
            });
        }
        let peer = authorization.peer;
        let authority = self.supervisor_bridge.authority().await;
        let sup_spec = self
            .supervisor_bridge
            .supervisor_spec_for_recipient(&peer)
            .await?;
        // The CALLER minted input_id: the obligation / journal / ticket key
        // (DEC-P6F-4). The resend below reuses the byte-identical command at
        // the SAME id — member dedup + journal replay both converge.
        let command = super::bridge_protocol::BridgeCommand::DeliverMemberInput(
            super::bridge_protocol::BridgeDeliveryPayload {
                supervisor: sup_spec.into(),
                epoch: authority.epoch,
                protocol_version: super::bridge_protocol::BridgeProtocolVersion::V4,
                input_id: request.input_id.clone(),
                transcript_interaction_id: None,
                content: request.content.clone(),
                handling_mode: request.handling_mode,
                objective_id: None,
                expected_member: Some(request.expected_member.clone()),
                // Flow steps carry no supervisor-attached injected context;
                // the member-side admission rejects a non-empty carrier.
                system_prompt: None,
                injected_context: Vec::new(),
                transient_turn_context: None,
                turn: Some(request.directive.clone()),
                outcome_tracking: None,
                bounded_result_spec: None,
            },
        );
        // ADJ-4 resend class: exactly ONE resend, only on send-timeout /
        // wire Unavailable (the materialize precedent).
        let response: super::bridge_protocol::BridgeDeliveryResponse = match self
            .send_bridge_command_typed(&peer, &command, TURN_DIRECTIVE_DELIVERY_TIMEOUT)
            .await
        {
            Ok(response) => response,
            Err(error) if idempotent_bridge_resend_class(&error) => {
                match self
                    .send_bridge_command_typed(&peer, &command, TURN_DIRECTIVE_DELIVERY_TIMEOUT)
                    .await
                {
                    Ok(response) => response,
                    Err(error) => {
                        return Err(deliver_member_input_error_to_delivery_semantics(error));
                    }
                }
            }
            Err(error) => {
                return Err(deliver_member_input_error_to_delivery_semantics(error));
            }
        };
        validate_turn_directive_delivery_response(&request.input_id, &response)?;
        match response.outcome {
            outcome @ (super::bridge_protocol::BridgeDeliveryOutcome::Accepted
            | super::bridge_protocol::BridgeDeliveryOutcome::Deduplicated { .. }) => {
                Ok(super::remote_flow_ticket::BridgeDeliveryOutcomeReceipt {
                    input_id: request.input_id,
                    canonical_input_id: response.canonical_input_id,
                    outcome,
                })
            }
            super::bridge_protocol::BridgeDeliveryOutcome::Rejected { cause, reason } => {
                Err(MobError::BridgeDeliveryRejected {
                    cause: Box::new(cause),
                    reason,
                })
            }
        }
    }

    async fn admit_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
    ) -> Result<(), MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                session_id: None, ..
            } => self.start_turn(member_ref, req).await,
            _ => self.session.admit_turn(member_ref, req).await,
        }
    }

    async fn admit_turn_with_admission(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
    ) -> Result<Option<super::handle::MemberInputAdmission>, MobError> {
        match member_ref {
            // A peer-only member's runtime is not ours to observe.
            MemberRef::BackendPeer {
                session_id: None, ..
            } => self.start_turn(member_ref, req).await.map(|()| None),
            _ => {
                self.session
                    .admit_turn_with_admission(member_ref, req)
                    .await
            }
        }
    }

    async fn admit_tracked_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
        completion_tx: super::handle::ExactTurnCompletionSender,
        llm_identity_applied_tx: Option<super::handle::MemberTurnLlmIdentityAppliedSender>,
    ) -> Result<(), MobError> {
        match member_ref {
            MemberRef::BackendPeer { .. } => Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason:
                    "tracked completion is not supported for remotely hosted or peer-only members"
                        .to_string(),
            }),
            MemberRef::Session { .. } => {
                self.session
                    .admit_tracked_turn(member_ref, req, completion_tx, llm_identity_applied_tx)
                    .await
            }
        }
    }

    async fn admit_host_human_turn(
        &self,
        member_ref: &MemberRef,
        req: StartTurnRequest,
        completion_tx: Option<super::handle::ExactTurnCompletionSender>,
    ) -> Result<(), MobError> {
        match member_ref {
            MemberRef::Session { .. } => {
                self.session
                    .admit_host_human_turn(member_ref, req, completion_tx)
                    .await
            }
            MemberRef::BackendPeer { .. } => Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::AutonomousHost,
                reason: "host human input requires a local session-backed member".to_string(),
            }),
        }
    }

    #[cfg(feature = "runtime-adapter")]
    async fn admit_governed_input(
        &self,
        member_ref: &MemberRef,
        input: meerkat_runtime::Input,
        completion_tx: super::handle::ExactTurnCompletionSender,
        custody: Option<super::handle::GovernedInputCustody>,
    ) -> Result<super::handle::MemberInputAdmission, MobError> {
        match member_ref {
            MemberRef::Session { .. } => {
                self.session
                    .admit_governed_input(member_ref, input, completion_tx, custody)
                    .await
            }
            MemberRef::BackendPeer { .. } => Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "governed input requires a local session-backed member".to_string(),
            }),
        }
    }

    async fn admit_turn_for_operation(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        req: StartTurnRequest,
    ) -> Result<(), MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                session_id: None, ..
            } => self.start_turn(member_ref, req).await,
            _ => {
                self.session
                    .admit_turn_for_operation(member_ref, operation_id, req)
                    .await
            }
        }
    }

    async fn reconcile_peer_only_trust(
        &self,
        member_ref: &MemberRef,
        desired_trust: Option<&PeerOnlyTrustOverlay>,
        rebind_authority: Option<&PeerOnlyRebindAuthority>,
    ) -> Result<PeerOnlyTrustReconcileReport, MobError> {
        let MemberRef::BackendPeer {
            peer_id,
            address,
            bootstrap_token,
            pubkey,
            session_id: None,
            ..
        } = member_ref
        else {
            return Ok(PeerOnlyTrustReconcileReport::default());
        };

        let peer = self.peer_only_spec(member_ref).await?;
        let authorization = self
            .ensure_supervisor_authorized(
                &peer,
                Some((
                    peer_id.as_str(),
                    address.as_str(),
                    bootstrap_token
                        .as_ref()
                        .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                    *pubkey,
                )),
                rebind_authority,
            )
            .await?;
        let report = PeerOnlyTrustReconcileReport {
            rebind_required: authorization.rebind_required,
            direct_member_fence: authorization.direct_member_fence,
        };
        if report.rebind_required.is_some() {
            return Ok(report);
        }
        let Some(desired_trust) = desired_trust else {
            return Ok(report);
        };
        if desired_trust.is_empty() {
            return Ok(report);
        }
        let peer = authorization.peer;
        let authority = self.supervisor_bridge.authority().await;
        let sup_spec = self
            .supervisor_bridge
            .supervisor_spec_for_recipient(&peer)
            .await?;
        let mob_peer_overlay = desired_trust.bridge_handoff();
        for desired_peer in desired_trust.peers() {
            let command = super::bridge_protocol::BridgeCommand::WireMember(
                super::bridge_protocol::BridgePeerWiringPayload {
                    supervisor: sup_spec.clone().into(),
                    epoch: authority.epoch,
                    protocol_version: authority.protocol_version,
                    peer_spec: desired_peer.clone().into(),
                    mob_peer_overlay: Some(mob_peer_overlay.clone()),
                },
            );
            let _ack: super::bridge_protocol::BridgeAck = self
                .send_bridge_command_typed(&peer, &command, Duration::from_secs(5))
                .await?;
        }
        Ok(report)
    }

    async fn adopt_peer_only_direct_member(
        &self,
        member_ref: &MemberRef,
        incarnation: super::bridge_protocol::BridgeDirectMemberIncarnation,
    ) -> Result<super::bridge_protocol::BridgeDirectMemberFence, MobError> {
        let MemberRef::BackendPeer {
            peer_id,
            address,
            pubkey,
            bootstrap_token,
            session_id: None,
            ..
        } = member_ref
        else {
            return Err(MobError::UnsupportedForMode {
                mode: crate::MobRuntimeMode::TurnDriven,
                reason: "direct-member adoption requires a peer-only member".to_string(),
            });
        };
        let persistence = self.binding_persistence.as_ref().ok_or_else(|| {
            MobError::ExternalMemberCleanupUncertain {
                reason: "V5 direct-member adoption has no durable binding store".to_string(),
            }
        })?;
        let authority = persistence
            .runtime_metadata
            .load_supervisor_authority(&persistence.mob_id)
            .await?
            .ok_or_else(|| {
                MobError::Internal(
                    "direct-member adoption requires durable supervisor authority".to_string(),
                )
            })?;
        if authority.protocol_version < super::bridge_protocol::BridgeProtocolVersion::V5 {
            return Err(MobError::SupervisorProtocolUpgradeRequired {
                operation: "adopt_peer_only_direct_member".to_string(),
                current: authority.protocol_version,
                required: super::bridge_protocol::BridgeProtocolVersion::V5,
            });
        }
        let peer = self.peer_only_spec(member_ref).await?;
        let (bind, _trust_install) = self
            .bind_peer_only_member(
                &peer,
                peer_id,
                address,
                bootstrap_token
                    .as_ref()
                    .map(super::bridge_protocol::BridgeBootstrapToken::as_str),
                incarnation.clone(),
            )
            .await?;
        self.persist_adopted_direct_member_fence(member_ref, &incarnation, &bind)
            .await
    }

    async fn interaction_event_injector(
        &self,
        bridge_session_id: &SessionId,
    ) -> Option<Arc<dyn SubscribableInjector>> {
        self.session
            .interaction_event_injector(bridge_session_id)
            .await
    }

    async fn is_member_active(&self, member_ref: &MemberRef) -> Result<Option<bool>, MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                session_id: None, ..
            } => Ok(None),
            _ => self.session.is_member_active(member_ref).await,
        }
    }

    async fn subscribe_member_activity(
        &self,
        member_ref: &MemberRef,
    ) -> Result<Option<super::session_service::MemberSessionActivity>, MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                session_id: None, ..
            } => Ok(None),
            _ => self.session.subscribe_member_activity(member_ref).await,
        }
    }

    async fn prepare_member_session_for_explicit_resume(
        &self,
        session_id: &SessionId,
        deadline: Instant,
        admission: Option<super::state::LifecycleAdmissionSignal>,
    ) -> Result<bool, MobError> {
        self.session
            .retire_exact_attachment_for_explicit_resume(session_id, deadline, admission)
            .await
    }

    async fn retire_live_member_session_for_explicit_resume(
        &self,
        session_id: &SessionId,
        deadline: Instant,
    ) -> Result<bool, MobError> {
        self.session
            .retire_live_attachment_for_explicit_resume(
                session_id,
                deadline,
                OwnLiveAttachment::Retire,
            )
            .await
    }

    async fn ensure_runtime_session_state(&self, member_ref: &MemberRef) -> Result<(), MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                session_id: None, ..
            } => Ok(()),
            _ => self.session.ensure_runtime_session_state(member_ref).await,
        }
    }

    async fn reload_degraded_runtime_registration(
        &self,
        member_ref: &MemberRef,
        deadline: Instant,
    ) -> Result<MemberRegistrationReload, MobError> {
        self.session
            .reload_degraded_runtime_registration(member_ref, deadline)
            .await
    }

    async fn comms_runtime(&self, member_ref: &MemberRef) -> Option<Arc<dyn CoreCommsRuntime>> {
        match member_ref {
            MemberRef::BackendPeer {
                session_id: None, ..
            } => None,
            _ => self.session.comms_runtime(member_ref).await,
        }
    }

    async fn trusted_peer_spec(
        &self,
        member_ref: &MemberRef,
        fallback_name: &str,
        fallback_peer_id: &str,
    ) -> Result<TrustedPeerDescriptor, MobError> {
        match member_ref {
            MemberRef::Session { .. } => {
                self.session
                    .trusted_peer_spec(member_ref, fallback_name, fallback_peer_id)
                    .await
            }
            MemberRef::BackendPeer { session_id, .. } => {
                if let Some(session_id) = session_id {
                    // External members keep a local bridge session for lifecycle
                    // transport (notifications, kickoff events). The trust spec
                    // uses the bridge session's comms identity — NOT the real
                    // external peer_id — because the bridge signs lifecycle
                    // messages with its own keypair. The caller-provided
                    // `fallback_peer_id` is the bridge's `comms.public_key()`,
                    // set by `do_wire`'s key resolution path.
                    return self
                        .session
                        .trusted_peer_spec(
                            &MemberRef::Session {
                                session_id: session_id.clone(),
                            },
                            fallback_name,
                            fallback_peer_id,
                        )
                        .await;
                }
                // No bridge — use the real BackendPeer identity directly.
                let mut spec = self.peer_only_spec(member_ref).await?;
                spec.name = meerkat_core::comms::PeerName::new(fallback_name.to_string()).map_err(
                    |error| MobError::WiringError(format!("invalid peer name: {error}")),
                )?;
                Ok(spec)
            }
        }
    }

    async fn trusted_peer_spec_for_operation(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        fallback_name: &str,
        fallback_peer_id: &str,
    ) -> Result<TrustedPeerDescriptor, MobError> {
        match member_ref {
            MemberRef::Session { .. } => {
                self.session
                    .trusted_peer_spec_for_operation(
                        member_ref,
                        operation_id,
                        fallback_name,
                        fallback_peer_id,
                    )
                    .await
            }
            MemberRef::BackendPeer { session_id, .. } => {
                if let Some(session_id) = session_id {
                    return self
                        .session
                        .trusted_peer_spec_for_operation(
                            &MemberRef::Session {
                                session_id: session_id.clone(),
                            },
                            operation_id,
                            fallback_name,
                            fallback_peer_id,
                        )
                        .await;
                }
                let mut spec = self.peer_only_spec(member_ref).await?;
                spec.name = meerkat_core::comms::PeerName::new(fallback_name.to_string()).map_err(
                    |error| MobError::WiringError(format!("invalid peer name: {error}")),
                )?;
                Ok(spec)
            }
        }
    }

    async fn publish_trusted_peer_spec_for_operation(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        trusted_peer: TrustedPeerDescriptor,
    ) -> Result<(), MobError> {
        match member_ref {
            MemberRef::Session { .. } => {
                self.session
                    .publish_trusted_peer_spec_for_operation(member_ref, operation_id, trusted_peer)
                    .await
            }
            MemberRef::BackendPeer {
                session_id: Some(session_id),
                ..
            } => {
                self.session
                    .publish_trusted_peer_spec_for_operation(
                        &MemberRef::Session {
                            session_id: session_id.clone(),
                        },
                        operation_id,
                        trusted_peer,
                    )
                    .await
            }
            MemberRef::BackendPeer {
                session_id: None, ..
            } => Err(MobError::Internal(
                "cannot publish session operation peer readiness for a peer-only member"
                    .to_string(),
            )),
        }
    }

    async fn active_operation_id_for_member(&self, member_ref: &MemberRef) -> Option<OperationId> {
        match member_ref {
            MemberRef::BackendPeer {
                session_id: None, ..
            } => {
                self.session
                    .ops_adapter
                    .active_operation_id_for_member(member_ref)
                    .await
            }
            _ => {
                let bridge_session_id = member_ref.bridge_session_id()?;
                self.session
                    .ops_adapter
                    .active_operation_id_for_session(bridge_session_id)
                    .await
            }
        }
    }

    async fn bind_member_owner_context(
        &self,
        member_ref: &MemberRef,
        owner_bridge_session_id: SessionId,
        ops_registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<(), MobError> {
        match member_ref {
            MemberRef::BackendPeer {
                peer_id,
                address,
                session_id: None,
                ..
            } => {
                let operation_source = OperationSource::backend_peer(
                    meerkat_core::comms::PeerId::parse(peer_id).map_err(|error| {
                        MobError::Internal(format!(
                            "peer-only member operation source has invalid peer id '{peer_id}': {error}"
                        ))
                    })?,
                    meerkat_core::comms::PeerAddress::parse(address).map_err(|error| {
                        MobError::Internal(format!(
                            "peer-only member operation source has invalid address '{address}': {error}"
                        ))
                    })?,
                );
                let display_name = format!("mob_member/backend_peer/{peer_id}@{address}");
                self.session.ops_adapter.bind_member_registry(
                    member_ref,
                    owner_bridge_session_id,
                    ops_registry,
                    display_name.clone(),
                    operation_source,
                )?;
                let _ = self
                    .session
                    .ops_adapter
                    .mark_member_provisioned_for_member(member_ref, &display_name)
                    .await?;
                Ok(())
            }
            _ => {
                self.session
                    .bind_member_owner_context(member_ref, owner_bridge_session_id, ops_registry)
                    .await
            }
        }
    }

    async fn settle_session_ops_binding_for_explicit_resume_repoint(
        &self,
        superseded_session_id: &SessionId,
        successor_session_id: &SessionId,
    ) -> Result<(), MobError> {
        self.session
            .settle_session_ops_binding_for_explicit_resume_repoint(
                superseded_session_id,
                successor_session_id,
            )
            .await
    }

    async fn restore_member_owner_context_for_explicit_resume(
        &self,
        member_ref: &MemberRef,
        owner_bridge_session_id: SessionId,
        ops_registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<(), MobError> {
        match member_ref {
            // Peer-only members have no local session binding to retain;
            // they keep the exact peer-only bind path.
            MemberRef::BackendPeer {
                session_id: None, ..
            } => {
                self.bind_member_owner_context(member_ref, owner_bridge_session_id, ops_registry)
                    .await
            }
            _ => {
                self.session
                    .restore_member_owner_context_for_explicit_resume(
                        member_ref,
                        owner_bridge_session_id,
                        ops_registry,
                    )
                    .await
            }
        }
    }

    async fn bind_placed_member_owner_context_exact(
        &self,
        member_ref: &MemberRef,
        owner_bridge_session_id: SessionId,
        ops_registry: Arc<dyn OpsLifecycleRegistry>,
        display_name: String,
        provision_operation_id: OperationId,
        recovery_expectation: PlacedOperationRecoveryExpectation,
    ) -> Result<(), MobError> {
        let MemberRef::BackendPeer {
            peer_id,
            address,
            session_id: None,
            ..
        } = member_ref
        else {
            return Err(MobError::Internal(
                "exact placed operation binding requires a peer-shaped member without a local session alias"
                    .to_string(),
            ));
        };
        let operation_source = OperationSource::backend_peer(
            meerkat_core::comms::PeerId::parse(peer_id).map_err(|error| {
                MobError::Internal(format!(
                    "placed member operation source has invalid peer id '{peer_id}': {error}"
                ))
            })?,
            meerkat_core::comms::PeerAddress::parse(address).map_err(|error| {
                MobError::Internal(format!(
                    "placed member operation source has invalid address '{address}': {error}"
                ))
            })?,
        );
        super::ops_adapter::MobOpsAdapter::ensure_committed_placed_provision_operation_exact_for_recovery(
            ops_registry.as_ref(),
            &owner_bridge_session_id,
            &provision_operation_id,
            &display_name,
            recovery_expectation,
        )?;
        self.session
            .ops_adapter
            .bind_member_registry_for_exact_operation(
                member_ref,
                owner_bridge_session_id.clone(),
                ops_registry,
                display_name.clone(),
                operation_source,
                provision_operation_id.clone(),
            )?;
        self.session
            .ops_adapter
            .verify_running_placed_member_operation_exact(
                member_ref,
                &owner_bridge_session_id,
                &display_name,
                &provision_operation_id,
            )
            .await
    }

    async fn rearm_all_checkpointers(&self) {
        self.session.rearm_all_checkpointers().await;
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod bridge_rejection_tests {
    use super::{
        MultiBackendProvisioner, TRACKED_INPUT_CANCEL_BRIDGE_TIMEOUT,
        deliver_member_input_error_to_delivery_semantics, idempotent_bridge_resend_class,
        placed_route_session_matches_machine, plain_delivery_payload,
        validate_materialized_member_principal_disjointness, validate_placed_delivery_context_ids,
        validate_placed_plain_delivery_response, validate_tracked_input_cancel_response,
        validate_turn_directive_delivery_response,
    };
    use crate::MobError;
    use crate::runtime::bridge_protocol::{
        BridgeRejectionCause, SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
        decode_legacy_v1_raw_string_rejection,
    };

    #[test]
    fn tracked_input_cancel_transport_budget_exceeds_host_settle_budget() {
        assert!(
            TRACKED_INPUT_CANCEL_BRIDGE_TIMEOUT > std::time::Duration::from_secs(5),
            "the controller transport envelope must outlive the host's cancellation settle window"
        );
    }
    use serde_json::json;

    #[test]
    fn materialized_member_peer_must_be_distinct_from_host_and_supervisor() {
        validate_materialized_member_principal_disjointness(
            "mob/profile/member",
            "member-peer",
            "host-peer",
            "supervisor-peer",
        )
        .expect("distinct trust principals are valid");
        for (member_peer, expected) in [
            ("host-peer", "host-peer"),
            ("supervisor-peer", "supervisor-peer"),
        ] {
            let error = validate_materialized_member_principal_disjointness(
                "mob/profile/member",
                member_peer,
                "host-peer",
                "supervisor-peer",
            )
            .expect_err("member alias must fail closed");
            assert!(error.to_string().contains(expected));
        }
    }

    fn known_bridge_rejection_causes() -> &'static [(BridgeRejectionCause, &'static str)] {
        &[
            (BridgeRejectionCause::NotBound, "not_bound"),
            (BridgeRejectionCause::StaleSupervisor, "stale_supervisor"),
            (BridgeRejectionCause::SenderMismatch, "sender_mismatch"),
            (BridgeRejectionCause::AlreadyBound, "already_bound"),
            (
                BridgeRejectionCause::InvalidBootstrapToken,
                "invalid_bootstrap_token",
            ),
            (
                BridgeRejectionCause::UnsupportedProtocolVersion,
                "unsupported_protocol_version",
            ),
            (
                BridgeRejectionCause::InvalidSupervisorSpec,
                "invalid_supervisor_spec",
            ),
            (BridgeRejectionCause::InvalidPeerSpec, "invalid_peer_spec"),
            (BridgeRejectionCause::AddressMismatch, "address_mismatch"),
            (BridgeRejectionCause::Unsupported, "unsupported"),
            (BridgeRejectionCause::Internal, "internal"),
        ]
    }

    #[test]
    fn provisioner_decodes_typed_protocol_v2_bridge_rejection() {
        let value = json!({
            "result": "rejected",
            "cause": "not_bound",
            "reason": "bind required",
        });

        let rejection = MultiBackendProvisioner::bridge_rejection_reply(
            SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
            &value,
        )
        .expect("typed rejection should decode");

        assert_eq!(
            rejection.typed_cause(),
            Some(BridgeRejectionCause::NotBound)
        );
        assert_eq!(rejection.reason(), "bind required");
    }

    #[test]
    fn provisioner_does_not_promote_raw_string_as_protocol_v2_rejection() {
        let value = json!("legacy rejection");

        assert!(
            MultiBackendProvisioner::bridge_rejection_reply(
                SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
                &value,
            )
            .is_none()
        );
        let legacy = decode_legacy_v1_raw_string_rejection(&value)
            .expect("legacy raw string should decode only through the explicit v1 helper");
        assert_eq!(legacy.typed_cause(), None);
        assert!(legacy.is_legacy_v1_raw_string());
    }

    #[test]
    fn provisioner_bridge_rejection_error_preserves_each_known_typed_cause() {
        for (cause, wire_name) in known_bridge_rejection_causes() {
            let reason = format!("typed bridge rejection: {wire_name}");
            let value = json!({
                "result": "rejected",
                "cause": wire_name,
                "reason": reason,
            });
            let rejection = MultiBackendProvisioner::bridge_rejection_reply(
                SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
                &value,
            )
            .expect("typed rejection should decode");

            let error = MultiBackendProvisioner::bridge_rejection_error(rejection);

            match error {
                MobError::BridgeCommandRejected {
                    cause: actual,
                    reason: actual_reason,
                } => {
                    assert_eq!(actual, *cause);
                    assert_eq!(actual_reason, reason);
                }
                other => panic!("expected typed bridge rejection error, got {other:?}"),
            }
        }
    }

    #[test]
    fn provisioner_legacy_bridge_rejection_error_stays_untyped() {
        let value = json!("legacy rejection");
        let legacy = decode_legacy_v1_raw_string_rejection(&value)
            .expect("legacy raw string should decode only through the explicit v1 helper");

        let error = MultiBackendProvisioner::bridge_rejection_error(legacy);

        assert!(matches!(
            error,
            MobError::WiringError(reason) if reason == "legacy rejection"
        ));
    }

    #[test]
    fn deliver_member_input_proven_pre_admission_rejections_are_certified_no_effect() {
        let causes = [
            BridgeRejectionCause::NotBound,
            BridgeRejectionCause::StaleSupervisor,
            BridgeRejectionCause::SenderMismatch,
            BridgeRejectionCause::InvalidSupervisorSpec,
            BridgeRejectionCause::Unsupported,
        ];

        for cause in causes {
            let expected_unsupported = matches!(
                cause,
                BridgeRejectionCause::UnsupportedProtocolVersion
                    | BridgeRejectionCause::Unsupported
            );
            let expected_detail = serde_json::to_string(&cause).expect("wire cause serializes");
            let translated =
                deliver_member_input_error_to_delivery_semantics(MobError::BridgeCommandRejected {
                    cause,
                    reason: "receiver rejected before admission".to_string(),
                });
            match translated {
                MobError::BridgeDeliveryRejected { cause, reason } => {
                    assert_eq!(reason, "receiver rejected before admission");
                    match cause.as_ref() {
                        super::super::bridge_protocol::BridgeDeliveryRejectionCause::TurnDirectiveUnsupported {
                            detail,
                        } if expected_unsupported => assert!(detail.contains(&expected_detail)),
                        super::super::bridge_protocol::BridgeDeliveryRejectionCause::Internal {
                            detail,
                        } if !expected_unsupported => assert!(detail.contains(&expected_detail)),
                        other => panic!(
                            "unexpected delivery semantic for outer cause {expected_detail}: {other:?}"
                        ),
                    }
                }
                other => panic!("command rejection was not translated: {other:?}"),
            }
        }
    }

    #[test]
    fn deliver_member_input_old_protocol_rejection_is_certified_no_effect() {
        let translated =
            deliver_member_input_error_to_delivery_semantics(MobError::BridgeCommandRejected {
                cause: BridgeRejectionCause::UnsupportedProtocolVersion,
                reason: "V4 payload is unsupported".to_string(),
            });
        assert!(matches!(
            translated,
            MobError::BridgeDeliveryRejected {
                cause,
                reason,
            } if matches!(
                cause.as_ref(),
                super::super::bridge_protocol::BridgeDeliveryRejectionCause::TurnDirectiveUnsupported { .. }
            ) && reason == "V4 payload is unsupported"
        ));
    }

    #[test]
    fn deliver_member_input_ambiguous_outer_rejections_stay_ambiguous() {
        for cause in [
            BridgeRejectionCause::Internal,
            BridgeRejectionCause::Unavailable,
            BridgeRejectionCause::LiveTransportUnavailable,
            BridgeRejectionCause::StaleFence,
            BridgeRejectionCause::AlreadyBound,
            BridgeRejectionCause::CapabilityMissing {
                capability: "directed_turns".to_string(),
            },
        ] {
            let expected = cause.clone();
            assert!(matches!(
                deliver_member_input_error_to_delivery_semantics(
                    MobError::BridgeCommandRejected {
                        cause,
                        reason: "effect status is not certified".to_string(),
                    }
                ),
                MobError::BridgeCommandRejected { cause, reason }
                    if cause == expected && reason == "effect status is not certified"
            ));
        }
    }

    #[test]
    fn deliver_member_input_unavailable_is_resend_class_but_not_no_effect_proof() {
        let unavailable = MobError::BridgeCommandRejected {
            cause: BridgeRejectionCause::Unavailable,
            reason: "temporarily unavailable".to_string(),
        };
        assert!(
            idempotent_bridge_resend_class(&unavailable),
            "the first Unavailable reply still causes the exact one resend"
        );
        assert!(matches!(
            deliver_member_input_error_to_delivery_semantics(unavailable),
            MobError::BridgeCommandRejected {
                cause: BridgeRejectionCause::Unavailable,
                ..
            }
        ));
    }

    #[test]
    fn turn_directive_response_rejects_mismatched_request_id() {
        let response = super::super::bridge_protocol::BridgeDeliveryResponse {
            input_id: "other".to_string(),
            canonical_input_id: Some("canonical".to_string()),
            outcome: super::super::bridge_protocol::BridgeDeliveryOutcome::Accepted,
        };
        assert!(matches!(
            validate_turn_directive_delivery_response("requested", &response),
            Err(MobError::Internal(reason))
                if reason.contains("malformed authenticated turn-directive response")
        ));
    }

    #[test]
    fn turn_directive_response_rejects_missing_or_inconsistent_canonical_id() {
        let accepted = super::super::bridge_protocol::BridgeDeliveryResponse {
            input_id: "requested".to_string(),
            canonical_input_id: None,
            outcome: super::super::bridge_protocol::BridgeDeliveryOutcome::Accepted,
        };
        assert!(validate_turn_directive_delivery_response("requested", &accepted).is_err());

        let accepted_wrong_canonical = super::super::bridge_protocol::BridgeDeliveryResponse {
            input_id: "requested".to_string(),
            canonical_input_id: Some("unrelated".to_string()),
            outcome: super::super::bridge_protocol::BridgeDeliveryOutcome::Accepted,
        };
        assert!(
            validate_turn_directive_delivery_response("requested", &accepted_wrong_canonical)
                .is_err()
        );

        let deduplicated = super::super::bridge_protocol::BridgeDeliveryResponse {
            input_id: "requested".to_string(),
            canonical_input_id: Some("wrong".to_string()),
            outcome: super::super::bridge_protocol::BridgeDeliveryOutcome::Deduplicated {
                existing_input_id: "canonical".to_string(),
            },
        };
        assert!(validate_turn_directive_delivery_response("requested", &deduplicated).is_err());

        let deduplicated_alias = super::super::bridge_protocol::BridgeDeliveryResponse {
            input_id: "requested".to_string(),
            canonical_input_id: Some("unrelated".to_string()),
            outcome: super::super::bridge_protocol::BridgeDeliveryOutcome::Deduplicated {
                existing_input_id: "unrelated".to_string(),
            },
        };
        assert!(
            validate_turn_directive_delivery_response("requested", &deduplicated_alias).is_err()
        );

        let rejected = super::super::bridge_protocol::BridgeDeliveryResponse {
            input_id: "requested".to_string(),
            canonical_input_id: Some("contradictory".to_string()),
            outcome: super::super::bridge_protocol::BridgeDeliveryOutcome::Rejected {
                cause: super::super::bridge_protocol::BridgeDeliveryRejectionCause::NotReady {
                    state: super::super::bridge_protocol::BridgeMemberRuntimeState::Idle,
                },
                reason: "not accepted".to_string(),
            },
        };
        assert!(validate_turn_directive_delivery_response("requested", &rejected).is_err());
    }

    #[test]
    fn placed_plain_delivery_accept_and_dedup_preserve_stable_payload_uuid() {
        let input_id = uuid::Uuid::new_v4().to_string();
        let accepted = super::super::bridge_protocol::BridgeDeliveryResponse {
            input_id: input_id.clone(),
            canonical_input_id: Some(input_id.clone()),
            outcome: super::super::bridge_protocol::BridgeDeliveryOutcome::Accepted,
        };
        validate_placed_plain_delivery_response(&input_id, &accepted)
            .expect("first accepted response retains the payload UUID");

        // This is the response to the byte-identical resend after the first
        // response was lost. It must address the same runtime input/waiter.
        let deduplicated = super::super::bridge_protocol::BridgeDeliveryResponse {
            input_id: input_id.clone(),
            canonical_input_id: Some(input_id.clone()),
            outcome: super::super::bridge_protocol::BridgeDeliveryOutcome::Deduplicated {
                existing_input_id: input_id.clone(),
            },
        };
        validate_placed_plain_delivery_response(&input_id, &deduplicated)
            .expect("deduplicated retry retains the same payload UUID");

        let wrong = super::super::bridge_protocol::BridgeDeliveryResponse {
            input_id: input_id.clone(),
            canonical_input_id: Some(uuid::Uuid::new_v4().to_string()),
            outcome: super::super::bridge_protocol::BridgeDeliveryOutcome::Accepted,
        };
        assert!(validate_placed_plain_delivery_response(&input_id, &wrong).is_err());
    }

    #[test]
    fn placed_route_session_defers_to_machine_authority_when_route_is_sessionless() {
        assert!(placed_route_session_matches_machine(
            None,
            "machine-session"
        ));
    }

    #[test]
    fn placed_route_session_rejects_a_present_conflicting_session() {
        let route_session = meerkat_core::types::SessionId::new();
        assert!(!placed_route_session_matches_machine(
            Some(&route_session),
            "different-machine-session",
        ));
    }

    #[test]
    fn tracked_cancel_response_is_exact_to_residency_key_and_terminal() {
        let expected_member = super::super::bridge_protocol::BridgeMemberIncarnation {
            mob_id: "mob-1".to_string(),
            agent_identity: "worker-1".to_string(),
            host_id: "host-a".to_string(),
            binding_generation: 2,
            member_session_id: "session-a".to_string(),
            generation: 3,
            fence_token: 4,
        };
        let input_id = uuid::Uuid::from_u128(301).to_string();
        let exact = super::super::bridge_protocol::BridgeTrackedInputCancelResponse {
            expected_member: expected_member.clone(),
            input_id: input_id.clone(),
            outcome: super::super::bridge_protocol::BridgeTrackedInputCancelOutcome::Terminal {
                record: super::super::bridge_protocol::BridgeTurnOutcomeRecord {
                    input_id: input_id.clone(),
                    generation: expected_member.generation,
                    fence_token: expected_member.fence_token,
                    terminal_seq: 9,
                    bounded_result: None,
                    outcome:
                        super::super::bridge_protocol::WireFlowTurnOutcome::InteractionComplete,
                },
            },
        };
        validate_tracked_input_cancel_response(&expected_member, &input_id, &exact)
            .expect("exact tracked cancellation response validates");

        let moved = super::super::bridge_protocol::BridgeTrackedInputCancelResponse {
            expected_member: super::super::bridge_protocol::BridgeMemberIncarnation {
                member_session_id: "session-b".to_string(),
                ..expected_member.clone()
            },
            ..exact.clone()
        };
        assert!(
            validate_tracked_input_cancel_response(&expected_member, &input_id, &moved).is_err()
        );

        let crossed_terminal = super::super::bridge_protocol::BridgeTrackedInputCancelResponse {
            outcome: super::super::bridge_protocol::BridgeTrackedInputCancelOutcome::Terminal {
                record: super::super::bridge_protocol::BridgeTurnOutcomeRecord {
                    input_id: uuid::Uuid::from_u128(302).to_string(),
                    generation: expected_member.generation,
                    fence_token: expected_member.fence_token,
                    terminal_seq: 9,
                    bounded_result: None,
                    outcome:
                        super::super::bridge_protocol::WireFlowTurnOutcome::InteractionComplete,
                },
            },
            ..exact
        };
        assert!(
            validate_tracked_input_cancel_response(&expected_member, &input_id, &crossed_terminal,)
                .is_err()
        );
    }

    #[test]
    fn placed_delivery_payload_preserves_objective_incarnation_and_tracking() {
        let objective_id = meerkat_core::interaction::ObjectiveId::new();
        let input_id = uuid::Uuid::new_v4().to_string();
        let expected_member = super::super::bridge_protocol::BridgeMemberIncarnation {
            mob_id: "mob-1".to_string(),
            agent_identity: "worker-1".to_string(),
            host_id: "host-b".to_string(),
            binding_generation: 7,
            member_session_id: "session-1".to_string(),
            generation: 2,
            fence_token: 3,
        };
        let placed = super::PlacedTurnDeliveryContext {
            input_id: input_id.clone(),
            transcript_interaction_id: Some(input_id),
            expected_member: expected_member.clone(),
            outcome_tracking: Some(
                super::super::bridge_protocol::BridgeOutcomeTracking::Interaction,
            ),
            bounded_result_spec: None,
        };
        let request = meerkat_core::service::StartTurnRequest {
            injected_context: Vec::new(),
            prompt: meerkat_core::types::ContentInput::Text("kickoff".to_string()),
            system_prompt: None,
            event_tx: None,
            runtime: meerkat_core::service::StartTurnRuntimeSemantics::runtime_metadata(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    transcript_identity: meerkat_core::types::TranscriptMessageIdentity {
                        realtime_origin: None,
                        interaction_id: None,
                        run_id: None,
                        objective_id: Some(objective_id),
                        turn_input: None,
                        requester: None,
                    },
                    ..Default::default()
                },
            ),
        };

        let payload = plain_delivery_payload(
            super::super::bridge_protocol::BridgePeerSpec {
                name: "supervisor".to_string(),
                peer_id: uuid::Uuid::new_v4().to_string(),
                address: "inproc://supervisor".to_string(),
                pubkey: [9; 32],
            },
            11,
            super::super::bridge_protocol::BridgeProtocolVersion::V4,
            placed.input_id.clone(),
            placed.transcript_interaction_id.clone(),
            Some(expected_member.clone()),
            placed.outcome_tracking,
            None,
            &request,
        );

        assert_eq!(payload.objective_id, Some(objective_id));
        assert_eq!(payload.input_id, placed.input_id);
        assert_eq!(
            payload.transcript_interaction_id,
            placed.transcript_interaction_id
        );
        assert_eq!(payload.expected_member, Some(expected_member));
        assert_eq!(
            payload.outcome_tracking,
            Some(super::super::bridge_protocol::BridgeOutcomeTracking::Interaction)
        );
        assert_eq!(payload.epoch, 11);
        assert_eq!(
            payload.protocol_version,
            super::super::bridge_protocol::BridgeProtocolVersion::V4
        );
        assert!(payload.turn.is_none());
    }

    #[test]
    fn placed_delivery_context_rejects_invalid_or_split_terminal_identity() {
        let input_id = uuid::Uuid::new_v4().to_string();
        let base = super::PlacedTurnDeliveryContext {
            input_id: input_id.clone(),
            transcript_interaction_id: Some(input_id),
            expected_member: super::super::bridge_protocol::BridgeMemberIncarnation {
                mob_id: "mob".to_string(),
                agent_identity: "worker".to_string(),
                host_id: "host".to_string(),
                binding_generation: 1,
                member_session_id: "session".to_string(),
                generation: 1,
                fence_token: 1,
            },
            outcome_tracking: Some(
                super::super::bridge_protocol::BridgeOutcomeTracking::Interaction,
            ),
            bounded_result_spec: None,
        };
        validate_placed_delivery_context_ids(&base).expect("exact tracked identity validates");

        let split = super::PlacedTurnDeliveryContext {
            transcript_interaction_id: Some(uuid::Uuid::new_v4().to_string()),
            ..base.clone()
        };
        assert!(validate_placed_delivery_context_ids(&split).is_err());

        let nil = super::PlacedTurnDeliveryContext {
            input_id: uuid::Uuid::nil().to_string(),
            transcript_interaction_id: Some(uuid::Uuid::nil().to_string()),
            ..base.clone()
        };
        assert!(validate_placed_delivery_context_ids(&nil).is_err());

        let admission_without_caller_id = super::PlacedTurnDeliveryContext {
            input_id: uuid::Uuid::new_v4().to_string(),
            transcript_interaction_id: None,
            outcome_tracking: None,
            ..base
        };
        validate_placed_delivery_context_ids(&admission_without_caller_id)
            .expect("untracked admission may preserve absent transcript identity");
    }
}

#[cfg(any(feature = "runtime-adapter", test))]
#[allow(clippy::too_many_arguments)]
fn plain_delivery_payload(
    supervisor: super::bridge_protocol::BridgePeerSpec,
    epoch: u64,
    protocol_version: super::bridge_protocol::BridgeProtocolVersion,
    input_id: String,
    transcript_interaction_id: Option<String>,
    expected_member: Option<super::bridge_protocol::BridgeMemberIncarnation>,
    outcome_tracking: Option<super::bridge_protocol::BridgeOutcomeTracking>,
    bounded_result_spec: Option<super::bridge_protocol::BridgeBoundedResultSpec>,
    req: &StartTurnRequest,
) -> super::bridge_protocol::BridgeDeliveryPayload {
    super::bridge_protocol::BridgeDeliveryPayload {
        supervisor,
        epoch,
        protocol_version,
        input_id,
        transcript_interaction_id,
        content: req.prompt.clone(),
        handling_mode: req.runtime.handling_mode,
        objective_id: turn_request_objective_id(req),
        system_prompt: req.system_prompt.clone(),
        expected_member,
        injected_context: req.injected_context.clone(),
        transient_turn_context: req
            .runtime
            .turn_metadata
            .as_ref()
            .and_then(|metadata| metadata.transient_turn_context.clone()),
        turn: None,
        outcome_tracking,
        bounded_result_spec,
    }
}

#[cfg(any(feature = "runtime-adapter", test))]
fn turn_request_objective_id(
    req: &StartTurnRequest,
) -> Option<meerkat_core::interaction::ObjectiveId> {
    req.runtime
        .turn_metadata
        .as_ref()
        .and_then(|metadata| metadata.transcript_identity.objective_id)
}

#[cfg(any(feature = "runtime-adapter", test))]
fn placed_route_session_matches_machine(
    route_session_id: Option<&SessionId>,
    machine_session_id: &str,
) -> bool {
    route_session_id.is_none_or(|session_id| session_id.to_string() == machine_session_id)
}

#[cfg(any(feature = "runtime-adapter", test))]
fn validate_placed_delivery_context_ids(
    placed: &PlacedTurnDeliveryContext,
) -> Result<(), MobError> {
    let input_id = uuid::Uuid::parse_str(&placed.input_id)
        .map_err(|_| MobError::Internal("placed delivery input_id is not a UUID".to_string()))?;
    if input_id.is_nil() || input_id.to_string() != placed.input_id {
        return Err(MobError::Internal(
            "placed delivery input_id must be a canonical non-nil UUID".to_string(),
        ));
    }

    if let Some(transcript_id) = placed.transcript_interaction_id.as_deref() {
        let parsed = uuid::Uuid::parse_str(transcript_id).map_err(|_| {
            MobError::Internal(
                "placed delivery transcript_interaction_id is not a UUID".to_string(),
            )
        })?;
        if parsed.is_nil() || parsed.to_string() != transcript_id {
            return Err(MobError::Internal(
                "placed delivery transcript_interaction_id must be a canonical non-nil UUID"
                    .to_string(),
            ));
        }
    }

    if placed.outcome_tracking == Some(super::bridge_protocol::BridgeOutcomeTracking::Interaction)
        && placed.transcript_interaction_id.as_deref() != Some(placed.input_id.as_str())
    {
        return Err(MobError::Internal(
            "tracked placed completion requires transcript_interaction_id to equal input_id"
                .to_string(),
        ));
    }
    Ok(())
}

#[cfg(any(feature = "runtime-adapter", test))]
fn validate_tracked_input_cancel_response(
    expected_member: &super::bridge_protocol::BridgeMemberIncarnation,
    input_id: &str,
    response: &super::bridge_protocol::BridgeTrackedInputCancelResponse,
) -> Result<(), MobError> {
    if response.expected_member != *expected_member || response.input_id != input_id {
        return Err(MobError::Internal(format!(
            "tracked input cancellation reply changed its exact residency/key: expected {expected_member:?}/{input_id}, got {:?}/{}",
            response.expected_member, response.input_id
        )));
    }
    if let super::bridge_protocol::BridgeTrackedInputCancelOutcome::Terminal { record } =
        &response.outcome
        && (record.input_id != input_id
            || record.generation != expected_member.generation
            || record.fence_token != expected_member.fence_token)
    {
        return Err(MobError::Internal(
            "tracked input cancellation terminal does not match the exact residency/key"
                .to_string(),
        ));
    }
    Ok(())
}

#[cfg(any(feature = "runtime-adapter", test))]
fn validate_turn_directive_delivery_response(
    requested_input_id: &str,
    response: &super::bridge_protocol::BridgeDeliveryResponse,
) -> Result<(), MobError> {
    let malformed = |detail: String| {
        MobError::Internal(format!(
            "malformed authenticated turn-directive response: {detail}"
        ))
    };
    if response.input_id != requested_input_id {
        return Err(malformed(format!(
            "response input_id '{}' does not match request '{}'",
            response.input_id, requested_input_id
        )));
    }
    match &response.outcome {
        super::bridge_protocol::BridgeDeliveryOutcome::Accepted => {
            if response.canonical_input_id.as_deref() != Some(requested_input_id) {
                return Err(malformed(format!(
                    "Accepted canonical_input_id {:?} does not match requested input_id '{requested_input_id}'",
                    response.canonical_input_id
                )));
            }
        }
        super::bridge_protocol::BridgeDeliveryOutcome::Deduplicated { existing_input_id } => {
            if response.canonical_input_id.as_deref() != Some(requested_input_id)
                || existing_input_id != requested_input_id
            {
                return Err(malformed(format!(
                    "Deduplicated ids canonical={:?}, existing='{}' do not both match requested input_id '{requested_input_id}'",
                    response.canonical_input_id, existing_input_id,
                )));
            }
        }
        super::bridge_protocol::BridgeDeliveryOutcome::Rejected { .. } => {
            if response.canonical_input_id.is_some() {
                return Err(malformed(
                    "Rejected response included canonical_input_id".to_string(),
                ));
            }
        }
    }
    Ok(())
}

/// A spawn's materialize ack answers the launch it was sent: a `Fresh`
/// launch acks `Fresh`, a `Resume` launch acks a resumed outcome, and the
/// adopted first turn is reported exactly when the request asked for it.
#[cfg(feature = "runtime-adapter")]
fn validate_materialized_launch_ack(
    peer_name: &str,
    resume_launch: bool,
    report_adopted_first_turn: bool,
    ack: &super::bridge_protocol::BridgeMaterializedResponse,
) -> Result<(), MobError> {
    let resumed = match ack.launch_outcome {
        super::bridge_protocol::MaterializeLaunchOutcome::Fresh => false,
        super::bridge_protocol::MaterializeLaunchOutcome::ResumedLive
        | super::bridge_protocol::MaterializeLaunchOutcome::ResumedFromSnapshot => true,
    };
    if resumed != resume_launch {
        return Err(MobError::WiringError(format!(
            "materialize ack for '{peer_name}' reports launch outcome {:?} for a {} launch",
            ack.launch_outcome,
            if resume_launch { "Resume" } else { "Fresh" }
        )));
    }
    match (report_adopted_first_turn, ack.adopted_first_turn) {
        (true, None) => Err(MobError::WiringError(format!(
            "materialize ack for '{peer_name}' omits the adopted first turn its request asked \
             for"
        ))),
        (false, Some(_)) => Err(MobError::WiringError(format!(
            "materialize ack for '{peer_name}' reports an adopted first turn its request did \
             not ask for"
        ))),
        _ => Ok(()),
    }
}

#[cfg(any(feature = "runtime-adapter", test))]
fn validate_placed_plain_delivery_response(
    requested_input_id: &str,
    response: &super::bridge_protocol::BridgeDeliveryResponse,
) -> Result<(), MobError> {
    validate_turn_directive_delivery_response(requested_input_id, response)?;
    let malformed = |detail: String| {
        MobError::Internal(format!(
            "malformed authenticated placed-turn response: {detail}"
        ))
    };
    match &response.outcome {
        super::bridge_protocol::BridgeDeliveryOutcome::Accepted => {
            if response.canonical_input_id.as_deref() != Some(requested_input_id) {
                return Err(malformed(format!(
                    "accepted canonical_input_id {:?} does not match stable payload input_id '{requested_input_id}'",
                    response.canonical_input_id
                )));
            }
        }
        super::bridge_protocol::BridgeDeliveryOutcome::Deduplicated { existing_input_id } => {
            if existing_input_id != requested_input_id {
                return Err(malformed(format!(
                    "deduplicated existing_input_id '{existing_input_id}' does not match stable payload input_id '{requested_input_id}'"
                )));
            }
        }
        super::bridge_protocol::BridgeDeliveryOutcome::Rejected { .. } => {}
    }
    Ok(())
}

/// ADJ-4 transient class: send-timeout and wire `Unavailable` only.
#[cfg(any(feature = "runtime-adapter", test))]
fn idempotent_bridge_resend_class(error: &MobError) -> bool {
    matches!(
        error,
        MobError::BridgeRequestTimedOut { .. }
            | MobError::BridgeCommandRejected {
                cause: super::bridge_protocol::BridgeRejectionCause::Unavailable,
                ..
            }
    )
}

/// Only a positive set of outer `BridgeReply::Rejected` causes proves that
/// `DeliverMemberInput` stopped before member-input admission. Their receiver
/// producers live exclusively in command decoding or supervisor admission:
/// old-protocol/invalid-command rejection and bound-supervisor parse/auth/phase
/// rejection. Translate those onto the delivery carrier so the controller may
/// close Pending custody as certified no-effect.
///
/// Outer `Internal` is deliberately not sufficient proof: the tracked receiver
/// uses it both before admission and after a runtime accept whose durable effect
/// may already exist. `Unavailable` still triggers ADJ-4's one exact resend,
/// but neither the first nor second reply certifies effect status. Unknown or
/// command-specific causes likewise stay raw/ambiguous rather than gaining
/// no-effect semantics by accident.
#[cfg(any(feature = "runtime-adapter", test))]
fn deliver_member_input_error_to_delivery_semantics(error: MobError) -> MobError {
    match error {
        MobError::BridgeCommandRejected { cause, reason }
            if matches!(
                cause,
                super::bridge_protocol::BridgeRejectionCause::NotBound
                    | super::bridge_protocol::BridgeRejectionCause::StaleSupervisor
                    | super::bridge_protocol::BridgeRejectionCause::SenderMismatch
                    | super::bridge_protocol::BridgeRejectionCause::UnsupportedProtocolVersion
                    | super::bridge_protocol::BridgeRejectionCause::InvalidSupervisorSpec
                    | super::bridge_protocol::BridgeRejectionCause::Unsupported
            ) =>
        {
            let cause_detail = serde_json::to_string(&cause)
                .unwrap_or_else(|_| format!("unserializable:{cause:?}"));
            let delivery_cause = match cause {
                super::bridge_protocol::BridgeRejectionCause::UnsupportedProtocolVersion
                | super::bridge_protocol::BridgeRejectionCause::Unsupported => {
                    super::bridge_protocol::BridgeDeliveryRejectionCause::TurnDirectiveUnsupported {
                        detail: format!(
                            "command-level DeliverMemberInput rejection before admission: {cause_detail}"
                        ),
                    }
                }
                _ => super::bridge_protocol::BridgeDeliveryRejectionCause::Internal {
                    detail: format!(
                        "command-level DeliverMemberInput rejection before admission: {cause_detail}"
                    ),
                },
            };
            MobError::BridgeDeliveryRejected {
                cause: Box::new(delivery_cause),
                reason,
            }
        }
        other => other,
    }
}

#[cfg(any(feature = "runtime-adapter", test))]
fn validate_materialized_member_principal_disjointness(
    peer_name: &str,
    member_peer_id: &str,
    host_peer_id: &str,
    supervisor_peer_id: &str,
) -> Result<(), MobError> {
    if member_peer_id == host_peer_id || member_peer_id == supervisor_peer_id {
        return Err(MobError::WiringError(format!(
            "materialize ack for '{peer_name}' aliases host/supervisor trust principal '{member_peer_id}'"
        )));
    }
    Ok(())
}

/// Decode an `ed25519:<base64>` member pubkey into its 32 raw bytes,
/// rejecting the zero key (fail closed — a zero-key member could never be
/// trust-validated).
#[cfg(feature = "runtime-adapter")]
fn decode_ack_member_pubkey(pubkey: &str) -> Result<[u8; 32], MobError> {
    let encoded = pubkey.strip_prefix("ed25519:").ok_or_else(|| {
        MobError::WiringError(format!(
            "materialize ack member_pubkey '{pubkey}' is not ed25519-prefixed"
        ))
    })?;
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let value_of = |c: u8| -> Result<u32, MobError> {
        ALPHABET
            .iter()
            .position(|&a| a == c)
            .map(|v| v as u32)
            .ok_or_else(|| {
                MobError::WiringError(
                    "materialize ack member_pubkey carries a non-base64 character".to_string(),
                )
            })
    };
    let stripped: Vec<u8> = encoded.bytes().filter(|&c| c != b'=').collect();
    let mut bytes = Vec::with_capacity(32);
    for chunk in stripped.chunks(4) {
        let mut n: u32 = 0;
        for (i, &c) in chunk.iter().enumerate() {
            n |= value_of(c)? << (18 - 6 * i as u32);
        }
        for i in 0..chunk.len().saturating_sub(1) {
            bytes.push(((n >> (16 - 8 * i as u32)) & 0xff) as u8);
        }
    }
    let bytes: [u8; 32] = bytes.try_into().map_err(|_| {
        MobError::WiringError("materialize ack member_pubkey is not 32 bytes".to_string())
    })?;
    if bytes == [0u8; 32] {
        return Err(MobError::WiringError(
            "materialize ack member_pubkey is the zero key".to_string(),
        ));
    }
    Ok(bytes)
}

#[cfg(all(test, feature = "runtime-adapter"))]
#[allow(clippy::expect_used)]
mod turn_reasoning_effort_reconfigure_tests {
    use super::runtime_llm_reconfigure_request_from_primitive;
    use meerkat_core::lifecycle::run_primitive::{
        RunApplyBoundary, RunPrimitive, RuntimeTurnMetadata, StagedRunInput, TurnMetadataOverride,
    };
    use meerkat_core::model_profile::capabilities::EffortLevel;

    fn primitive(metadata: RuntimeTurnMetadata) -> RunPrimitive {
        RunPrimitive::StagedInput(StagedRunInput {
            boundary: RunApplyBoundary::RunStart,
            appends: Vec::new(),
            contributing_input_ids: Vec::new(),
            turn_metadata: Some(metadata),
        })
    }

    /// A member turn whose metadata names only the reasoning effort level
    /// asks for an LLM reconfigure, and the request carries the level as the
    /// turn gave it (set or clear). A turn that names no identity field asks
    /// for none.
    #[test]
    fn turn_reasoning_effort_reaches_the_member_reconfigure_request() {
        for level in [
            TurnMetadataOverride::Set(EffortLevel::High),
            TurnMetadataOverride::Clear,
        ] {
            let request =
                runtime_llm_reconfigure_request_from_primitive(&primitive(RuntimeTurnMetadata {
                    reasoning_effort: Some(level.clone()),
                    ..Default::default()
                }))
                .expect("a turn that names only the level asks for a reconfigure");
            assert_eq!(request.reasoning_effort, Some(level));
            assert_eq!(request.model, None);
            assert_eq!(request.provider_params, None);
        }
        assert_eq!(
            runtime_llm_reconfigure_request_from_primitive(&primitive(
                RuntimeTurnMetadata::default()
            )),
            None
        );
        // A resumed run continues under the identity its first dispatch
        // applied: no second reconfigure, with or without the level.
        assert_eq!(
            runtime_llm_reconfigure_request_from_primitive(&primitive(RuntimeTurnMetadata {
                reasoning_effort: Some(TurnMetadataOverride::Set(EffortLevel::High)),
                execution_kind: Some(meerkat_core::lifecycle::RuntimeExecutionKind::ResumeRun),
                ..Default::default()
            })),
            None
        );
    }

    /// A member turn whose reconfiguration was refused for its reasoning
    /// effort level fails with the typed refusal as its reason (a refusal
    /// that names no route crosses unchanged), under the message that names
    /// the member session; any other reconfiguration failure carries no
    /// reason.
    #[test]
    fn a_refused_member_reconfigure_keeps_its_typed_reason() {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;
        use meerkat_runtime::RuntimeDriverError;

        for document in [
            serde_json::json!({
                "requested": "max", "provider": "anthropic", "model": "claude-opus-4-5",
                "route": {"backend": "anthropic_api", "api": "messages"},
                "reason": "unsupported_level", "supported": ["low", "medium", "high"],
                "facts": "catalog",
            }),
            serde_json::json!({
                "requested": "high", "provider": "other", "model": "custom-model-1",
                "route": null,
                "reason": "supported_levels_unknown", "supported": null, "facts": null,
            }),
        ] {
            let refusal: meerkat_core::ReasoningEffortRefusal =
                serde_json::from_value(document).expect("a refusal document reads");
            let failure = super::member_reconfigure_apply_failure(
                "failed to reconfigure member session 's' LLM identity".to_string(),
                &RuntimeDriverError::ReasoningEffortRefused(Box::new(refusal.clone())),
            );
            let cause = failure.apply_failure_cause();
            assert_eq!(cause.kind, CoreApplyFailureCauseKind::RuntimeTurn);
            assert_eq!(
                cause.message(),
                "failed to reconfigure member session 's' LLM identity"
            );
            assert_eq!(
                cause.reason(),
                Some(
                    &meerkat_core::event::AgentErrorReason::ReasoningEffortRefused {
                        refusal: Box::new(refusal.clone()),
                    }
                )
            );
        }

        let other = super::member_reconfigure_apply_failure(
            "failed to reconfigure member session 's' LLM identity".to_string(),
            &RuntimeDriverError::ValidationFailed {
                reason: "provider override requires model".to_string(),
            },
        );
        let cause = other.apply_failure_cause();
        assert_eq!(cause.kind, CoreApplyFailureCauseKind::RuntimeTurn);
        assert_eq!(cause.reason(), None);
    }
}
