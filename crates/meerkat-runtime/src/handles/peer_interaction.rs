//! Runtime impl of [`meerkat_core::handles::PeerInteractionHandle`] (W1-A).
//!
//! Routes peer request/response lifecycle events into the session's
//! MeerkatMachine DSL (`pending_peer_requests` / `inbound_peer_requests`
//! substate maps) and fans the emitted `PeerInteractionCleanup` effects
//! out to the installed shell-side observer, so the subscriber / stream
//! registries update causally — the map is a strict projection of DSL
//! truth, not shadow state that happens to be updated lexically near each
//! terminal transition.

use std::sync::{Arc, RwLock, Weak};

use meerkat_core::handles::{
    DslTransitionError, PeerInteractionCleanupObserver, PeerInteractionHandle,
    PeerTerminalDisposition as CorePeerDisposition,
};
use meerkat_core::interaction::{TerminalDisposition, TerminalityClass};
use meerkat_core::peer_correlation::{
    InboundPeerRequestState as CoreInboundState, OutboundPeerRequestState as CoreOutboundState,
    PeerCorrelationId, PeerResponseAddresseeVerdict,
};
use meerkat_core::types::HandlingMode;

use super::HandleDslAuthority;
use crate::meerkat_machine::dsl as mm_dsl;

/// Runtime-backed [`PeerInteractionHandle`] impl.
///
/// Every trait method routes to the corresponding DSL input on the session's
/// shared MeerkatMachine authority. After the transition lands, emitted
/// effects are scanned for `PeerInteractionCleanup` and dispatched to the
/// installed [`PeerInteractionCleanupObserver`] (if any) — closing the
/// "terminal transition → effect → shell projection cleanup" loop.
///
/// The cleanup observer is held as a `Weak` reference. In production the
/// observer is the session's `CommsRuntime`, which in turn holds a strong
/// `Arc<dyn PeerInteractionHandle>` to this struct; storing the observer
/// strongly would create a cycle that prevents `CommsRuntime::drop` from
/// firing on session teardown (dropped listeners, leaked session-identity
/// claims, zombie `InprocRegistry` entries). `Weak` breaks the cycle —
/// once the runtime drops, `upgrade()` returns `None` and subsequent
/// effect dispatches become no-ops, which is the desired semantics
/// post-teardown.
pub struct RuntimePeerInteractionHandle {
    dsl: Arc<HandleDslAuthority>,
    cleanup_observer: RwLock<Option<Weak<dyn PeerInteractionCleanupObserver>>>,
}

impl std::fmt::Debug for RuntimePeerInteractionHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let observer_tag = self
            .cleanup_observer
            .read()
            .ok()
            .as_deref()
            .and_then(|o| o.as_ref().map(|_| "<observer>"));
        f.debug_struct("RuntimePeerInteractionHandle")
            .field("dsl", &self.dsl)
            .field("cleanup_observer", &observer_tag)
            .finish()
    }
}

impl RuntimePeerInteractionHandle {
    /// Construct a handle backed by the session's shared DSL authority.
    pub fn new(dsl: Arc<HandleDslAuthority>) -> Self {
        Self {
            dsl,
            cleanup_observer: RwLock::new(None),
        }
    }

    /// Construct a handle backed by an ephemeral DSL authority (tests /
    /// legacy recovery paths).
    pub fn ephemeral() -> Self {
        Self::new(Arc::new(HandleDslAuthority::ephemeral()))
    }

