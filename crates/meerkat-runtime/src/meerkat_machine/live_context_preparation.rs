//! Mechanical custody and provider I/O for generated historical-prefix bootstrap.

use super::{MeerkatMachine, dsl};
use crate::RuntimeDriverError;
use crate::live_execution::{
    LiveContextBootstrapAppendAuthority, LiveContextPreparationFailure,
    LiveContextPreparationLease, LiveContextPreparationStatus,
};
use crate::tokio;
use meerkat_core::{LiveAppendDeliveryOutcome, LiveChannelId, SessionId};
use sha2::{Digest, Sha256};

/// The six companion maps of the generated context outbox, as one proposal
/// of what a settlement edge retains.
struct RetainedLiveContextOutbox {
    sessions: std::collections::BTreeMap<String, String>,
    cursors: std::collections::BTreeMap<String, u64>,
    digests: std::collections::BTreeMap<String, String>,
    commits: std::collections::BTreeMap<String, String>,
    dispositions: std::collections::BTreeMap<String, dsl::LiveContextRowDisposition>,
    append_by_cursor: std::collections::BTreeMap<u64, String>,
}

impl RetainedLiveContextOutbox {
    /// Every companion value of the appends `cursors` keeps.
    fn retaining(
        state: &dsl::MeerkatMachineState,
        cursors: std::collections::BTreeMap<String, u64>,
    ) -> Self {
        let mut sessions = state.live_context_queued_session_by_append.clone();
        sessions.retain(|append, _| cursors.contains_key(append));
        let mut digests = state.live_context_queued_digest_by_append.clone();
        digests.retain(|append, _| cursors.contains_key(append));
        let mut commits = state.live_context_queued_commit_token_by_append.clone();
        commits.retain(|append, _| cursors.contains_key(append));
        let mut dispositions = state.live_context_queued_disposition_by_append.clone();
        dispositions.retain(|append, _| cursors.contains_key(append));
        let mut append_by_cursor = state.live_context_queued_append_by_cursor.clone();
        append_by_cursor.retain(|_, append| cursors.contains_key(append));
        Self {
            sessions,
            cursors,
            digests,
            commits,
            dispositions,
            append_by_cursor,
        }
    }
}

/// Whether `channel` holds a failed bootstrap whose reserved history prefix
/// the context cursor has not crossed: the state `ForgoLiveContextBootstrap`
/// settles. An empty prefix has nothing to cross.
pub(super) fn live_context_bootstrap_prefix_is_uncrossed(
    state: &dsl::MeerkatMachineState,
    channel: &str,
) -> bool {
    state.live_context_preparation_phase_by_channel.get(channel)
        == Some(&dsl::LiveContextPreparationPhase::Failed)
        && state.live_context_cursor_by_channel.get(channel) == Some(&0)
        && state
            .live_context_reserved_cursor_by_channel
            .get(channel)
            .is_some_and(|reserved| *reserved > 0)
}

impl MeerkatMachine {
    /// Atomically stage empty media and reserve its captured prefix against
    /// concurrent commit projection. This lock ends before any provider I/O.
    pub async fn stage_experimental_live_execution_with_preparation(
        &self,
        session_id: &SessionId,
        channel_id: &LiveChannelId,
        reserved_cursor: u64,
    ) -> Result<
        (
            super::ExperimentalLiveExecutionStageAuthority,
            LiveContextPreparationLease,
        ),
        RuntimeDriverError,
    > {
        let gate = self.live_context_projection_gate(session_id);
        let _guard = gate.lock().await;
        let stage = self
            .stage_experimental_live_execution(session_id, channel_id, 0)
            .await?;
        let lease = self
            .begin_live_context_preparation(session_id, channel_id, reserved_cursor)
            .await?;
        Ok((stage, lease))
    }