    fn apply_input_and_dispatch_cleanup(
        &self,
        input: mm_dsl::MeerkatMachineInput,
        context: &'static str,
    ) -> Result<(), DslTransitionError> {
        // Sample the cleanup observer slot UNDER the DSL lock so any
        // concurrent `install_cleanup_observer` is totally ordered vs
        // this transition (same pattern as `session_context.rs` closes
        // for PR #286's race). The observer callback runs OUTSIDE the
        // lock to avoid reentrancy with any shell-side state that calls
        // back into the handle. Each cleanup target is carried as an
        // `Ok(core_id)` / `Err(raw)` pair so the invalid-UUID diagnostic
        // still fires with the raw DSL string when dispatch happens
        // post-lock.
        type CleanupTarget = Result<PeerCorrelationId, String>;
        let dispatch: Option<(Arc<dyn PeerInteractionCleanupObserver>, Vec<CleanupTarget>)> = self
            .dsl
            .apply_input_with_effects_and_sample(input, context, |effects| {
                let observer_opt = self
                    .cleanup_observer
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .and_then(Weak::upgrade);
                let observer = observer_opt?;
                let targets: Vec<CleanupTarget> = effects
                    .iter()
                    .filter_map(|effect| match effect {
                        mm_dsl::MeerkatMachineEffect::PeerInteractionCleanup { corr_id } => {
                            Some(match dsl_corr_id_to_core(corr_id.clone()) {
                                Some(core_id) => Ok(core_id),
                                None => Err(corr_id.0.clone()),
                            })
                        }
                        _ => None,
                    })
                    .collect();
                Some((observer, targets))
            })?;
        if let Some((observer, targets)) = dispatch {
            for target in targets {
                match target {
                    Ok(core_id) => observer.on_peer_interaction_cleanup(core_id),
                    Err(raw) => tracing::error!(
                        raw = %raw,
                        context = context,
                        "PeerInteractionCleanup: DSL emitted a corr_id that is not a valid UUID — broken invariant; skipping observer dispatch"
                    ),
                }
            }
        }
        Ok(())
    }
}

fn dsl_corr_id_to_core(dsl_id: mm_dsl::PeerCorrelationId) -> Option<PeerCorrelationId> {
    // The DSL key is always produced by `From<PeerCorrelationId> for
    // mm_dsl::PeerCorrelationId`, which stringifies a UUID. Parse must
    // succeed on every canonical path; a parse failure here is a broken
    // invariant, not a recoverable condition. Return `None` so the caller
    // skips observer dispatch and logs — silently substituting nil would
    // cross-contaminate any real `corr_id 0` event.
    uuid::Uuid::parse_str(&dsl_id.0)
        .ok()
        .map(PeerCorrelationId::from_uuid)
}

fn response_status_to_dsl(
    status: meerkat_core::ResponseStatus,
) -> mm_dsl::PeerIngressResponseStatus {
    match status {
        meerkat_core::ResponseStatus::Accepted => mm_dsl::PeerIngressResponseStatus::Accepted,
        meerkat_core::ResponseStatus::Completed => mm_dsl::PeerIngressResponseStatus::Completed,
        meerkat_core::ResponseStatus::Failed => mm_dsl::PeerIngressResponseStatus::Failed,
    }
}

fn terminality_from_dsl(terminality: mm_dsl::PeerIngressResponseTerminality) -> TerminalityClass {
    match terminality {
        mm_dsl::PeerIngressResponseTerminality::Progress => TerminalityClass::Progress,
        mm_dsl::PeerIngressResponseTerminality::TerminalCompleted => TerminalityClass::Terminal {
            disposition: TerminalDisposition::Completed,
        },
        mm_dsl::PeerIngressResponseTerminality::TerminalFailed => TerminalityClass::Terminal {
            disposition: TerminalDisposition::Failed,
        },
    }
}

fn handling_mode_from_dsl(lane: mm_dsl::InputLane) -> HandlingMode {
    match lane {
        mm_dsl::InputLane::Queue => HandlingMode::Queue,
        mm_dsl::InputLane::Steer => HandlingMode::Steer,
    }
}

fn peer_reply_classified_effect(
    effects: Vec<mm_dsl::MeerkatMachineEffect>,
    context: &'static str,
) -> Result<TerminalityClass, DslTransitionError> {
    effects
        .into_iter()
        .find_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::PeerResponseReplyClassified {
                response_terminality,
            } => Some(terminality_from_dsl(response_terminality)),
            _ => None,
        })
        .ok_or_else(|| {
            DslTransitionError::guard_rejected(
                context,
                "machine transition did not emit PeerResponseReplyClassified",
            )
        })
}

/// The machine's key for a canonical peer id. Requesters, request and
/// response addressees, and response signers all go through this one
/// projection, so the machine compares canonical identities, never
/// caller-supplied strings.
pub(crate) fn dsl_peer_id(peer_id: meerkat_core::comms::PeerId) -> mm_dsl::PeerId {
    mm_dsl::PeerId(peer_id.to_string())
}

fn peer_response_addressee_resolved_effect(
    effects: Vec<mm_dsl::MeerkatMachineEffect>,
    context: &'static str,
) -> Result<PeerResponseAddresseeVerdict, DslTransitionError> {
    effects
        .into_iter()
        .find_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::PeerResponseAddresseeResolved { verdict } => {
                Some(verdict.into())
            }
            _ => None,
        })
        .ok_or_else(|| {
            DslTransitionError::guard_rejected(
                context,
                "machine transition did not emit PeerResponseAddresseeResolved",
            )
        })
}

fn inbound_peer_id_claim_resolved_effect(
    effects: Vec<mm_dsl::MeerkatMachineEffect>,
    context: &'static str,
) -> Result<meerkat_core::InboundIdClaim, DslTransitionError> {
    effects
        .into_iter()
        .find_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::InboundPeerIdClaimResolved { verdict } => {
                Some(verdict.into())
            }
            _ => None,
        })
        .ok_or_else(|| {
            DslTransitionError::guard_rejected(
                context,
                "machine transition did not emit InboundPeerIdClaimResolved",
            )
        })
}