    /// Whether a delegation result's delivery authorization on this channel
    /// would wait on the bootstrap barrier now
    /// ([`Self::wait_live_context_ready_for_results`]): the channel's summary
    /// is being prepared and the provider has not acknowledged it. One read
    /// of the generated state that never waits; an unreadable state reads as
    /// not holding.
    pub async fn live_context_holds_results(
        &self,
        session_id: &SessionId,
        channel_id: &LiveChannelId,
    ) -> bool {
        let Ok(state) = self.session_dsl_state(session_id).await else {
            return false;
        };
        matches!(
            LiveContextPreparationStatus::from_state(&state, channel_id.as_str()),
            Ok(LiveContextPreparationStatus::Preparing(_))
        )
    }

    /// Join the generated bootstrap barrier before publishing a delegation
    /// result: the summary's settlement, which is its provider
    /// acknowledgement or a failed preparation. A failure is terminal for
    /// the channel's one lease, so no summary will arrive for a result to
    /// follow: the result is released, and the call goes on without the
    /// history summary. Strict channels have no bootstrap barrier.
    ///
    /// Queued context rows are drained (requested on the channel's owned drain
    /// worker) but never joined here: a replay waits for a provider turn
    /// boundary, so joining it would hold results for as long as the user
    /// keeps speaking; see `ObserveLiveContextDeliveryReadiness`.
    pub async fn wait_live_context_ready_for_results(
        &self,
        session_id: &SessionId,
        channel_id: &LiveChannelId,
    ) -> Result<(), RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        if LiveContextPreparationStatus::from_state(&state, channel_id.as_str())
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            == LiveContextPreparationStatus::NotRequested
        {
            return Ok(());
        }
        drop(state);
        self.request_live_context_outbox_drain(session_id).await?;
        let lease = self
            .shared
            .live_context_preparation_leases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(session_id.clone(), channel_id.clone()))
            .cloned();
        loop {
            let changed = lease
                .as_ref()
                .map(|lease| lease.cancellation.changed.notified());
            let (_, effects) = self
                .apply_session_dsl_input(
                    session_id,
                    dsl::MeerkatMachineInput::ObserveLiveContextDeliveryReadiness {
                        session_id: session_id.to_string(),
                        channel_id: channel_id.to_string(),
                    },
                    "ObserveLiveContextDeliveryReadiness",
                )
                .await
                .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
            let readiness = effects
                .as_slice()
                .iter()
                .find_map(|effect| match effect {
                    dsl::MeerkatMachineEffect::LiveContextDeliveryReadinessObserved {
                        session_id: session,
                        channel_id: channel,
                        readiness,
                    } if session == &session_id.to_string() && channel == channel_id.as_str() => {
                        Some(*readiness)
                    }
                    _ => None,
                })
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "bootstrap barrier emitted no exact observation".into(),
                    )
                })?;
            match readiness {
                dsl::LiveContextDeliveryReadiness::Ready => return Ok(()),
                // A released value this machine no longer answers: a failed
                // bootstrap observes as `Ready`. The arm keeps the answer
                // the released reader gave, for a machine that does answer
                // it.
                dsl::LiveContextDeliveryReadiness::Failed => {
                    return Err(RuntimeDriverError::ValidationFailed {
                        reason: "bootstrap delivery barrier failed".into(),
                    });
                }
                dsl::LiveContextDeliveryReadiness::Revoked => {
                    return Err(RuntimeDriverError::LiveContextBarrierRevoked {
                        session_id: session_id.to_string(),
                        channel_id: channel_id.to_string(),
                    });
                }
                dsl::LiveContextDeliveryReadiness::Pending => {
                    drop(self.request_live_context_drain(session_id, channel_id));
                    changed
                        .ok_or_else(|| {
                            RuntimeDriverError::Internal(
                                "pending bootstrap has no process-local job custody".into(),
                            )
                        })?
                        .await;
                }
            }
        }
    }

    pub async fn begin_live_context_preparation(
        &self,
        session_id: &SessionId,
        channel_id: &LiveChannelId,
        reserved_cursor: u64,
    ) -> Result<LiveContextPreparationLease, RuntimeDriverError> {
        let _guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let channel = channel_id.as_str();
        let runtime_id = state
            .live_experimental_staged_runtime_by_channel
            .get(channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "preparation has no staged runtime".into(),
            })?;
        let fence = state
            .live_experimental_staged_fence_by_channel
            .get(channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "preparation has no staged fence".into(),
            })?;
        let generation = state
            .live_experimental_staged_generation_by_channel
            .get(channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "preparation has no staged generation".into(),
            })?;
        let lease = LiveContextPreparationLease {
            session_id: session_id.clone(),
            channel_id: channel_id.clone(),
            lease_id: uuid::Uuid::new_v4().to_string(),
            reserved_cursor,
            binding: crate::live_execution::LiveDelegationRuntimeBinding::new(
                session_id.clone(),
                channel_id.clone(),
                crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
                fence.0,
                generation.0,
            ),
            cancellation: Default::default(),
        };
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                dsl::MeerkatMachineInput::BeginLiveContextPreparation {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                    lease_id: lease.lease_id.clone(),
                    reserved_cursor,
                    runtime_id: runtime_id.clone(),
                    fence_token: *fence,
                    generation: *generation,
                },
                "BeginLiveContextPreparation",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        if !effects.as_slice().iter().any(|effect| {
            matches!(effect,
                dsl::MeerkatMachineEffect::LiveContextPreparationChanged {
                    session_id: session, channel_id: channel, lease_id, phase,
                } if session == &session_id.to_string() && channel == channel_id.as_str()
                    && lease_id == &lease.lease_id
                    && *phase == dsl::LiveContextPreparationPhase::Capturing
            )
        }) {
            return Err(RuntimeDriverError::Internal(
                "bootstrap capture emitted no exact lease".into(),
            ));
        }
        self.shared
            .live_context_preparation_leases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((session_id.clone(), channel_id.clone()), lease.clone());
        Ok(lease)
    }

    /// Linearize source admission with ACK-cut recording in generated
    /// authority. No persistence, actor, provider, or projection I/O occurs.
    pub async fn record_live_context_observation(
        &self,
        lease: &LiveContextPreparationLease,
        observation_id: meerkat_core::LiveContextObservationId,
    ) -> Result<crate::live_execution::LiveContextObservationReceipt, RuntimeDriverError> {
        let binding = &lease.binding;
        let (_, effects) = self
            .apply_session_dsl_input(
                lease.session_id(),
                dsl::MeerkatMachineInput::RecordLiveContextObservation {
                    session_id: lease.session_id.to_string(),
                    channel_id: lease.channel_id.to_string(),
                    lease_id: lease.lease_id.clone(),
                    runtime_id: dsl::AgentRuntimeId::from_domain(binding.runtime_id()),
                    fence_token: dsl::FenceToken(binding.fence_token()),
                    generation: dsl::Generation(binding.generation()),
                    observation_id: observation_id.to_string(),
                    observation_namespace: observation_id.namespace().to_string(),
                    observation_channel_id: observation_id.channel_id().to_string(),
                },
                "RecordLiveContextObservation",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let dsl::MeerkatMachineEffect::LiveContextObservationRecorded {
                session_id,
                channel_id,
                lease_id,
                observation_id: recorded,
                ordinal,
                runtime_id,
                fence_token,
                generation,
            } = effect
                && session_id == &lease.session_id.to_string()
                && channel_id == lease.channel_id.as_str()
                && lease_id == &lease.lease_id
                && recorded == &observation_id.to_string()
                && runtime_id.0 == binding.runtime_id().0
                && fence_token.0 == binding.fence_token()
                && generation.0 == binding.generation()
            {
                return Ok(crate::live_execution::LiveContextObservationReceipt {
                    observation_id,
                    ordinal: *ordinal,
                });
            }
        }
        Err(RuntimeDriverError::Internal(
            "source admission emitted no exact receipt".into(),
        ))
    }

    /// Record the exact native ACK in the same intake order as source
    /// admissions, before waking any provider-send waiter.
    pub async fn record_live_context_bootstrap_ack_cut(
        &self,
        authority: &LiveContextBootstrapAppendAuthority,
    ) -> Result<(), RuntimeDriverError> {
        let lease = &authority.lease;
        let binding = &lease.binding;
        let (_, effects) = self
            .apply_session_dsl_input(
                lease.session_id(),
                dsl::MeerkatMachineInput::RecordLiveContextBootstrapAckCut {
                    session_id: lease.session_id.to_string(),
                    channel_id: lease.channel_id.to_string(),
                    lease_id: lease.lease_id.clone(),
                    runtime_id: dsl::AgentRuntimeId::from_domain(binding.runtime_id()),
                    fence_token: dsl::FenceToken(binding.fence_token()),
                    generation: dsl::Generation(binding.generation()),
                    append_id: authority.append_id.clone(),
                    content_digest: authority.content_digest.clone(),
                    reserved_cursor: lease.reserved_cursor,
                },
                "RecordLiveContextBootstrapAckCut",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        if effects.as_slice().iter().any(|effect| matches!(effect,
            dsl::MeerkatMachineEffect::LiveContextBootstrapAckCutRecorded {
                session_id, channel_id, lease_id, append_id, ..
            } if session_id == &lease.session_id.to_string() && channel_id == lease.channel_id.as_str()
                && lease_id == &lease.lease_id && append_id == &authority.append_id
        )) { return Ok(()); }
        Err(RuntimeDriverError::Internal(
            "bootstrap ACK emitted no exact cut receipt".into(),
        ))
    }

    pub async fn mark_live_context_preparation_generating(
        &self,
        lease: &LiveContextPreparationLease,
    ) -> Result<(), RuntimeDriverError> {
        self.apply_session_dsl_input(
            lease.session_id(),
            dsl::MeerkatMachineInput::GenerateLiveContextPreparation {
                session_id: lease.session_id.to_string(),
                channel_id: lease.channel_id.to_string(),
                lease_id: lease.lease_id.clone(),
            },
            "GenerateLiveContextPreparation",
        )
        .await
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        Ok(())
    }

    pub async fn fail_live_context_preparation(
        &self,
        lease: &LiveContextPreparationLease,
        reason: LiveContextPreparationFailure,
    ) -> Result<(), RuntimeDriverError> {
        self.apply_session_dsl_input(
            lease.session_id(),
            dsl::MeerkatMachineInput::FailLiveContextPreparation {
                session_id: lease.session_id.to_string(),
                channel_id: lease.channel_id.to_string(),
                lease_id: lease.lease_id.clone(),
                reason,
            },
            "FailLiveContextPreparation",
        )
        .await
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        lease.cancellation.cancel();
        // The failure settles the bootstrap: rows queued behind it are owed
        // now. The drain forgoes the reserved prefix first
        // (`forgo_failed_live_context_bootstrap`).
        drop(self.request_live_context_drain(lease.session_id(), lease.channel_id()));
        Ok(())
    }

    /// The queued outbox without the session's rows at or below
    /// `reserved_cursor`: the complement the generated settlement edges
    /// (`ResolveLiveContextBootstrapAppend` delivered,
    /// `ForgoLiveContextBootstrap`) validate exactly. A proposal, not
    /// deletion authority.
    fn live_context_outbox_above_reserved_prefix(
        state: &dsl::MeerkatMachineState,
        session_key: &str,
        reserved_cursor: u64,
    ) -> RetainedLiveContextOutbox {
        let mut cursors = state.live_context_queued_cursor_by_append.clone();
        cursors.retain(|append, cursor| {
            state
                .live_context_queued_session_by_append
                .get(append)
                .map(String::as_str)
                != Some(session_key)
                || *cursor > reserved_cursor
        });
        RetainedLiveContextOutbox::retaining(state, cursors)
    }

    /// Cross the reserved history prefix of a failed bootstrap
    /// (`ForgoLiveContextBootstrap`), so the rows queued during the call are
    /// delivered without the summary. Called by the channel's drain, the one
    /// place that runs whether the preparation failed before or after the
    /// channel became active. Returns whether the prefix was crossed here;
    /// `false` when there is nothing to cross (not failed, already crossed,
    /// an empty prefix, or a channel that no longer takes context).
    pub(super) async fn forgo_failed_live_context_bootstrap(
        &self,
        session_id: &SessionId,
        channel_id: &LiveChannelId,
    ) -> Result<bool, RuntimeDriverError> {
        let mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let channel = channel_id.as_str();
        if !live_context_bootstrap_prefix_is_uncrossed(&state, channel)
            || state.live_revoked_execution_channels.contains(channel)
        {
            return Ok(false);
        }
        let (Some(lease_id), Some(reserved_cursor)) = (
            state.live_context_preparation_lease_by_channel.get(channel),
            state
                .live_context_reserved_cursor_by_channel
                .get(channel)
                .copied(),
        ) else {
            return Err(RuntimeDriverError::Internal(
                "failed bootstrap has no generated lease or reserved cursor".into(),
            ));
        };
        let session_key = session_id.to_string();
        let retained =
            Self::live_context_outbox_above_reserved_prefix(&state, &session_key, reserved_cursor);
        // The edge has no effect to read back: an accepted transition is the
        // receipt, since its guards pin the lease, the reserved cursor and
        // the exact complement.
        self.apply_session_dsl_input(
            session_id,
            dsl::MeerkatMachineInput::ForgoLiveContextBootstrap {
                session_id: session_key,
                channel_id: channel.to_string(),
                lease_id: lease_id.clone(),
                reserved_cursor,
                retained_sessions: retained.sessions,
                retained_cursors: retained.cursors,
                retained_digests: retained.digests,
                retained_commits: retained.commits,
                retained_dispositions: retained.dispositions,
                retained_append_by_cursor: retained.append_by_cursor,
            },
            "ForgoLiveContextBootstrap",
        )
        .await
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.shared
            .live_context_queued_rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(session, cursor), _| session != session_id || *cursor > reserved_cursor);
        drop(mutation_guard);
        tracing::warn!(
            %session_id,
            %channel_id,
            reserved_cursor,
            "live channel continues without its history summary: the failed bootstrap's reserved prefix was forgone"
        );
        Ok(true)
    }

    pub async fn live_context_preparation_status(
        &self,
        session_id: &SessionId,
        channel_id: &LiveChannelId,
    ) -> Result<LiveContextPreparationStatus, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        if state
            .live_channel_session_by_channel
            .get(channel_id.as_str())
            != Some(&session_id.to_string())
            && !state
                .live_context_preparation_lease_by_channel
                .contains_key(channel_id.as_str())
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "bootstrap channel belongs to no exact session custody".into(),
            });
        }
        LiveContextPreparationStatus::from_state(&state, channel_id.as_str())
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))
    }

    pub async fn authorize_live_context_bootstrap_append(
        &self,
        lease: &LiveContextPreparationLease,
        summary: &str,
    ) -> Result<LiveContextBootstrapAppendAuthority, RuntimeDriverError> {
        let append_id = uuid::Uuid::new_v4().to_string();
        let digest = format!("{:x}", Sha256::digest(summary.as_bytes()));
        let (_, effects) = self
            .apply_session_dsl_input(
                lease.session_id(),
                dsl::MeerkatMachineInput::AuthorizeLiveContextBootstrapAppend {
                    session_id: lease.session_id.to_string(),
                    channel_id: lease.channel_id.to_string(),
                    lease_id: lease.lease_id.clone(),
                    append_id: append_id.clone(),
                    content_digest: digest.clone(),
                    reserved_cursor: lease.reserved_cursor,
                },
                "AuthorizeLiveContextBootstrapAppend",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(authority) = LiveContextBootstrapAppendAuthority::from_generated_effect(
                lease, &append_id, &digest, effect,
            )
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "bootstrap append emitted no exact authority".into(),
        ))
    }

    pub async fn resolve_live_context_bootstrap_append(
        &self,
        authority: &LiveContextBootstrapAppendAuthority,
        outcome: LiveAppendDeliveryOutcome,
    ) -> Result<(), RuntimeDriverError> {
        let observation = match outcome {
            LiveAppendDeliveryOutcome::Acknowledged => dsl::LiveContextAppendObservation::Delivered,
            LiveAppendDeliveryOutcome::Rejected => dsl::LiveContextAppendObservation::Rejected,
            LiveAppendDeliveryOutcome::Ambiguous => dsl::LiveContextAppendObservation::Ambiguous,
            LiveAppendDeliveryOutcome::InterruptedByClose => {
                dsl::LiveContextAppendObservation::InterruptedByClose
            }
        };
        let lease = &authority.lease;
        let mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(lease.session_id())
            .await?;
        let state = self
            .session_dsl_state(lease.session_id())
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            })?;
        let session_key = lease.session_id.to_string();
        // These are proposals, not deletion authority: the generated ACK
        // transition validates the exact complement and every companion value.
        // A resolution that is not an acknowledgement keeps the whole outbox;
        // the prefix it leaves uncrossed is forgone by the drain.
        let retained = if outcome == LiveAppendDeliveryOutcome::Acknowledged {
            Self::live_context_outbox_above_reserved_prefix(
                &state,
                &session_key,
                lease.reserved_cursor,
            )
        } else {
            RetainedLiveContextOutbox::retaining(
                &state,
                state.live_context_queued_cursor_by_append.clone(),
            )
        };
        self.apply_session_dsl_input(
            lease.session_id(),
            dsl::MeerkatMachineInput::ResolveLiveContextBootstrapAppend {
                session_id: session_key,
                channel_id: lease.channel_id.to_string(),
                lease_id: lease.lease_id.clone(),
                append_id: authority.append_id.clone(),
                content_digest: authority.content_digest.clone(),
                reserved_cursor: lease.reserved_cursor,
                observation,
                retained_sessions: retained.sessions,
                retained_cursors: retained.cursors,
                retained_digests: retained.digests,
                retained_commits: retained.commits,
                retained_dispositions: retained.dispositions,
                retained_append_by_cursor: retained.append_by_cursor,
            },
            "ResolveLiveContextBootstrapAppend",
        )
        .await
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        if outcome == LiveAppendDeliveryOutcome::Acknowledged {
            self.shared
                .live_context_queued_rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .retain(|(session, cursor), _| {
                    session != lease.session_id() || *cursor > lease.reserved_cursor
                });
        }
        drop(mutation_guard);
        // Either resolution settles the bootstrap, so the rows queued behind
        // it are owed now: after an acknowledgement at once, after a failed
        // resolution once the drain has forgone the reserved prefix.
        self.request_live_context_drain(lease.session_id(), lease.channel_id());
        Ok(())
    }

    /// Wait for exact media activation without reserving a provider append,
    /// so the source owner can revalidate immediately before delivery.
    pub async fn wait_live_context_preparation_ready(
        &self,
        lease: &LiveContextPreparationLease,
    ) -> Result<(), RuntimeDriverError> {
        loop {
            let changed = lease.cancellation.changed.notified();
            let state = self
                .session_dsl_state(lease.session_id())
                .await
                .map_err(|reason| RuntimeDriverError::ValidationFailed {
                    reason: reason.to_string(),
                })?;
            if lease.cancellation.is_cancelled() {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "bootstrap lease was cancelled".into(),
                });
            }
            // Media active and the conversation started on this channel (a
            // user provider turn started, a client delegation was admitted, or
            // a row the channel will voice was queued; generated guard
            // `conversation_started_on_channel`): startup history appended
            // into silence is spoken aloud by the provider, so the bootstrap
            // waits for the conversation to exist. The queued-row cause lands
            // with `LiveContextRowQueued`, which wakes this wait.
            if state
                .live_execution_phase_by_channel
                .get(lease.channel_id.as_str())
                == Some(&dsl::LiveExecutionChannelPhase::Active)
                && state
                    .live_conversation_started_channels
                    .contains_key(lease.channel_id.as_str())
            {
                break;
            }
            changed.await;
        }
        let host = self
            .live_context_mirror_host()
            .ok_or_else(|| RuntimeDriverError::Internal("bootstrap host is unavailable".into()))?;
        tokio::select! {
            biased;
            () = lease.cancellation.cancelled() => Err(RuntimeDriverError::ValidationFailed {
                reason: "bootstrap lease was cancelled".into(),
            }),
            result = host.wait_bootstrap_control_ready(lease) => result.map_err(RuntimeDriverError::Internal),
        }
    }

    /// Generation is facade-owned. This method owns only the exact quiet
    /// provider append and feedback, never a projection lock across I/O.
    /// Summary text is opaque payload, not source provenance. Only the sealed
    /// lease supplies the reserved edge; no future-returned cursor or claimed
    /// source identity is admitted here.
    pub async fn deliver_live_context_preparation(
        &self,
        lease: &LiveContextPreparationLease,
        summary: String,
    ) -> Result<(), RuntimeDriverError> {
        self.wait_live_context_preparation_ready(lease).await?;
        let Some(host) = self.live_context_mirror_host() else {
            self.fail_live_context_preparation(
                lease,
                LiveContextPreparationFailure::DeliveryRejected,
            )
            .await?;
            return Err(RuntimeDriverError::Internal(
                "bootstrap host is unavailable".into(),
            ));
        };
        let authority = self
            .authorize_live_context_bootstrap_append(lease, &summary)
            .await?;
        let outcome = tokio::select! {
            biased;
            () = lease.cancellation.cancelled() => return Err(RuntimeDriverError::ValidationFailed {
                reason: "bootstrap lease was cancelled".into(),
            }),
            result = host.append_bootstrap_context(authority.clone(), summary) => result,
        };
        let (returned, outcome) = match outcome {
            Ok(result) => result,
            Err(error) => {
                // An I/O error is not evidence of rejection or non-delivery.
                self.resolve_live_context_bootstrap_append(
                    &authority,
                    LiveAppendDeliveryOutcome::Ambiguous,
                )
                .await?;
                return Err(RuntimeDriverError::Internal(error));
            }
        };
        if returned.lease.lease_id != authority.lease.lease_id
            || returned.append_id != authority.append_id
            || returned.content_digest != authority.content_digest
        {
            self.resolve_live_context_bootstrap_append(
                &authority,
                LiveAppendDeliveryOutcome::Ambiguous,
            )
            .await?;
            return Err(RuntimeDriverError::Internal(
                "bootstrap host returned another append's authority".into(),
            ));
        }
        self.resolve_live_context_bootstrap_append(&returned, outcome)
            .await
    }

    pub(super) fn realize_live_context_preparation_cancellation(
        &self,
        session_id: &SessionId,
        state: &dsl::MeerkatMachineState,
        effects: &super::DslTransitionEffects,
    ) {
        let mut leases = self
            .shared
            .live_context_preparation_leases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        leases.retain(|(session, channel), lease| {
            if session != session_id {
                return true;
            }
            if effects.as_slice().iter().any(|effect| {
                !matches!(
                    effect,
                    dsl::MeerkatMachineEffect::LiveContextDeliveryReadinessObserved { .. }
                        | dsl::MeerkatMachineEffect::LiveContextAppendDeferred { .. }
                        | dsl::MeerkatMachineEffect::LiveContextAppendAlreadyCovered { .. }
                )
            }) {
                lease.cancellation.changed.notify_waiters();
            }
            match state
                .live_context_preparation_phase_by_channel
                .get(channel.as_str())
            {
                Some(dsl::LiveContextPreparationPhase::Failed) => {
                    lease.cancellation.cancel();
                    false
                }
                Some(dsl::LiveContextPreparationPhase::ProviderAcknowledged)
                    if state
                        .live_revoked_execution_channels
                        .contains(channel.as_str()) =>
                {
                    lease.cancellation.cancel();
                    false
                }
                _ => true,
            }
        });
    }

    /// Called only after exact unregister finalization has authorized removal
    /// of this session incarnation.
    pub(super) fn release_finalized_live_context_preparation_jobs(&self, session_id: &SessionId) {
        self.shared
            .live_context_preparation_leases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(session, _), lease| {
                if session != session_id {
                    return true;
                }
                lease.cancellation.cancel();
                false
            });
    }
}