impl PeerInteractionHandle for RuntimePeerInteractionHandle {
    fn request_sent(
        &self,
        corr_id: PeerCorrelationId,
        addressee: meerkat_core::comms::PeerId,
    ) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerRequestSent {
                corr_id: corr_id.into(),
                addressee: dsl_peer_id(addressee),
            },
            "PeerInteractionHandle::request_sent",
        )
    }

    fn response_progress(
        &self,
        corr_id: PeerCorrelationId,
        responder: meerkat_core::comms::PeerId,
    ) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerResponseProgressArrived {
                corr_id: corr_id.into(),
                responder: dsl_peer_id(responder),
            },
            "PeerInteractionHandle::response_progress",
        )
    }

    fn response_terminal(
        &self,
        corr_id: PeerCorrelationId,
        disposition: CorePeerDisposition,
        responder: meerkat_core::comms::PeerId,
    ) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerResponseTerminalArrived {
                corr_id: corr_id.into(),
                disposition: disposition.into(),
                responder: dsl_peer_id(responder),
            },
            "PeerInteractionHandle::response_terminal",
        )
    }

    fn response_rejected(
        &self,
        corr_id: PeerCorrelationId,
        responder: meerkat_core::comms::PeerId,
    ) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerResponseRejected {
                corr_id: corr_id.into(),
                responder: dsl_peer_id(responder),
            },
            "PeerInteractionHandle::response_rejected",
        )
    }

    fn request_timed_out(&self, corr_id: PeerCorrelationId) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerRequestTimedOut {
                corr_id: corr_id.into(),
            },
            "PeerInteractionHandle::request_timed_out",
        )
    }

    fn request_send_failed(&self, corr_id: PeerCorrelationId) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerRequestSendFailed {
                corr_id: corr_id.into(),
            },
            "PeerInteractionHandle::request_send_failed",
        )
    }

    fn request_received(
        &self,
        corr_id: PeerCorrelationId,
        handling_mode: HandlingMode,
        requester: meerkat_core::comms::PeerId,
    ) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerRequestReceived {
                corr_id: corr_id.into(),
                handling_mode: mm_dsl::InputLane::from(handling_mode),
                requester: dsl_peer_id(requester),
            },
            "PeerInteractionHandle::request_received",
        )
    }

    fn resolve_response_addressee(
        &self,
        corr_id: PeerCorrelationId,
        addressee: meerkat_core::comms::PeerId,
    ) -> Result<PeerResponseAddresseeVerdict, DslTransitionError> {
        let context = "PeerInteractionHandle::resolve_response_addressee";
        let effects = self.dsl.apply_signal_with_effects(
            mm_dsl::MeerkatMachineSignal::ResolvePeerResponseAddressee {
                corr_id: corr_id.into(),
                addressee: dsl_peer_id(addressee),
            },
            context,
        )?;
        peer_response_addressee_resolved_effect(effects, context)
    }

    /// One read-only classification by the machine, which holds the
    /// request, message and owed answer records together.
    fn resolve_inbound_id_claim(
        &self,
        candidate: &meerkat_core::interaction::PeerInputCandidate,
    ) -> Result<meerkat_core::InboundIdClaim, DslTransitionError> {
        let context = "PeerInteractionHandle::resolve_inbound_id_claim";
        let effects = self.dsl.apply_signal_with_effects(
            mm_dsl::MeerkatMachineSignal::ResolveInboundPeerIdClaim {
                corr_id: PeerCorrelationId::from_uuid(candidate.interaction.id.0).into(),
                sender: candidate.from_peer_id().map(dsl_peer_id),
                is_message: candidate.class()
                    == meerkat_core::interaction::PeerInputClass::ActionableMessage,
            },
            context,
        )?;
        inbound_peer_id_claim_resolved_effect(effects, context)
    }

    fn classify_response_reply(
        &self,
        status: meerkat_core::ResponseStatus,
    ) -> Result<TerminalityClass, DslTransitionError> {
        let context = "PeerInteractionHandle::classify_response_reply";
        let effects = self.dsl.apply_signal_with_effects(
            mm_dsl::MeerkatMachineSignal::ClassifyPeerResponseReply {
                status: response_status_to_dsl(status),
            },
            context,
        )?;
        peer_reply_classified_effect(effects, context)
    }

    fn response_replied(&self, corr_id: PeerCorrelationId) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerResponseReplied {
                corr_id: corr_id.into(),
            },
            "PeerInteractionHandle::response_replied",
        )
    }

    fn outbound_state(&self, corr_id: PeerCorrelationId) -> Option<CoreOutboundState> {
        let dsl_key: mm_dsl::PeerCorrelationId = corr_id.into();
        self.dsl
            .snapshot_state()
            .pending_peer_requests
            .get(&dsl_key)
            .copied()
            .map(Into::into)
    }

    fn inbound_state(&self, corr_id: PeerCorrelationId) -> Option<CoreInboundState> {
        let dsl_key: mm_dsl::PeerCorrelationId = corr_id.into();
        self.dsl
            .snapshot_state()
            .inbound_peer_requests
            .get(&dsl_key)
            .copied()
            .map(Into::into)
    }

    fn inbound_handling_mode(&self, corr_id: PeerCorrelationId) -> Option<HandlingMode> {
        let dsl_key: mm_dsl::PeerCorrelationId = corr_id.into();
        self.dsl
            .snapshot_state()
            .inbound_peer_request_lanes
            .get(&dsl_key)
            .copied()
            .map(handling_mode_from_dsl)
    }

    fn message_sent(
        &self,
        corr_id: PeerCorrelationId,
        addressee: meerkat_core::comms::PeerId,
    ) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerMessageSent {
                corr_id: corr_id.into(),
                addressee: dsl_peer_id(addressee),
            },
            "PeerInteractionHandle::message_sent",
        )
    }

    fn message_end_answer_arrived(
        &self,
        corr_id: PeerCorrelationId,
        responder: meerkat_core::comms::PeerId,
    ) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerMessageEndAnswerArrived {
                corr_id: corr_id.into(),
                responder: dsl_peer_id(responder),
            },
            "PeerInteractionHandle::message_end_answer_arrived",
        )
    }

    fn message_received(
        &self,
        corr_id: PeerCorrelationId,
        sender: meerkat_core::comms::PeerId,
    ) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerMessageReceived {
                corr_id: corr_id.into(),
                sender: dsl_peer_id(sender),
            },
            "PeerInteractionHandle::message_received",
        )
    }

    fn inbound_message_sender(
        &self,
        corr_id: PeerCorrelationId,
    ) -> Option<meerkat_core::comms::PeerId> {
        let dsl_key: mm_dsl::PeerCorrelationId = corr_id.into();
        let sender = self
            .dsl
            .with_state_lock(|state| state.inbound_peer_message_senders.get(&dsl_key).cloned())?;
        meerkat_core::comms::PeerId::parse(&sender.0).ok()
    }

    fn end_answer_owed(
        &self,
        corr_id: PeerCorrelationId,
    ) -> Option<meerkat_core::OwedPeerEndAnswer> {
        let dsl_key: mm_dsl::PeerCorrelationId = corr_id.into();
        // Both maps are read under one lock: an entry and its outcome are
        // written and removed by the same transitions.
        let (owed, outcome) = self.dsl.with_state_lock(|state| {
            (
                state.peer_end_answers_owed.get(&dsl_key).cloned(),
                state.peer_end_answer_outcomes.get(&dsl_key).copied(),
            )
        });
        let owed = owed?;
        let Some(outcome) = outcome else {
            tracing::error!(
                corr_id = %corr_id,
                "peer_end_answers_owed holds an entry without its outcome; no answer is sent"
            );
            return None;
        };
        // The machine's key is always the canonical id's own rendering
        // (`dsl_peer_id`). A value that does not parse back is a broken
        // invariant: nothing is answered to a peer that cannot be named.
        match meerkat_core::comms::PeerId::parse(&owed.0) {
            Ok(addressee) => Some(meerkat_core::OwedPeerEndAnswer::new(
                addressee,
                outcome.into(),
            )),
            Err(error) => {
                tracing::error!(
                    corr_id = %corr_id,
                    error = %error,
                    "peer_end_answers_owed holds a peer id that is not canonical; no answer is sent"
                );
                None
            }
        }
    }

    fn end_answer_claimed(
        &self,
        corr_id: PeerCorrelationId,
        addressee: meerkat_core::comms::PeerId,
    ) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerEndAnswerClaimed {
                corr_id: corr_id.into(),
                addressee: dsl_peer_id(addressee),
            },
            "PeerInteractionHandle::end_answer_claimed",
        )?;
        #[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
        end_answer_claim_hold::after_claim(corr_id);
        Ok(())
    }

    fn message_input_settled(
        &self,
        corr_id: PeerCorrelationId,
        sender: meerkat_core::comms::PeerId,
    ) -> Result<bool, DslTransitionError> {
        let dsl_key: mm_dsl::PeerCorrelationId = corr_id.into();
        let sender = dsl_peer_id(sender);
        // The handle lists that sender's record and applies the input only
        // where one is listed that the machine does not keep marked, so an
        // id with none, and one whose record stands because its input was
        // abandoned with its effect in the session's history, is
        // `Ok(false)` and not a refusal; the transition's guards are still
        // the judge, so a record removed in between is a rejection here,
        // never a second removal.
        if !self.dsl.with_state_lock(|state| {
            state.inbound_peer_message_senders.get(&dsl_key) == Some(&sender)
                && !state.peer_inputs_ended_in_history.contains(&dsl_key)
        }) {
            return Ok(false);
        }
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerMessageInputSettled {
                corr_id: dsl_key,
                sender,
            },
            "PeerInteractionHandle::message_input_settled",
        )
        .map(|()| true)
    }

    fn install_cleanup_observer(&self, observer: Arc<dyn PeerInteractionCleanupObserver>) {
        // Downgrade to a `Weak` so this handle does not keep the observer
        // (typically the session's `CommsRuntime`) alive. The caller retains
        // the canonical strong `Arc` via its own field; when the runtime is
        // dropped, the weak here fails to upgrade and cleanup dispatch
        // becomes a no-op — matching the "post-teardown, no more work"
        // semantics the shell-side projection expects.
        *self
            .cleanup_observer
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::downgrade(&observer));
    }

    fn record_peer_send(
        &self,
        corr_id: PeerCorrelationId,
        addressee: meerkat_core::comms::PeerId,
        sent_at_ms: u64,
    ) -> Result<(), DslTransitionError> {
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerSendRecorded {
                corr_id: corr_id.into(),
                addressee: dsl_peer_id(addressee),
                sent_at_ms,
            },
            "PeerInteractionHandle::record_peer_send",
        )
    }

    fn peer_send_record(&self, corr_id: PeerCorrelationId) -> Option<meerkat_core::PeerSendRecord> {
        let dsl_key: mm_dsl::PeerCorrelationId = corr_id.into();
        // One generation holds a send's three facts, and they are read under
        // one lock: the transitions that write and rotate them are whole.
        let (addressee, sent_at_ms, last_state) = self.dsl.with_state_lock(|state| {
            if let Some(addressee) = state.peer_send_addressees_a.get(&dsl_key) {
                (
                    Some(addressee.clone()),
                    state.peer_send_sent_at_ms_a.get(&dsl_key).copied(),
                    state.peer_send_last_states_a.get(&dsl_key).copied(),
                )
            } else {
                (
                    state.peer_send_addressees_b.get(&dsl_key).cloned(),
                    state.peer_send_sent_at_ms_b.get(&dsl_key).copied(),
                    state.peer_send_last_states_b.get(&dsl_key).copied(),
                )
            }
        });
        let addressee = addressee?;
        let Some(sent_at_ms) = sent_at_ms else {
            tracing::error!(
                corr_id = %corr_id,
                "a recorded peer send has an addressee and no clock; it reads as not recorded"
            );
            return None;
        };
        // The machine's value is always the canonical id's own rendering
        // (`dsl_peer_id`). One that does not parse back is a broken
        // invariant: nobody is asked about a send whose peer cannot be named.
        match meerkat_core::comms::PeerId::parse(&addressee.0) {
            Ok(addressee) => Some(meerkat_core::PeerSendRecord {
                addressee,
                sent_at_ms,
                last_state: last_state.map(Into::into),
            }),
            Err(error) => {
                tracing::error!(
                    corr_id = %corr_id,
                    error = %error,
                    "a recorded peer send holds a peer id that is not canonical; it reads as not recorded"
                );
                None
            }
        }
    }

    fn observe_peer_send_state(
        &self,
        corr_id: PeerCorrelationId,
        responder: meerkat_core::comms::PeerId,
        state: meerkat_core::PeerSendState,
    ) -> Result<(), DslTransitionError> {
        let context = "PeerInteractionHandle::observe_peer_send_state";
        let Some(state) = mm_dsl::PeerSendState::from_reported(state) else {
            return Err(DslTransitionError::guard_rejected(
                context,
                "the reported send state is not one this machine records",
            ));
        };
        self.apply_input_and_dispatch_cleanup(
            mm_dsl::MeerkatMachineInput::PeerSendStateObserved {
                corr_id: corr_id.into(),
                responder: dsl_peer_id(responder),
                state,
            },
            context,
        )
    }
}

/// Test support: hold one owed peer end answer between its claim and its
/// send.
///
/// A sender of an owed answer claims the entry and only then hands the frame
/// to its transport ([`PeerInteractionHandle::end_answer_claimed`], then the
/// send). A hold armed for a correlation id is taken right after that claim
/// was applied: it reports that the claim was reached and keeps the claiming
/// thread until it is released, so a row can let other work pass a point
/// while one answer stands claimed and unsent. The claiming thread blocks, so
/// a row that arms a hold runs on a multi-thread runtime.
#[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
pub mod end_answer_claim_hold {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock, mpsc};

    use meerkat_core::peer_correlation::PeerCorrelationId;

    struct Armed {
        reached: Arc<crate::tokio::sync::Semaphore>,
        release: mpsc::Receiver<()>,
    }

    type Holds = Mutex<HashMap<PeerCorrelationId, Armed>>;

    fn holds() -> &'static Holds {
        static HOLDS: OnceLock<Holds> = OnceLock::new();
        HOLDS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    /// The holds of an observer before its look ([`hold_the_observer`]).
    fn observer_holds() -> &'static Holds {
        static HOLDS: OnceLock<Holds> = OnceLock::new();
        HOLDS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    /// The hold of one answer's claim, armed by [`hold`], or of one answer's
    /// observer before its look, armed by [`hold_the_observer`].
    #[derive(Debug)]
    pub struct HeldEndAnswerClaim {
        corr_id: PeerCorrelationId,
        reached: Arc<crate::tokio::sync::Semaphore>,
        release: mpsc::Sender<()>,
        armed_in: fn() -> &'static Holds,
    }

    impl HeldEndAnswerClaim {
        /// Wait until the held point was reached. The task that reached it
        /// is then held.
        pub async fn reached(&self) {
            if let Ok(permit) = self.reached.acquire().await {
                // Left in place: `was_reached` reads it.
                drop(permit);
            }
        }

        /// Whether the held point was reached.
        #[must_use]
        pub fn was_reached(&self) -> bool {
            self.reached.available_permits() > 0
        }

        /// Let the held task go on. A hold that was never reached is
        /// disarmed.
        pub fn release(&self) {
            let _ = self.release.send(());
            (self.armed_in)()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&self.corr_id);
        }
    }

    impl Drop for HeldEndAnswerClaim {
        fn drop(&mut self) {
            self.release();
        }
    }

    /// Arm a hold of the claim of the answer owed under `corr_id`.
    #[must_use]
    pub fn hold(corr_id: PeerCorrelationId) -> HeldEndAnswerClaim {
        arm(corr_id, holds)
    }

    /// Arm a hold of the observer of the end of the input under `corr_id`,
    /// taken before the observer looks for an answer to send: the observer
    /// reports that it got there and is kept until it is released, so a row
    /// can let a retirement pass while an answer is owed and the observer
    /// has not claimed it.
    #[must_use]
    pub fn hold_the_observer(corr_id: PeerCorrelationId) -> HeldEndAnswerClaim {
        arm(corr_id, observer_holds)
    }

    fn arm(corr_id: PeerCorrelationId, armed_in: fn() -> &'static Holds) -> HeldEndAnswerClaim {
        let reached = Arc::new(crate::tokio::sync::Semaphore::new(0));
        let (release, released) = mpsc::channel();
        armed_in()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                corr_id,
                Armed {
                    reached: Arc::clone(&reached),
                    release: released,
                },
            );
        HeldEndAnswerClaim {
            corr_id,
            reached,
            release,
            armed_in,
        }
    }

    /// Taken by the handle right after it applied the claim of `corr_id`.
    pub(super) fn after_claim(corr_id: PeerCorrelationId) {
        hold_here(holds, corr_id);
    }

    /// Taken by the observer of an input's end before it looks whether an
    /// answer is owed under `corr_id`.
    pub(crate) fn before_the_observer_looks(corr_id: PeerCorrelationId) {
        hold_here(observer_holds, corr_id);
    }

    fn hold_here(armed_in: fn() -> &'static Holds, corr_id: PeerCorrelationId) {
        let armed = armed_in()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&corr_id);
        let Some(armed) = armed else {
            return;
        };
        armed.reached.add_permits(1);
        let wait = || {
            // A dropped hold releases too: the sender is gone.
            let _ = armed.release.recv();
        };
        let multi_thread = crate::tokio::runtime::Handle::try_current().is_ok_and(|handle| {
            handle.runtime_flavor() == crate::tokio::runtime::RuntimeFlavor::MultiThread
        });
        if multi_thread {
            crate::tokio::task::block_in_place(wait);
        } else {
            wait();
        }
    }
}
