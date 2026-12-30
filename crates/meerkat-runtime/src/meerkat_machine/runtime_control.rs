use super::*;
use meerkat_core::time_compat::Instant;

// This is a proposal from generated custody, validated atomically by the
// recovery transition; provider ACK coverage is not canonical source coverage.
fn known_live_context_canonical_cursor(
    state: &crate::meerkat_machine::dsl::MeerkatMachineState,
    channel: &str,
) -> Result<u64, RuntimeDriverError> {
    let acknowledged = state
        .live_context_cursor_by_channel
        .get(channel)
        .copied()
        .ok_or_else(|| RuntimeDriverError::ValidationFailed {
            reason: "live context recovery has no acknowledged seed cursor".to_string(),
        })?;
    Ok(state
        .live_context_queued_append_by_cursor
        .keys()
        .copied()
        .chain(
            state
                .live_context_pending_channel_by_append
                .iter()
                .filter(|(_, owner)| owner.as_str() == channel)
                .filter_map(|(append, _)| {
                    state
                        .live_context_pending_next_cursor_by_append
                        .get(append)
                        .copied()
                }),
        )
        .fold(acknowledged, u64::max))
}

fn live_delegation_worker_binding_matches(
    state: &crate::meerkat_machine::dsl::MeerkatMachineState,
    runtime_id: &crate::identifiers::LogicalRuntimeId,
    fence_token: u64,
    generation: u64,
    operation: &meerkat_core::exact_operation::ExactOperationIdentity<
        meerkat_core::LiveUserTurnCorrelation,
    >,
    worker_identity: &str,
) -> bool {
    let channel = operation.domain_correlation().channel_id().to_string();
    let operation_id =
        crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
    state.live_execution_runtime_id_by_channel.get(&channel)
        == Some(&crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
            runtime_id,
        ))
        && state
            .live_execution_fence_by_channel
            .get(&channel)
            .map(|value| value.0)
            == Some(fence_token)
        && state
            .live_execution_generation_by_channel
            .get(&channel)
            .map(|value| value.0)
            == Some(generation)
        && state
            .live_delegation_worker_identity_by_operation
            .get(&operation_id)
            .map(String::as_str)
            == Some(worker_identity)
}

/// Whether a worker-start resolution is admitted for this exact worker:
/// under the channel's current exact binding, or (mirroring the generated
/// `ResolveLiveDelegationWorkerStart` guards) once the operation's own channel
/// carries no runtime, fence, or generation binding at all, because it closed
/// after the start was authorized (Turbo S S104 R7), while its session is
/// still registered. Every open mints a fresh channel id, so a retired
/// channel id never aliases a later incarnation; a still-bound channel with a
/// different fence or generation is refused as before.
pub(super) fn live_delegation_worker_start_binding_admits(
    state: &crate::meerkat_machine::dsl::MeerkatMachineState,
    runtime_id: &crate::identifiers::LogicalRuntimeId,
    fence_token: u64,
    generation: u64,
    operation: &meerkat_core::exact_operation::ExactOperationIdentity<
        meerkat_core::LiveUserTurnCorrelation,
    >,
    worker_identity: &str,
) -> bool {
    if live_delegation_worker_binding_matches(
        state,
        runtime_id,
        fence_token,
        generation,
        operation,
        worker_identity,
    ) {
        return true;
    }
    let channel = operation.domain_correlation().channel_id().to_string();
    let operation_id =
        crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
    !state
        .live_execution_runtime_id_by_channel
        .contains_key(&channel)
        && !state.live_execution_fence_by_channel.contains_key(&channel)
        && !state
            .live_execution_generation_by_channel
            .contains_key(&channel)
        && state.session_id.is_some()
        && state
            .live_delegation_channel_by_operation
            .get(&operation_id)
            == Some(&channel)
        && state
            .live_delegation_worker_identity_by_operation
            .get(&operation_id)
            .map(String::as_str)
            == Some(worker_identity)
}

#[cfg(feature = "live")]
fn live_context_execution_binding_is_complete(
    state: &crate::meerkat_machine::dsl::MeerkatMachineState,
    channel: &str,
) -> Result<bool, &'static str> {
    let presence = [
        state
            .live_execution_runtime_id_by_channel
            .contains_key(channel),
        state.live_execution_fence_by_channel.contains_key(channel),
        state
            .live_execution_generation_by_channel
            .contains_key(channel),
        state.live_context_cursor_by_channel.contains_key(channel),
    ];
    if presence.iter().all(|present| !present) {
        return Ok(false);
    }
    presence
        .iter()
        .all(|present| *present)
        .then_some(true)
        .ok_or("active live channel has a partial experimental execution binding")
}

#[cfg(all(test, feature = "live"))]
mod live_context_mirror_tests {
    use super::*;

    #[cfg(feature = "test-support")]
    #[tokio::test]
    async fn existing_member_delegation_custody_survives_two_cold_runtime_restarts() {
        use crate::live_execution::{
            LiveDelegationRecoveryPhase, LiveDelegationWorkerOwnership,
            LiveDelegationWorkerTerminalKind,
        };
        let store: Arc<dyn crate::RuntimeStore> = Arc::new(crate::InMemoryRuntimeStore::new());
        let session_id = SessionId::new();
        let operation_id = {
            let machine = crate::MeerkatMachine::persistent_without_blobs(Arc::clone(&store))
                .expect("persistent machine");
            let _bindings = machine
                .prepare_bindings(session_id.clone())
                .await
                .expect("bindings");
            let admission = machine
                .__test_admit_confirmed_live_delegation(
                    &session_id,
                    "existing-console-member",
                    LiveDelegationWorkerOwnership::ExistingMember,
                    "confirmed voice work",
                )
                .await
                .expect("admit existing worker");
            let binding = machine
                .live_delegation_runtime_binding(
                    &session_id,
                    admission.operation().domain_correlation().channel_id(),
                )
                .await
                .expect("binding");
            machine
                .resolve_live_delegation_worker_start(
                    binding.runtime_id(),
                    binding.fence_token(),
                    binding.generation(),
                    &admission,
                    true,
                )
                .await
                .expect("persist worker running");
            admission.operation().operation_id().clone()
        };
        {
            let restarted = crate::MeerkatMachine::persistent_without_blobs(Arc::clone(&store))
                .expect("persistent machine");
            restarted
                .register_session(session_id.clone())
                .await
                .expect("cold restore");
            let snapshots = restarted
                .live_delegation_recovery_snapshots(&session_id)
                .await
                .expect("read cold restored custody");
            assert_eq!(snapshots.len(), 1);
            let snapshot = &snapshots[0];
            assert_eq!(snapshot.operation_id(), &operation_id);
            assert_eq!(
                snapshot.worker_ownership(),
                LiveDelegationWorkerOwnership::ExistingMember
            );
            assert_eq!(snapshot.phase(), LiveDelegationRecoveryPhase::Running);
            assert!(
                !restarted
                    .live_channel_is_active_for_session(&session_id, snapshot.channel_id(),)
                    .await
            );
            restarted
                .reconcile_revoked_live_delegation_worker_after_restart(
                    snapshot,
                    LiveDelegationWorkerTerminalKind::Completed,
                )
                .await
                .expect("settle recovered work without provider capability");
        }
        let restarted =
            crate::MeerkatMachine::persistent_without_blobs(store).expect("persistent machine");
        restarted
            .register_session(session_id.clone())
            .await
            .expect("second cold restore");
        let snapshot = restarted
            .live_delegation_recovery_snapshots(&session_id)
            .await
            .expect("settled custody")
            .remove(0);
        assert_eq!(
            snapshot.worker_ownership(),
            LiveDelegationWorkerOwnership::ExistingMember
        );
        assert_eq!(snapshot.phase(), LiveDelegationRecoveryPhase::Retired);
        assert!(snapshot.late());
        assert!(!snapshot.result_eligible());
    }

    #[derive(Default)]
    struct RecordingMirrorHost {
        runtime: Option<crate::MeerkatMachine>,
        appends: std::sync::Mutex<Vec<(String, String)>>,
        append_kinds: std::sync::Mutex<Vec<crate::live_execution::LiveContextAppendKind>>,
        bootstrap_barrier: Option<Arc<MirrorAppendBarrier>>,
        bootstrap_outcome: Option<meerkat_core::LiveAppendDeliveryOutcome>,
        first_append_barrier: Option<Arc<MirrorAppendBarrier>>,
        committed: std::sync::Mutex<
            Option<(
                meerkat_core::lifecycle::core_executor::BoundSessionCommit,
                String,
            )>,
        >,
        first_read_barrier: Option<Arc<MirrorAppendBarrier>>,
        reads: std::sync::atomic::AtomicUsize,
        /// Holds every ordinary context append (a pause-gated replay the
        /// provider never acknowledges while the user keeps speaking).
        context_append_barrier: Option<Arc<MirrorAppendBarrier>>,
        /// Ordered host and test events, to pin summary-before-result order.
        events: Arc<std::sync::Mutex<Vec<&'static str>>>,
    }

    struct MirrorAppendBarrier {
        entered: tokio::sync::Notify,
        release: tokio::sync::Semaphore,
    }

    #[derive(Default)]
    struct AmbiguousMirrorHost {
        appends: std::sync::Mutex<Vec<crate::live_execution::LiveContextAppendAuthority>>,
        recoveries: std::sync::Mutex<Vec<(String, String, u64)>>,
        fail_recovery: std::sync::atomic::AtomicBool,
        interrupt_on_close: bool,
        /// Holds every append in flight until the row releases it, so a row
        /// can act between an append's authorization and its resolution.
        append_barrier: Option<Arc<MirrorAppendBarrier>>,
    }

    #[async_trait::async_trait]
    impl crate::live_context_mirror::LiveContextMirrorHost for RecordingMirrorHost {
        async fn wait_bootstrap_control_ready(
            &self,
            _lease: &crate::live_execution::LiveContextPreparationLease,
        ) -> Result<(), String> {
            Ok(())
        }

        async fn append_bootstrap_context(
            &self,
            authority: crate::live_execution::LiveContextBootstrapAppendAuthority,
            context: String,
        ) -> Result<
            (
                crate::live_execution::LiveContextBootstrapAppendAuthority,
                meerkat_core::LiveAppendDeliveryOutcome,
            ),
            String,
        > {
            self.append_kinds
                .lock()
                .expect("append kinds")
                .push(authority.kind());
            self.appends
                .lock()
                .expect("append records")
                .push((authority.channel_id().to_string(), context));
            if let Some(barrier) = &self.bootstrap_barrier {
                barrier.entered.notify_one();
                barrier
                    .release
                    .acquire()
                    .await
                    .map_err(|error| error.to_string())?
                    .forget();
            }
            if self
                .bootstrap_outcome
                .unwrap_or(meerkat_core::LiveAppendDeliveryOutcome::Acknowledged)
                == meerkat_core::LiveAppendDeliveryOutcome::Acknowledged
            {
                self.runtime
                    .as_ref()
                    .ok_or("mock bootstrap ACK has no recorder")?
                    .record_live_context_bootstrap_ack_cut(&authority)
                    .await
                    .map_err(|error| error.to_string())?;
                self.events
                    .lock()
                    .expect("events")
                    .push("summary acknowledged");
            }
            Ok((
                authority,
                self.bootstrap_outcome
                    .unwrap_or(meerkat_core::LiveAppendDeliveryOutcome::Acknowledged),
            ))
        }

        async fn committed_boundary(
            &self,
            _session_id: &SessionId,
        ) -> Result<
            (
                meerkat_core::lifecycle::core_executor::BoundSessionCommit,
                String,
            ),
            String,
        > {
            if self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0
                && let Some(barrier) = &self.first_read_barrier
            {
                barrier.entered.notify_one();
                barrier
                    .release
                    .acquire()
                    .await
                    .map_err(|error| error.to_string())?
                    .forget();
            }
            self.committed
                .lock()
                .map_err(|_| "committed fixture lock poisoned".to_string())?
                .clone()
                .ok_or_else(|| "fixture has no committed snapshot".to_string())
        }

        async fn append_context(
            &self,
            authority: crate::live_execution::LiveContextAppendAuthority,
            context: String,
        ) -> Result<
            (
                crate::live_execution::LiveContextAppendAuthority,
                meerkat_core::LiveAppendDeliveryOutcome,
            ),
            String,
        > {
            self.append_kinds
                .lock()
                .expect("append kinds")
                .push(authority.kind());
            let first = {
                let mut appends = self
                    .appends
                    .lock()
                    .map_err(|_| "append record lock poisoned".to_string())?;
                appends.push((authority.channel_id().to_string(), context));
                appends.len() == 1
            };
            if first && let Some(barrier) = &self.first_append_barrier {
                barrier.entered.notify_one();
                barrier
                    .release
                    .acquire()
                    .await
                    .map_err(|error| error.to_string())?
                    .forget();
            }
            if let Some(barrier) = &self.context_append_barrier {
                barrier.entered.notify_one();
                barrier
                    .release
                    .acquire()
                    .await
                    .map_err(|error| error.to_string())?
                    .forget();
            }
            Ok((
                authority,
                meerkat_core::LiveAppendDeliveryOutcome::Acknowledged,
            ))
        }

        async fn recover_ambiguous_append(
            &self,
            _authority: crate::live_execution::LiveContextAmbiguityRecoveryAuthority,
        ) -> Result<(), String> {
            Err("unexpected ambiguity in acknowledged append fixture".to_string())
        }

        async fn recover_ambiguous_delegation_result(
            &self,
            _authority: crate::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority,
        ) -> Result<(), String> {
            Err("unexpected result ambiguity in context fixture".to_string())
        }
    }

    #[async_trait::async_trait]
    impl crate::live_context_mirror::LiveContextMirrorHost for AmbiguousMirrorHost {
        async fn append_context(
            &self,
            authority: crate::live_execution::LiveContextAppendAuthority,
            _context: String,
        ) -> Result<
            (
                crate::live_execution::LiveContextAppendAuthority,
                meerkat_core::LiveAppendDeliveryOutcome,
            ),
            String,
        > {
            self.appends
                .lock()
                .map_err(|_| "append record lock poisoned".to_string())?
                .push(authority.clone());
            if let Some(barrier) = &self.append_barrier {
                barrier.entered.notify_one();
                barrier
                    .release
                    .acquire()
                    .await
                    .map_err(|error| error.to_string())?
                    .forget();
            }
            Ok((
                authority,
                if self.interrupt_on_close {
                    meerkat_core::LiveAppendDeliveryOutcome::InterruptedByClose
                } else {
                    meerkat_core::LiveAppendDeliveryOutcome::Ambiguous
                },
            ))
        }

        async fn recover_ambiguous_append(
            &self,
            authority: crate::live_execution::LiveContextAmbiguityRecoveryAuthority,
        ) -> Result<(), String> {
            self.recoveries
                .lock()
                .map_err(|_| "recovery record lock poisoned".to_string())?
                .push((
                    authority.closing_channel_id().to_string(),
                    authority.replacement_channel_id().to_string(),
                    authority.canonical_seed_cursor(),
                ));
            if self.fail_recovery.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("physical replacement realization failed".to_string());
            }
            Ok(())
        }

        async fn recover_ambiguous_delegation_result(
            &self,
            _authority: crate::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority,
        ) -> Result<(), String> {
            Err("unexpected result ambiguity in context fixture".to_string())
        }
    }

    async fn prepared_experimental_live_machine_on(
        machine: crate::MeerkatMachine,
    ) -> (
        crate::MeerkatMachine,
        SessionId,
        meerkat_live::LiveChannelId,
    ) {
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register session");
        assert!(
            !machine
                .has_live_context_projection_target(&session_id)
                .await,
            "a registered session without a live channel has no projection target"
        );
        let registered = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read registered runtime epoch");
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::PrepareBindings {
                    agent_runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId(
                        "runtime-bound-experimental-live".to_string(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(41),
                    generation: Some(crate::meerkat_machine::dsl::Generation(0)),
                    runtime_epoch_id: registered.active_runtime_epoch_id,
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                    residency_owner: crate::meerkat_machine::dsl::SessionResidencyOwner::Session,
                },
                "test:PrepareBindings",
            )
            .await
            .expect("prepare exact runtime binding");
        let channel_id = meerkat_live::LiveChannelId::new("bound-experimental-live");
        let identity = meerkat_core::SessionLlmIdentity {
            model: "experimental-realtime-model".to_string(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        machine
            .resolve_live_open_admission(&session_id, &channel_id, &identity)
            .await
            .expect("admit exact live channel");
        (machine, session_id, channel_id)
    }

    /// The user's first utterance on a bound channel, as the coordinator
    /// reports it: a user provider turn start. Startup history that missed
    /// the provider open is released by this fact, a client delegation
    /// admission, or a queued row the channel will voice, and by nothing else.
    async fn user_speaks_on(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        turn_ref: &str,
    ) {
        let state = machine
            .session_dsl_state(session_id)
            .await
            .expect("read bound channel state");
        let channel = channel_id.to_string();
        let runtime_id = state
            .live_execution_runtime_id_by_channel
            .get(&channel)
            .cloned()
            .expect("bound execution runtime");
        let fence_token = *state
            .live_execution_fence_by_channel
            .get(&channel)
            .expect("bound execution fence");
        let generation = *state
            .live_execution_generation_by_channel
            .get(&channel)
            .expect("bound execution generation");
        machine
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
                    channel_id: channel,
                    runtime_id,
                    fence_token,
                    generation,
                    interaction_id: meerkat_core::InteractionId::new().to_string(),
                    provider_turn_ref: turn_ref.to_string(),
                },
                "test:UserSpeaks",
            )
            .await
            .expect("user provider turn starts");
    }

    /// Start the user turn `"first-user-turn"` through the public
    /// observation API (unlike [`user_speaks_on`], it registers the
    /// interaction the public finish completes).
    async fn user_turn_starts_on(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) {
        let state = machine
            .session_dsl_state(session_id)
            .await
            .expect("read bound channel state");
        let channel = channel_id.to_string();
        let fence_token = *state
            .live_execution_fence_by_channel
            .get(&channel)
            .expect("bound execution fence");
        let generation = *state
            .live_execution_generation_by_channel
            .get(&channel)
            .expect("bound execution generation");
        let provider_binding = meerkat_live::ProviderWebrtcBinding::new(
            channel_id.clone(),
            session_id.clone(),
            meerkat_live::LiveRuntimeBindingGeneration::new(generation.0),
            meerkat_live::LiveRuntimeBindingFence::new(fence_token.0),
        );
        let turn = meerkat_live::LiveSidebandTurnRef::__from_provider_observation(
            channel_id,
            "first-user-turn".into(),
            "provider-first-user-turn".into(),
        )
        .expect("turn");
        machine
            .observe_live_provider_turn_started(&meerkat_live::LiveSidebandObservation::new(
                provider_binding,
                meerkat_live::LiveSidebandObservationKind::TurnStarted {
                    turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("the user's turn starts");
    }

    /// The end of the user turn [`user_turn_starts_on`] opened, through the
    /// public observation API.
    async fn user_turn_finishes_on(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) {
        let state = machine
            .session_dsl_state(session_id)
            .await
            .expect("read bound channel state");
        let channel = channel_id.to_string();
        let fence_token = *state
            .live_execution_fence_by_channel
            .get(&channel)
            .expect("bound execution fence");
        let generation = *state
            .live_execution_generation_by_channel
            .get(&channel)
            .expect("bound execution generation");
        let provider_binding = meerkat_live::ProviderWebrtcBinding::new(
            channel_id.clone(),
            session_id.clone(),
            meerkat_live::LiveRuntimeBindingGeneration::new(generation.0),
            meerkat_live::LiveRuntimeBindingFence::new(fence_token.0),
        );
        let turn = meerkat_live::LiveSidebandTurnRef::__from_provider_observation(
            channel_id,
            "first-user-turn".into(),
            "provider-first-user-turn".into(),
        )
        .expect("turn");
        machine
            .observe_live_provider_turn_finished(&meerkat_live::LiveSidebandObservation::new(
                provider_binding,
                meerkat_live::LiveSidebandObservationKind::TurnFinished {
                    turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                    transcript: "first spoken input".into(),
                },
            ))
            .await
            .expect("the user's turn finishes");
    }

    /// A whole user turn (start and finish) through the public observation
    /// API, for tests that later drive their own provider turns.
    async fn user_turn_completes_on(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) {
        let state = machine
            .session_dsl_state(session_id)
            .await
            .expect("read bound channel state");
        let channel = channel_id.to_string();
        let fence_token = *state
            .live_execution_fence_by_channel
            .get(&channel)
            .expect("bound execution fence");
        let generation = *state
            .live_execution_generation_by_channel
            .get(&channel)
            .expect("bound execution generation");
        let provider_binding = meerkat_live::ProviderWebrtcBinding::new(
            channel_id.clone(),
            session_id.clone(),
            meerkat_live::LiveRuntimeBindingGeneration::new(generation.0),
            meerkat_live::LiveRuntimeBindingFence::new(fence_token.0),
        );
        let turn = meerkat_live::LiveSidebandTurnRef::__from_provider_observation(
            channel_id,
            "first-user-turn".into(),
            "provider-first-user-turn".into(),
        )
        .expect("turn");
        machine
            .observe_live_provider_turn_started(&meerkat_live::LiveSidebandObservation::new(
                provider_binding.clone(),
                meerkat_live::LiveSidebandObservationKind::TurnStarted {
                    turn: turn.clone(),
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("first user turn starts");
        machine
            .observe_live_provider_turn_finished(&meerkat_live::LiveSidebandObservation::new(
                provider_binding,
                meerkat_live::LiveSidebandObservationKind::TurnFinished {
                    turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                    transcript: "first spoken input".into(),
                },
            ))
            .await
            .expect("first user turn finishes");
    }

    #[tokio::test]
    async fn bootstrap_waits_for_the_first_user_turn_then_delivers_exactly_once() {
        use crate::live_execution::{LiveContextPreparationStage, LiveContextPreparationStatus};
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel_id, 1)
            .await
            .expect("reserve");
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("generate");
        let barrier = Arc::new(MirrorAppendBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let host = Arc::new(RecordingMirrorHost {
            runtime: Some(machine.clone()),
            bootstrap_barrier: Some(barrier.clone()),
            ..Default::default()
        });
        machine.set_live_context_mirror_host(host.clone());
        let delivery = tokio::spawn({
            let machine = machine.clone();
            let lease = lease.clone();
            async move {
                machine
                    .deliver_live_context_preparation(&lease, "held historical prefix".into())
                    .await
            }
        });
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        // Media is active, the summary is generated, and still nothing
        // reaches the provider: the user has not spoken.
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(500),
                barrier.entered.notified()
            )
            .await
            .is_err(),
            "the bootstrap append must not start before the first user turn"
        );
        assert_eq!(
            machine
                .live_context_preparation_status(&session_id, &channel_id)
                .await
                .expect("status"),
            LiveContextPreparationStatus::Preparing(LiveContextPreparationStage::Generating)
        );
        assert!(host.appends.lock().expect("records").is_empty());
        user_speaks_on(&machine, &session_id, &channel_id, "first-user-turn").await;
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_conversation_started_channels
                .get(channel_id.as_str())
                .copied(),
            Some(crate::meerkat_machine::dsl::LiveConversationStartCause::UserTurn),
            "the user turn records the conversation start on the channel"
        );
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            barrier.entered.notified(),
        )
        .await
        .expect("append begins once the user has spoken");
        barrier.release.add_permits(1);
        delivery.await.expect("delivery task").expect("ACK");
        assert_eq!(
            machine
                .live_context_preparation_status(&session_id, &channel_id)
                .await
                .expect("status"),
            LiveContextPreparationStatus::ProviderAcknowledged
        );
        {
            let records = host.appends.lock().expect("records");
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].1, "held historical prefix");
        }
        // Delivered once: the phase has moved on, so a second delivery is
        // refused and nothing more reaches the provider.
        assert!(
            machine
                .deliver_live_context_preparation(&lease, "held historical prefix".into())
                .await
                .is_err()
        );
        assert_eq!(host.appends.lock().expect("records").len(), 1);
    }

    /// A bootstrap summary in flight while the user keeps speaking (the
    /// user's provider turn stays open), with every ordinary context append
    /// held like a pause-gated replay. The summary is acknowledged when the
    /// test releases `summary`.
    #[allow(clippy::type_complexity)]
    async fn summary_in_flight_during_continuous_speech() -> (
        crate::MeerkatMachine,
        SessionId,
        meerkat_live::LiveChannelId,
        Arc<MirrorAppendBarrier>,
        Arc<MirrorAppendBarrier>,
        Arc<RecordingMirrorHost>,
        tokio::task::JoinHandle<Result<(), crate::RuntimeDriverError>>,
        crate::live_execution::LiveContextPreparationLease,
    ) {
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel_id, 1)
            .await
            .expect("reserve");
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("generate");
        let summary = Arc::new(MirrorAppendBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let replays = Arc::new(MirrorAppendBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let host = Arc::new(RecordingMirrorHost {
            runtime: Some(machine.clone()),
            bootstrap_barrier: Some(summary.clone()),
            context_append_barrier: Some(replays.clone()),
            ..Default::default()
        });
        machine.set_live_context_mirror_host(host.clone());
        let delivery = tokio::spawn({
            let machine = machine.clone();
            let lease = lease.clone();
            async move {
                machine
                    .deliver_live_context_preparation(&lease, "held historical prefix".into())
                    .await
            }
        });
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        // The user starts speaking and does not stop: the turn stays open.
        user_turn_starts_on(&machine, &session_id, &channel_id).await;
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            summary.entered.notified(),
        )
        .await
        .expect("the summary append is in flight");
        (
            machine, session_id, channel_id, summary, replays, host, delivery, lease,
        )
    }

    fn spawn_result_waiting_behind_barrier(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        events: Arc<std::sync::Mutex<Vec<&'static str>>>,
    ) -> tokio::task::JoinHandle<Result<(), crate::RuntimeDriverError>> {
        let machine = machine.clone();
        let session_id = session_id.clone();
        let channel_id = channel_id.clone();
        tokio::spawn(async move {
            let ready = machine
                .wait_live_context_ready_for_results(&session_id, &channel_id)
                .await;
            if ready.is_ok() {
                events.lock().expect("events").push("result released");
            }
            ready
        })
    }

    /// The S99 r1 shape. The user keeps speaking, a heard-speech replay is
    /// queued behind the summary, and a delegation result waits. The result
    /// waits for the summary's acknowledgement and is released by it, while
    /// the replay is still queued for the turn boundary. The replay then goes
    /// out after the summary when the turn ends.
    #[tokio::test]
    async fn a_result_is_released_on_the_summary_ack_while_speech_replays_still_wait() {
        let (machine, session_id, channel_id, summary, replays, host, delivery, lease) =
            summary_in_flight_during_continuous_speech().await;
        // The user kept speaking while the summary was in flight: one heard
        // utterance after the summary's reserved prefix.
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("covered by the summary"),
        ));
        let mut spoken = meerkat_core::UserMessage::text("spoken while the summary was pending");
        let observation = machine
            .record_live_context_observation(&lease, lease.new_observation_id())
            .await
            .expect("pre-ACK spoken admission")
            .observation_id()
            .clone();
        spoken.identity.realtime_origin = Some(
            serde_json::from_value(serde_json::json!({
                "session_id": session_id,
                "channel_id": channel_id,
                "canonical_row_sequence": 2,
                "context_observation_id": observation
            }))
            .expect("heard speech origin"),
        );
        session.push(meerkat_core::Message::User(spoken));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("committed session");
        machine
            .enqueue_committed_parent_session_boundary(&session_id, &committed, "store-tail")
            .await
            .expect("queue the replay");
        let mut result = spawn_result_waiting_behind_barrier(
            &machine,
            &session_id,
            &channel_id,
            host.events.clone(),
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), &mut result)
                .await
                .is_err(),
            "the result waits for the summary's acknowledgement"
        );
        summary.release.add_permits(1);
        tokio::time::timeout(std::time::Duration::from_secs(10), delivery)
            .await
            .expect("delivery completes")
            .expect("delivery task")
            .expect("summary ACK");
        tokio::time::timeout(std::time::Duration::from_secs(10), result)
            .await
            .expect("the result is not held by the queued replay")
            .expect("result task")
            .expect("barrier ready");
        assert_eq!(
            *host.events.lock().expect("events"),
            vec!["summary acknowledged", "result released"],
            "the summary precedes the result"
        );
        // The user is still speaking, so the replay is held for the turn
        // boundary: nothing was waiting on it.
        {
            let state = machine.session_dsl_state(&session_id).await.expect("state");
            assert!(
                state
                    .live_provider_turn_by_channel
                    .contains_key(channel_id.as_str()),
                "the user's turn is still open"
            );
            assert_eq!(
                state.live_context_queued_append_by_cursor.len(),
                1,
                "the replay is still queued when the result is released"
            );
        }
        // When the turn ends, the replay goes out after the summary on the
        // channel's owned drain.
        user_turn_finishes_on(&machine, &session_id, &channel_id).await;
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            replays.entered.notified(),
        )
        .await
        .expect("the replay append starts at the turn boundary");
        let appends = host.appends.lock().expect("records");
        assert_eq!(appends[0].1, "held historical prefix");
        assert!(
            appends
                .last()
                .is_some_and(|record| record.1.contains("spoken while the summary was pending")),
            "{appends:?}"
        );
    }

    /// One committed parent boundary: a row the summary's reserved prefix
    /// covers, then one row typed during the call.
    async fn commit_one_typed_row_after_the_reserved_prefix(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        typed: &str,
    ) {
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("covered by the summary"),
        ));
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text(typed),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("committed session");
        machine
            .enqueue_committed_parent_session_boundary(session_id, &committed, "store-tail")
            .await
            .expect("queue the typed row");
    }

    /// A summary that fails for good settles the bootstrap. The result that
    /// waited for it is released, the reserved history prefix is forgone,
    /// and the row committed during the call reaches the provider without
    /// any summary. Before, the failed state refused every result ("bootstrap
    /// delivery barrier failed") and froze the context cursor at 0 for the
    /// rest of the call: the delegated work ran, its answer reached the text
    /// conversation, and the voice kept promising to report back.
    #[tokio::test]
    async fn a_failed_summary_releases_the_result_and_the_rows_queued_behind_it() {
        use crate::live_execution::{LiveContextPreparationFailure, LiveContextPreparationStatus};
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel_id, 1)
            .await
            .expect("reserve");
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("generate");
        let host = Arc::new(RecordingMirrorHost {
            runtime: Some(machine.clone()),
            ..Default::default()
        });
        machine.set_live_context_mirror_host(host.clone());
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        user_turn_completes_on(&machine, &session_id, &channel_id).await;
        commit_one_typed_row_after_the_reserved_prefix(
            &machine,
            &session_id,
            "typed during the call",
        )
        .await;
        let mut result = spawn_result_waiting_behind_barrier(
            &machine,
            &session_id,
            &channel_id,
            host.events.clone(),
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), &mut result)
                .await
                .is_err(),
            "the result waits while the summary is still being generated"
        );
        {
            let state = machine.session_dsl_state(&session_id).await.expect("state");
            assert_eq!(state.live_context_cursor_by_channel[channel_id.as_str()], 0);
            assert_eq!(state.live_context_queued_append_by_cursor.len(), 1);
        }
        assert!(host.appends.lock().expect("records").is_empty());

        machine
            .fail_live_context_preparation(&lease, LiveContextPreparationFailure::Generation)
            .await
            .expect("the generation failure is recorded");

        tokio::time::timeout(std::time::Duration::from_secs(10), result)
            .await
            .expect("a failed summary does not hold the result")
            .expect("result task")
            .expect("the barrier is settled");
        assert_eq!(
            machine
                .live_context_preparation_status(&session_id, &channel_id)
                .await
                .expect("status"),
            LiveContextPreparationStatus::Failed(LiveContextPreparationFailure::Generation),
            "the failure stays visible: the call is degraded, not repaired"
        );
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("the rows behind the forgone prefix drain");
        {
            let state = machine.session_dsl_state(&session_id).await.expect("state");
            assert_eq!(
                state.live_context_cursor_by_channel[channel_id.as_str()],
                2,
                "the cursor crossed the reserved prefix and the typed row"
            );
            assert!(state.live_context_queued_append_by_cursor.is_empty());
        }
        {
            let records = host.appends.lock().expect("records");
            assert_eq!(records.len(), 1, "{records:?}");
            assert!(records[0].1.contains("typed during the call"));
            assert!(!records[0].1.contains("covered by the summary"));
        }
        assert_eq!(
            *host.append_kinds.lock().expect("append kinds"),
            [crate::live_execution::LiveContextAppendKind::Ordinary],
            "no history bootstrap was ever sent"
        );
        assert_eq!(
            *host.events.lock().expect("events"),
            vec!["result released"],
            "no summary was acknowledged before the result"
        );
        // The channel keeps working: a later typed row is delivered too.
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        for text in [
            "covered by the summary",
            "typed during the call",
            "typed after the failure",
        ] {
            session.push(meerkat_core::Message::User(
                meerkat_core::UserMessage::text(text),
            ));
        }
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("committed follow-up");
        machine
            .enqueue_committed_parent_session_boundary(&session_id, &committed, "store-tail")
            .await
            .expect("queue follow-up");
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("follow-up delivered");
        assert!(
            host.appends
                .lock()
                .expect("records")
                .last()
                .is_some_and(|record| record.1.contains("typed after the failure"))
        );
    }

    /// The summary can fail before the channel is bound (its capture or its
    /// generation ends while the offer is still being answered). The failed
    /// bootstrap is then forgone by the first drain after the binding, so a
    /// row committed during the call is delivered and a result is never
    /// held.
    #[tokio::test]
    async fn a_summary_that_failed_before_the_channel_was_bound_is_forgone_once_it_is() {
        use crate::live_execution::{LiveContextPreparationFailure, LiveContextPreparationStatus};
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel_id, 1)
            .await
            .expect("reserve");
        machine
            .fail_live_context_preparation(&lease, LiveContextPreparationFailure::TimedOut)
            .await
            .expect("the capture failure is recorded before the channel is bound");
        let host = Arc::new(RecordingMirrorHost {
            runtime: Some(machine.clone()),
            ..Default::default()
        });
        machine.set_live_context_mirror_host(host.clone());
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        user_turn_completes_on(&machine, &session_id, &channel_id).await;
        machine
            .wait_live_context_ready_for_results(&session_id, &channel_id)
            .await
            .expect("a failed summary never holds a result");
        commit_one_typed_row_after_the_reserved_prefix(
            &machine,
            &session_id,
            "typed after an early failure",
        )
        .await;
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("the row drains behind the forgone prefix");
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_cursor_by_channel[channel_id.as_str()],
            2
        );
        assert!(
            host.appends
                .lock()
                .expect("records")
                .last()
                .is_some_and(|record| record.1.contains("typed after an early failure"))
        );
        assert_eq!(
            machine
                .live_context_preparation_status(&session_id, &channel_id)
                .await
                .expect("status"),
            LiveContextPreparationStatus::Failed(LiveContextPreparationFailure::TimedOut)
        );
    }

    #[tokio::test]
    async fn bootstrap_held_for_the_user_turn_is_cancelled_when_the_channel_closes_first() {
        use crate::live_execution::{LiveContextPreparationFailure, LiveContextPreparationStatus};
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel_id, 1)
            .await
            .expect("reserve");
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("generate");
        let host = Arc::new(RecordingMirrorHost {
            runtime: Some(machine.clone()),
            ..Default::default()
        });
        machine.set_live_context_mirror_host(host.clone());
        let delivery = tokio::spawn({
            let machine = machine.clone();
            let lease = lease.clone();
            async move {
                machine
                    .deliver_live_context_preparation(&lease, "never heard".into())
                    .await
            }
        });
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        // The channel closes before anyone speaks: the held summary is
        // cancelled, never appended.
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AbandonLiveOpenAdmission {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                },
                "test:close-before-speech",
            )
            .await
            .expect("close");
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(2), delivery)
                .await
                .expect("delivery settles")
                .expect("delivery task")
                .is_err(),
            "a cancelled lease never delivers"
        );
        assert!(host.appends.lock().expect("records").is_empty());
        assert_eq!(
            machine
                .live_context_preparation_status(&session_id, &channel_id)
                .await
                .expect("status"),
            LiveContextPreparationStatus::Failed(LiveContextPreparationFailure::Cancelled)
        );
    }

    #[tokio::test]
    async fn bootstrap_slow_ack_allows_media_and_commits_then_drains_exact_tail() {
        use crate::live_execution::{LiveContextPreparationStage, LiveContextPreparationStatus};
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel_id, 1)
            .await
            .expect("reserve");
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("generate");
        let barrier = Arc::new(MirrorAppendBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let host = Arc::new(RecordingMirrorHost {
            runtime: Some(machine.clone()),
            bootstrap_barrier: Some(barrier.clone()),
            ..Default::default()
        });
        let mut delivery = Box::pin({
            let machine = machine.clone();
            let lease = lease.clone();
            async move {
                machine
                    .deliver_live_context_preparation(&lease, "frozen historical prefix".into())
                    .await
            }
        });
        assert!(
            futures::poll!(&mut delivery).is_pending(),
            "fast summary waits for media binding before requiring the host"
        );
        let delivery = tokio::spawn(delivery);
        machine.set_live_context_mirror_host(host.clone());
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        user_turn_completes_on(&machine, &session_id, &channel_id).await;
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            barrier.entered.notified(),
        )
        .await
        .expect("append began");
        assert_eq!(
            machine
                .live_context_preparation_status(&session_id, &channel_id)
                .await
                .expect("status"),
            LiveContextPreparationStatus::Preparing(LiveContextPreparationStage::Delivering)
        );
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("old source"),
        ));
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("new typed correction"),
        ));
        let mut spoken =
            meerkat_core::UserMessage::text("spoken correction while history is pending");
        let spoken_observation = machine
            .record_live_context_observation(&lease, lease.new_observation_id())
            .await
            .expect("pre-ACK spoken admission")
            .observation_id()
            .clone();
        spoken.identity.realtime_origin = Some(
            serde_json::from_value(serde_json::json!({
                "session_id": session_id,
                "channel_id": channel_id,
                "canonical_row_sequence": 3,
                "context_observation_id": spoken_observation
            }))
            .expect("stored exact live origin"),
        );
        session.push(meerkat_core::Message::User(spoken));
        let assistant_observation = machine
            .record_live_context_observation(&lease, lease.new_observation_id())
            .await
            .expect("pre-ACK assistant admission")
            .observation_id()
            .clone();
        let mut assistant_snapshot = meerkat_core::types::BlockAssistantMessage::snapshot(vec![
            meerkat_core::AssistantBlock::Transcript {
                text: "unmeasured assistant snapshot".into(),
                source: meerkat_core::types::TranscriptSource::SpokenUnmeasured,
                meta: None,
            },
        ]);
        assistant_snapshot.identity.realtime_origin = Some(
            serde_json::from_value(serde_json::json!({
                "session_id": session_id, "channel_id": channel_id, "canonical_row_sequence": 4,
                "context_observation_id": assistant_observation
            }))
            .expect("assistant source origin"),
        );
        session.push(meerkat_core::Message::BlockAssistant(assistant_snapshot));
        let mut non_text = meerkat_core::UserMessage::text("   ");
        non_text.identity.realtime_origin = Some(
            serde_json::from_value(serde_json::json!({
                "session_id": session_id,
                "channel_id": channel_id,
                "canonical_row_sequence": 5
            }))
            .expect("exact no-payload native origin"),
        );
        session.push(meerkat_core::Message::User(non_text));
        let mut mixed = meerkat_core::types::BlockAssistantMessage::snapshot(vec![
            meerkat_core::AssistantBlock::Text {
                text: "written companion".into(),
                meta: None,
            },
            meerkat_core::AssistantBlock::Transcript {
                text: "unmeasured companion".into(),
                source: meerkat_core::types::TranscriptSource::SpokenUnmeasured,
                meta: None,
            },
        ]);
        let mixed_observation = machine
            .record_live_context_observation(&lease, lease.new_observation_id())
            .await
            .expect("pre-ACK mixed admission")
            .observation_id()
            .clone();
        mixed.identity.realtime_origin = Some(
            serde_json::from_value(serde_json::json!({
                "session_id": session_id,
                "channel_id": channel_id,
                "canonical_row_sequence": 6,
                "context_observation_id": mixed_observation
            }))
            .expect("exact mixed native origin"),
        );
        session.push(meerkat_core::Message::BlockAssistant(mixed));
        assert_eq!(
            session.messages().len(),
            6,
            "one canonical turn per source input"
        );
        let session = Arc::new(session);
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(session.clone())
                .expect("committed session");
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            machine.enqueue_committed_parent_session_boundary(
                &session_id,
                &committed,
                "store-tail",
            ),
        )
        .await
        .expect("summary I/O holds no projection lock")
        .expect("queue exact tail");
        {
            let queued = machine
                .shared
                .live_context_queued_rows
                .lock()
                .expect("queued rows");
            let non_text = queued
                .get(&(session_id.clone(), 5))
                .expect("no-payload row");
            assert_eq!(non_text.row().disposition(), meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::AlreadyPresentInLiveChannel);
            assert!(!non_text.is_causal_reassertion());
            assert!(non_text.provider_context().is_none());
        }
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_cursor_by_channel[channel_id.as_str()],
            0
        );
        assert_eq!(host.appends.lock().expect("records").len(), 1);
        barrier.release.add_permits(1);
        delivery.await.expect("delivery task").expect("ACK");
        machine
            .wait_live_context_ready_for_results(&session_id, &channel_id)
            .await
            .expect("summary acknowledged");
        // Results no longer wait for the tail; join the channel's owned drain
        // to observe the exact tail.
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("tail drained");
        {
            let records = host.appends.lock().expect("records");
            assert_eq!(records.len(), 4);
            assert_eq!(records[0].1, "frozen historical prefix");
            assert!(records[1].1.contains("new typed correction"));
            assert!(!records[1].1.contains("old source"));
            // The superseded typed row carries the speech that superseded
            // it, after it, in one append.
            let typed_at = records[1]
                .1
                .find("new typed correction")
                .expect("typed row");
            let heading_at = records[1]
                .1
                .find(crate::live_execution::LIVE_SUPERSEDING_SPEECH_HEADING)
                .expect("superseding heading");
            let spoken_at = records[1]
                .1
                .find("spoken correction while history is pending")
                .expect("superseding speech rides with the typed row");
            assert!(typed_at < heading_at && heading_at < spoken_at);
            // The causal tail behind it (the heard speech and the
            // assistant's own unmeasured output) replays as ONE append, in
            // canonical order (Turbo S S99: one append per row was answered
            // row by row).
            let tail = &records[2].1;
            let spoken_at = tail
                .find("spoken correction while history is pending")
                .expect("heard speech in the tail");
            let snapshot_at = tail
                .find("unmeasured assistant snapshot")
                .expect("assistant output in the tail");
            assert!(spoken_at < snapshot_at);
            assert!(tail.contains("spoken_unmeasured"));
            assert!(!tail.contains("written companion"));
            assert!(records[3].1.contains("written companion"));
            assert!(records[3].1.contains("unmeasured companion"));
            assert!(records[3].1.contains("spoken_unmeasured"));
        }
        // The typed correction waited behind the summary while the channel
        // heard the newer spoken correction: voicing it now would make it
        // the newest fact, so the generated edge sends it quietly, framed as
        // a late typed row rather than as heard speech.
        assert_eq!(
            *host.append_kinds.lock().expect("append kinds"),
            [
                crate::live_execution::LiveContextAppendKind::HistoryBootstrap,
                crate::live_execution::LiveContextAppendKind::SupersededTypedRow,
                crate::live_execution::LiveContextAppendKind::CausalReassertion,
                crate::live_execution::LiveContextAppendKind::CausalReassertion,
            ]
        );
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_cursor_by_channel[channel_id.as_str()],
            6
        );
        // A typed row committed after the drain, with nothing newer heard on
        // the channel, is conversational input the provider has not heard:
        // it stays voiced.
        let mut session = (*session).clone();
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("fresh typed follow-up"),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("committed follow-up");
        machine
            .enqueue_committed_parent_session_boundary(&session_id, &committed, "store-tail")
            .await
            .expect("queue follow-up");
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("follow-up delivered");
        assert_eq!(
            host.append_kinds.lock().expect("append kinds").last(),
            Some(&crate::live_execution::LiveContextAppendKind::Ordinary)
        );
        assert!(
            host.appends
                .lock()
                .expect("records")
                .last()
                .is_some_and(|record| record.1.contains("fresh typed follow-up"))
        );
    }

    /// What the channel heard after a typed row that waits behind the late
    /// summary.
    enum HeardAfterTyped {
        /// Only the assistant's own observed speech.
        AssistantOnly,
        /// The user said something aloud (any topic).
        UserSpeech,
    }

    /// How the typed row behind the late summary was submitted.
    #[derive(Clone, Copy)]
    enum TypedRowStamp {
        /// No turn-input stamp (the voiced typed row).
        Unstamped,
        /// A host-typed turn (the text chat, `TranscriptTurnInput::TypedText`).
        TextChat,
        /// The same turn with its reply committed alongside it.
        TextChatPair,
    }

    /// Drive one typed row (canonical row 2) behind a late summary that is
    /// still being delivered, followed by one row the channel heard live
    /// (row 3), and return the append kinds in delivery order.
    async fn typed_row_append_kinds_after(
        heard: HeardAfterTyped,
    ) -> Vec<(crate::live_execution::LiveContextAppendKind, String)> {
        typed_row_append_kinds_after_stamped(heard, TypedRowStamp::Unstamped).await
    }

    async fn typed_row_append_kinds_after_stamped(
        heard: HeardAfterTyped,
        stamp: TypedRowStamp,
    ) -> Vec<(crate::live_execution::LiveContextAppendKind, String)> {
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel_id, 1)
            .await
            .expect("reserve");
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("generate");
        let barrier = Arc::new(MirrorAppendBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let host = Arc::new(RecordingMirrorHost {
            runtime: Some(machine.clone()),
            bootstrap_barrier: Some(barrier.clone()),
            ..Default::default()
        });
        let delivery = tokio::spawn({
            let machine = machine.clone();
            let lease = lease.clone();
            async move {
                machine
                    .deliver_live_context_preparation(&lease, "frozen historical prefix".into())
                    .await
            }
        });
        machine.set_live_context_mirror_host(host.clone());
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        user_turn_completes_on(&machine, &session_id, &channel_id).await;
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            barrier.entered.notified(),
        )
        .await
        .expect("append began");
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("old source"),
        ));
        let mut typed = meerkat_core::UserMessage::text("typed request while history is pending");
        if matches!(stamp, TypedRowStamp::TextChat | TypedRowStamp::TextChatPair) {
            typed.identity.turn_input = Some(meerkat_core::types::TranscriptTurnInput::TypedText);
        }
        session.push(meerkat_core::Message::User(typed));
        let with_reply = matches!(stamp, TypedRowStamp::TextChatPair);
        if with_reply {
            let mut reply = meerkat_core::types::BlockAssistantMessage::snapshot(vec![
                meerkat_core::AssistantBlock::Text {
                    text: "typed reply while history is pending".into(),
                    meta: None,
                },
            ]);
            reply.identity.turn_input = Some(meerkat_core::types::TranscriptTurnInput::TypedText);
            session.push(meerkat_core::Message::BlockAssistant(reply));
        }
        let observation = machine
            .record_live_context_observation(&lease, lease.new_observation_id())
            .await
            .expect("pre-ACK admission")
            .observation_id()
            .clone();
        let origin = serde_json::from_value(serde_json::json!({
            "session_id": session_id,
            "channel_id": channel_id,
            "canonical_row_sequence": if with_reply { 4 } else { 3 },
            "context_observation_id": observation
        }))
        .expect("stored exact live origin");
        match heard {
            HeardAfterTyped::AssistantOnly => {
                let mut assistant = meerkat_core::types::BlockAssistantMessage::snapshot(vec![
                    meerkat_core::AssistantBlock::Transcript {
                        text: "assistant speech while history is pending".into(),
                        source: meerkat_core::types::TranscriptSource::SpokenUnmeasured,
                        meta: None,
                    },
                ]);
                assistant.identity.realtime_origin = Some(origin);
                session.push(meerkat_core::Message::BlockAssistant(assistant));
            }
            HeardAfterTyped::UserSpeech => {
                let mut spoken = meerkat_core::UserMessage::text("an unrelated remark said aloud");
                spoken.identity.realtime_origin = Some(origin);
                session.push(meerkat_core::Message::User(spoken));
            }
        }
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("committed session");
        machine
            .enqueue_committed_parent_session_boundary(&session_id, &committed, "store-tail")
            .await
            .expect("queue exact tail");
        barrier.release.add_permits(1);
        delivery.await.expect("delivery task").expect("ACK");
        machine
            .wait_live_context_ready_for_results(&session_id, &channel_id)
            .await
            .expect("summary acknowledged");
        // Results no longer wait for the tail; join the channel's owned drain
        // to observe the exact tail.
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("tail drained");
        let kinds = host.append_kinds.lock().expect("append kinds").clone();
        let texts: Vec<String> = host
            .appends
            .lock()
            .expect("records")
            .iter()
            .map(|record| record.1.clone())
            .collect();
        kinds.into_iter().zip(texts).collect()
    }

    /// The assistant's own speech never supersedes a typed row the provider
    /// has not received: the typed request is still voiced after the summary.
    #[tokio::test]
    async fn typed_row_followed_only_by_assistant_speech_stays_voiced() {
        assert_eq!(
            typed_row_append_kinds_after(HeardAfterTyped::AssistantOnly)
                .await
                .into_iter()
                .map(|(kind, _)| kind)
                .collect::<Vec<_>>(),
            [
                crate::live_execution::LiveContextAppendKind::HistoryBootstrap,
                crate::live_execution::LiveContextAppendKind::Ordinary,
                crate::live_execution::LiveContextAppendKind::CausalReassertion,
            ]
        );
    }

    /// Newer user speech on an unrelated topic supersedes a held typed row
    /// too: the machine has no semantic test for a correction, and voiced
    /// after the speech a typed row became the newest fact (S99). The typed
    /// request itself still reaches the model as a SupersededTypedRow, whose
    /// facade framing (`LIVE_SUPERSEDED_TYPED_PREFIX`) orders it before the
    /// newer speech and says a request that speech did not replace still
    /// needs a response, so the model decides; nothing is dropped.
    #[tokio::test]
    async fn typed_row_followed_by_unrelated_user_speech_still_reaches_the_model() {
        let appends = typed_row_append_kinds_after(HeardAfterTyped::UserSpeech).await;
        assert_eq!(
            appends.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
            [
                crate::live_execution::LiveContextAppendKind::HistoryBootstrap,
                crate::live_execution::LiveContextAppendKind::SupersededTypedRow,
                crate::live_execution::LiveContextAppendKind::CausalReassertion,
            ]
        );
        assert!(
            appends[1]
                .1
                .contains("typed request while history is pending"),
            "the typed request is delivered, not dropped: {:?}",
            appends[1].1
        );
    }

    /// S99's shape with the text chat (#1623): a typed correction held
    /// behind the late summary while the user said something newer aloud is
    /// still a superseded typed row. Framed as current text chat, the stale
    /// typed value outranked the later spoken correction (S99 "current",
    /// 3/10); the generated superseded edge keys on the queued text-chat
    /// disposition, so it keeps the superseded framing on the quiet lane.
    #[tokio::test]
    async fn superseded_text_chat_row_keeps_superseded_framing() {
        let appends = typed_row_append_kinds_after_stamped(
            HeardAfterTyped::UserSpeech,
            TypedRowStamp::TextChat,
        )
        .await;
        assert_eq!(
            appends.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
            [
                crate::live_execution::LiveContextAppendKind::HistoryBootstrap,
                crate::live_execution::LiveContextAppendKind::SupersededTypedRow,
                crate::live_execution::LiveContextAppendKind::CausalReassertion,
            ]
        );
        assert!(
            appends[1]
                .1
                .contains("typed request while history is pending"),
            "the typed row is delivered, not dropped: {:?}",
            appends[1].1
        );
    }

    #[tokio::test]
    async fn newer_user_speech_supersedes_both_rows_of_a_text_chat_pair() {
        use crate::live_execution::LiveContextAppendKind;
        let appends = typed_row_append_kinds_after_stamped(
            HeardAfterTyped::UserSpeech,
            TypedRowStamp::TextChatPair,
        )
        .await;
        assert_eq!(
            appends.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
            [
                LiveContextAppendKind::HistoryBootstrap,
                LiveContextAppendKind::SupersededTypedRow,
                LiveContextAppendKind::SupersededTypedRow,
                LiveContextAppendKind::CausalReassertion,
            ]
        );
        assert!(
            appends[1]
                .1
                .contains("typed request while history is pending")
        );
        assert!(
            appends[2]
                .1
                .contains("typed reply while history is pending")
        );
        for (_, text) in &appends[1..=2] {
            assert!(text.contains("an unrelated remark said aloud"));
        }
    }

    /// The same text-chat row with only the assistant's own speech after it
    /// is not superseded: it keeps the quiet text-chat framing.
    #[tokio::test]
    async fn unsuperseded_text_chat_row_keeps_text_chat_framing() {
        assert_eq!(
            typed_row_append_kinds_after_stamped(
                HeardAfterTyped::AssistantOnly,
                TypedRowStamp::TextChat,
            )
            .await
            .into_iter()
            .map(|(kind, _)| kind)
            .collect::<Vec<_>>(),
            [
                crate::live_execution::LiveContextAppendKind::HistoryBootstrap,
                crate::live_execution::LiveContextAppendKind::TextChatReplay,
                crate::live_execution::LiveContextAppendKind::CausalReassertion,
            ]
        );
    }

    #[tokio::test]
    async fn bootstrap_owner_close_cancels_generation_and_fences_late_delivery() {
        use crate::live_execution::{LiveContextPreparationFailure, LiveContextPreparationStatus};
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel_id, 8)
            .await
            .expect("reserve");
        let old_source = machine
            .record_live_context_observation(&lease, lease.new_observation_id())
            .await
            .expect("pending source admission");
        assert_eq!(old_source.ordinal(), 1);
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("generating");
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        user_speaks_on(
            &machine,
            &session_id,
            &channel_id,
            "bootstrap_owner_close_cancels_generation_and_fences_late_delivery-user-turn",
        )
        .await;
        let append = machine
            .authorize_live_context_bootstrap_append(&lease, "old summary")
            .await
            .expect("sealed send");
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AbandonLiveOpenAdmission {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                },
                "test:close-bootstrap",
            )
            .await
            .expect("close");
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            lease.cancellation_token().cancelled(),
        )
        .await
        .expect("job cancellation signalled");
        assert_eq!(
            machine
                .live_context_preparation_status(&session_id, &channel_id)
                .await
                .expect("status"),
            LiveContextPreparationStatus::Failed(LiveContextPreparationFailure::Cancelled)
        );
        let replacement = meerkat_core::LiveChannelId::new("replacement-bootstrap");
        let identity = meerkat_core::SessionLlmIdentity {
            model: "experimental-realtime-model".into(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        machine
            .resolve_live_open_admission(&session_id, &replacement, &identity)
            .await
            .expect("reopen");
        machine
            .resolve_live_execution_mode_admission(
                &session_id,
                &replacement,
                "test-function-bridge",
                meerkat_core::LiveExecutionMode::FunctionBridge,
                meerkat_core::LiveExecutionCapabilities {
                    function_bridge: true,
                    client_context: false,
                },
            )
            .await
            .expect("mode");
        let (_, new_lease) = machine
            .stage_experimental_live_execution_with_preparation(&session_id, &replacement, 10)
            .await
            .expect("new exact reservation");
        assert!(
            machine
                .record_live_context_observation(&new_lease, old_source.observation_id().clone())
                .await
                .is_err(),
            "an old scoped identifier cannot become a new-channel admission"
        );
        let new_source = machine
            .record_live_context_observation(&new_lease, new_lease.new_observation_id())
            .await
            .expect("new pending scope");
        assert_eq!(new_source.ordinal(), 1);
        bind_experimental_live_machine(&machine, &session_id, &replacement, 0).await;
        assert!(
            machine
                .record_live_context_bootstrap_ack_cut(&append)
                .await
                .is_err()
        );
        assert!(
            machine
                .resolve_live_context_bootstrap_append(
                    &append,
                    meerkat_core::LiveAppendDeliveryOutcome::Acknowledged
                )
                .await
                .is_err()
        );
        assert!(!new_lease.cancellation_token().is_cancelled());
        assert_eq!(
            machine
                .live_context_preparation_status(&session_id, &replacement)
                .await
                .expect("new channel status"),
            LiveContextPreparationStatus::Preparing(
                crate::live_execution::LiveContextPreparationStage::Capturing
            )
        );
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("replacement state")
                .live_context_cursor_by_channel[replacement.as_str()],
            0
        );
    }

    /// Turbo S S99 (7f770753 R3): the causal tail (rows the channel heard
    /// while the summary was prepared, replayed after it) goes out as ONE
    /// quiet append carrying every row in order, not one append per row; the
    /// ordinary row behind it follows on its own edge, never interleaved.
    #[tokio::test]
    async fn the_causal_tail_replays_as_one_append_before_the_next_row() {
        use crate::live_execution::LiveContextAppendKind;
        let (machine, session_id, channel) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel, 0)
            .await
            .expect("reservation");
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("generator");
        bind_experimental_live_machine(&machine, &session_id, &channel, 0).await;
        user_turn_completes_on(&machine, &session_id, &channel).await;
        let bootstrap = machine
            .authorize_live_context_bootstrap_append(&lease, "late summary")
            .await
            .expect("summary authority");
        let mut heard = Vec::new();
        for _ in 0..3 {
            heard.push(
                machine
                    .record_live_context_observation(&lease, lease.new_observation_id())
                    .await
                    .expect("heard row observed while the summary was prepared")
                    .observation_id()
                    .clone(),
            );
        }
        machine
            .record_live_context_bootstrap_ack_cut(&bootstrap)
            .await
            .expect("ACK cut");
        machine
            .resolve_live_context_bootstrap_append(
                &bootstrap,
                meerkat_core::LiveAppendDeliveryOutcome::Acknowledged,
            )
            .await
            .expect("summary ACK");
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        for (index, (observation, text)) in heard
            .iter()
            .zip(["heard level nine", "heard I don't know yet", "heard cobalt"])
            .enumerate()
        {
            let mut row = meerkat_core::UserMessage::text(text);
            row.identity.realtime_origin = Some(
                serde_json::from_value(serde_json::json!({
                    "session_id": session_id, "channel_id": channel,
                    "canonical_row_sequence": index + 1,
                    "context_observation_id": observation
                }))
                .expect("heard origin"),
            );
            session.push(meerkat_core::Message::User(row));
        }
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("a later row"),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("canonical prefix");
        machine
            .enqueue_committed_parent_session_boundary(&session_id, &committed, "tail")
            .await
            .expect("queue the tail and the later row");
        let host = Arc::new(RecordingMirrorHost::default());
        machine.set_live_context_mirror_host(host.clone());
        machine
            .drain_live_context_outbox_for_channel(&session_id, &channel)
            .await
            .expect("drain");

        let kinds = host.append_kinds.lock().expect("kinds").clone();
        let appends = host.appends.lock().expect("appends").clone();
        assert_eq!(
            kinds,
            vec![
                LiveContextAppendKind::CausalReassertion,
                LiveContextAppendKind::Ordinary
            ],
            "one append for the whole tail, then the later row: {appends:?}"
        );
        let tail = &appends[0].1;
        let positions: Vec<usize> = ["heard level nine", "heard I don't know yet", "heard cobalt"]
            .iter()
            .map(|text| {
                tail.find(text)
                    .expect("every heard row rides the one append")
            })
            .collect();
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "the rows keep their order"
        );
        assert!(appends[1].1.contains("a later row"));
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_cursor_by_channel[channel.as_str()],
            4,
            "the cursor covers the tail and the later row"
        );
    }

    /// A row committed while a causal-tail batch is still in flight queues
    /// above the batch's last cursor: the shell keeps the carried rows in its
    /// queue until the append resolves, so classification never re-offers a
    /// row the batch carries, and the generated enqueue guard
    /// (canonical_cursor_is_above_the_pending_append) never refuses it.
    #[tokio::test]
    async fn a_row_committed_during_an_in_flight_tail_batch_queues_above_it() {
        use crate::live_execution::LiveContextAppendKind;
        let (machine, session_id, channel) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel, 0)
            .await
            .expect("reservation");
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("generator");
        bind_experimental_live_machine(&machine, &session_id, &channel, 0).await;
        user_turn_completes_on(&machine, &session_id, &channel).await;
        let bootstrap = machine
            .authorize_live_context_bootstrap_append(&lease, "late summary")
            .await
            .expect("summary authority");
        let mut heard = Vec::new();
        for _ in 0..3 {
            heard.push(
                machine
                    .record_live_context_observation(&lease, lease.new_observation_id())
                    .await
                    .expect("heard row observed while the summary was prepared")
                    .observation_id()
                    .clone(),
            );
        }
        machine
            .record_live_context_bootstrap_ack_cut(&bootstrap)
            .await
            .expect("ACK cut");
        machine
            .resolve_live_context_bootstrap_append(
                &bootstrap,
                meerkat_core::LiveAppendDeliveryOutcome::Acknowledged,
            )
            .await
            .expect("summary ACK");
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        for (index, (observation, text)) in heard
            .iter()
            .zip(["heard level nine", "heard I don't know yet", "heard cobalt"])
            .enumerate()
        {
            let mut row = meerkat_core::UserMessage::text(text);
            row.identity.realtime_origin = Some(
                serde_json::from_value(serde_json::json!({
                    "session_id": session_id, "channel_id": channel,
                    "canonical_row_sequence": index + 1,
                    "context_observation_id": observation
                }))
                .expect("heard origin"),
            );
            session.push(meerkat_core::Message::User(row));
        }
        let tail_only = meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(
            Arc::new(session.clone()),
        )
        .expect("canonical tail");
        machine
            .enqueue_committed_parent_session_boundary(&session_id, &tail_only, "tail")
            .await
            .expect("queue the tail");
        let barrier = Arc::new(MirrorAppendBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let host = Arc::new(RecordingMirrorHost {
            first_append_barrier: Some(barrier.clone()),
            ..Default::default()
        });
        machine.set_live_context_mirror_host(host.clone());
        let drain = tokio::spawn({
            let machine = machine.clone();
            let session_id = session_id.clone();
            let channel = channel.clone();
            async move {
                machine
                    .drain_live_context_outbox_for_channel(&session_id, &channel)
                    .await
            }
        });
        barrier.entered.notified().await;

        // The batch for cursors 1..=3 is in flight; a later row commits now.
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("a row committed mid-batch"),
        ));
        let with_later =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("canonical prefix");
        let queued = machine
            .enqueue_committed_parent_session_boundary(&session_id, &with_later, "later")
            .await
            .expect("a row above the in-flight batch is admitted");
        assert_eq!(
            queued, 1,
            "only the new row is classified, never a carried one"
        );
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        let pending = state.live_context_pending_append_by_channel[channel.as_str()].clone();
        assert_eq!(
            state.live_context_pending_next_cursor_by_append[pending.as_str()],
            3,
            "the in-flight batch covers the whole tail"
        );
        assert_eq!(
            state
                .live_context_queued_append_by_cursor
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            vec![4],
            "the new row queues above the batch's last cursor"
        );

        barrier.release.add_permits(1);
        drain.await.expect("drain task").expect("drain");
        machine
            .drain_live_context_outbox_for_channel(&session_id, &channel)
            .await
            .expect("drain the later row");
        let kinds = host.append_kinds.lock().expect("kinds").clone();
        let appends = host.appends.lock().expect("appends").clone();
        assert_eq!(
            kinds,
            vec![
                LiveContextAppendKind::CausalReassertion,
                LiveContextAppendKind::Ordinary
            ],
            "the tail once, then the later row once: {appends:?}"
        );
        assert!(!appends[0].1.contains("a row committed mid-batch"));
        assert!(appends[1].1.contains("a row committed mid-batch"));
        assert!(!appends[1].1.contains("heard cobalt"));
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_cursor_by_channel[channel.as_str()],
            4
        );
    }

    #[tokio::test]
    async fn bootstrap_recovery_ack_retires_only_covered_rows_and_unblocks_results() {
        use crate::live_execution::{
            LiveContextAppendKind, LiveContextPreparationStage, LiveContextPreparationStatus,
        };
        let (machine, session_id, old_channel) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &old_channel, 0).await;
        let old_lease = machine
            .begin_live_context_preparation(&session_id, &old_channel, 0)
            .await
            .expect("initial reservation");
        machine
            .mark_live_context_preparation_generating(&old_lease)
            .await
            .expect("initial generator");
        bind_experimental_live_machine(&machine, &session_id, &old_channel, 0).await;
        user_turn_completes_on(&machine, &session_id, &old_channel).await;
        let bootstrap = machine
            .authorize_live_context_bootstrap_append(&old_lease, "initial summary")
            .await
            .expect("initial summary authority");
        let causal_observation = machine
            .record_live_context_observation(&old_lease, old_lease.new_observation_id())
            .await
            .expect("pre-ACK causal source")
            .observation_id()
            .clone();
        machine
            .record_live_context_bootstrap_ack_cut(&bootstrap)
            .await
            .expect("initial native ACK cut");
        machine
            .resolve_live_context_bootstrap_append(
                &bootstrap,
                meerkat_core::LiveAppendDeliveryOutcome::Acknowledged,
            )
            .await
            .expect("initial summary ACK");
        let old_binding = machine
            .live_delegation_runtime_binding(&session_id, &old_channel)
            .await
            .expect("old binding");
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        let mut causal = meerkat_core::UserMessage::text("failed causal correction");
        causal.identity.realtime_origin = Some(
            serde_json::from_value(serde_json::json!({
                "session_id": session_id, "channel_id": old_channel, "canonical_row_sequence": 1,
                "context_observation_id": causal_observation
            }))
            .expect("causal origin"),
        );
        session.push(meerkat_core::Message::User(causal));
        for text in ["covered old second row", "covered old third row"] {
            session.push(meerkat_core::Message::User(
                meerkat_core::UserMessage::text(text),
            ));
        }
        let committed = meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(
            Arc::new(session.clone()),
        )
        .expect("old canonical prefix");
        machine
            .enqueue_committed_parent_session_boundary(&session_id, &committed, "old-prefix")
            .await
            .expect("queue old prefix");
        let ambiguous_host = Arc::new(AmbiguousMirrorHost::default());
        machine.set_live_context_mirror_host(ambiguous_host.clone());
        machine
            .drain_live_context_outbox_for_channel(&session_id, &old_channel)
            .await
            .expect("causal ambiguity");
        let (replacement, failed_append) = {
            let appends = ambiguous_host.appends.lock().expect("appends");
            assert_eq!(appends.len(), 1);
            assert_eq!(appends[0].kind(), LiveContextAppendKind::CausalReassertion);
            let recoveries = ambiguous_host.recoveries.lock().expect("recoveries");
            assert_eq!(recoveries[0].2, 3);
            (
                meerkat_core::LiveChannelId::new(&recoveries[0].1),
                appends[0].append_id().to_string(),
            )
        };
        // The authorization ended every row the replacement's seed carries;
        // the same commit observed again on the source channel queues none of
        // them back (classification starts past the live recovery seed).
        assert_eq!(
            machine
                .enqueue_committed_parent_session_boundary(
                    &session_id,
                    &committed,
                    "old-prefix-again"
                )
                .await
                .expect("re-observe the old prefix"),
            0
        );
        assert!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_queued_append_by_cursor
                .is_empty(),
            "no carried row re-enters the outbox"
        );
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AbandonLiveOpenAdmission {
                    session_id: session_id.to_string(),
                    channel_id: old_channel.to_string(),
                },
                "test:close-ambiguous-source",
            )
            .await
            .expect("close old channel");
        let identity = meerkat_core::SessionLlmIdentity {
            model: "experimental-realtime-model".into(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        machine
            .resolve_live_open_admission(&session_id, &replacement, &identity)
            .await
            .expect("replacement open");
        machine
            .resolve_live_execution_mode_admission(
                &session_id,
                &replacement,
                "test-function-bridge",
                meerkat_core::LiveExecutionMode::FunctionBridge,
                meerkat_core::LiveExecutionCapabilities {
                    function_bridge: true,
                    client_context: false,
                },
            )
            .await
            .expect("replacement mode");
        let (stage, lease) = machine
            .stage_experimental_live_execution_with_preparation(&session_id, &replacement, 3)
            .await
            .expect("reserve full captured prefix");
        assert_eq!(
            machine
                .shared
                .live_context_queued_rows
                .lock()
                .expect("payload custody")
                .len(),
            0,
            "the recovery authorization ended the rows the replacement's seed covers"
        );
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_queued_append_by_cursor
                .len(),
            0
        );
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("new tail beyond capture"),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("new tail");
        machine
            .enqueue_committed_parent_session_boundary(&session_id, &committed, "new-tail")
            .await
            .expect("queue beyond capture");
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RegisterLivePlaybackOwner {
                    session_id: session_id.to_string(),
                    channel_id: replacement.to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        old_binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(old_binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(old_binding.generation()),
                    owner_id: "replacement-owner".into(),
                    readiness_id: "replacement-ready".into(),
                    pending_receipt: stage.pending_receipt().into(),
                },
                "test:replacement-playback",
            )
            .await
            .expect("playback readiness");
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::BindLiveContextRecoveryChannel {
                    session_id: session_id.to_string(),
                    closing_channel_id: old_channel.to_string(),
                    replacement_channel_id: replacement.to_string(),
                    answer_observation_sequence: 1,
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        old_binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(old_binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(old_binding.generation()),
                    append_id: failed_append,
                    canonical_seed_cursor: 0,
                    activation_receipt: "replacement-activation".into(),
                },
                "test:replacement-bind-zero",
            )
            .await
            .expect("empty media activation");
        user_turn_completes_on(&machine, &session_id, &replacement).await;
        assert_eq!(
            machine
                .shared
                .live_context_queued_rows
                .lock()
                .expect("payload custody")
                .len(),
            1,
            "bind zero retains the newer tail"
        );
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("replacement generator");
        let barrier = Arc::new(MirrorAppendBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let host = Arc::new(RecordingMirrorHost {
            runtime: Some(machine.clone()),
            bootstrap_barrier: Some(barrier.clone()),
            ..Default::default()
        });
        machine.set_live_context_mirror_host(host.clone());
        let delivery = tokio::spawn({
            let machine = machine.clone();
            async move {
                machine
                    .deliver_live_context_preparation(&lease, "summary covers old prefix".into())
                    .await
            }
        });
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            barrier.entered.notified(),
        )
        .await
        .expect("replacement summary append starts");
        assert_eq!(
            machine
                .live_context_preparation_status(&session_id, &replacement)
                .await
                .expect("status"),
            LiveContextPreparationStatus::Preparing(LiveContextPreparationStage::Delivering)
        );
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_cursor_by_channel[replacement.as_str()],
            0
        );
        assert_eq!(
            machine
                .shared
                .live_context_queued_rows
                .lock()
                .expect("payload custody")
                .len(),
            1
        );
        barrier.release.add_permits(1);
        delivery.await.expect("delivery task").expect("summary ACK");
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            machine.wait_live_context_ready_for_results(&session_id, &replacement),
        )
        .await
        .expect("result readiness does not stall on old covered rows")
        .expect("ready");
        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("final state");
        assert_eq!(
            state.live_context_cursor_by_channel[replacement.as_str()],
            4
        );
        assert!(state.live_context_queued_append_by_cursor.is_empty());
        assert!(state.live_context_queued_session_by_append.is_empty());
        assert!(state.live_context_queued_cursor_by_append.is_empty());
        assert!(state.live_context_queued_digest_by_append.is_empty());
        assert!(state.live_context_queued_commit_token_by_append.is_empty());
        assert!(state.live_context_queued_disposition_by_append.is_empty());
        assert!(
            machine
                .shared
                .live_context_queued_rows
                .lock()
                .expect("payload custody")
                .is_empty()
        );
        let appends = host.appends.lock().expect("replacement appends");
        assert_eq!(appends.len(), 2);
        assert_eq!(appends[0].1, "summary covers old prefix");
        assert!(appends[1].1.contains("new tail beyond capture"));
    }

    /// An ambiguous summary append fails the preparation, and the call goes
    /// on without relying on the summary: results are released and the
    /// reserved prefix is forgone, exactly as for any other failure.
    #[tokio::test]
    async fn bootstrap_owner_ambiguous_ack_is_failed_and_forgoes_the_reserved_prefix() {
        use crate::live_execution::{LiveContextPreparationFailure, LiveContextPreparationStatus};
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel_id, 4)
            .await
            .expect("reserve");
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("generate");
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        user_speaks_on(
            &machine,
            &session_id,
            &channel_id,
            "bootstrap_owner_ambiguous_ack_is_failed_without_delivered_cursor-user-turn",
        )
        .await;
        machine.set_live_context_mirror_host(Arc::new(RecordingMirrorHost {
            bootstrap_outcome: Some(meerkat_core::LiveAppendDeliveryOutcome::Ambiguous),
            ..Default::default()
        }));
        machine
            .deliver_live_context_preparation(&lease, "captured summary".into())
            .await
            .expect("typed failed outcome recorded");
        assert_eq!(
            machine
                .live_context_preparation_status(&session_id, &channel_id)
                .await
                .expect("status"),
            LiveContextPreparationStatus::Failed(LiveContextPreparationFailure::DeliveryAmbiguous)
        );
        machine
            .wait_live_context_ready_for_results(&session_id, &channel_id)
            .await
            .expect("an ambiguous summary does not hold results");
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("the failed bootstrap is forgone");
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_cursor_by_channel[channel_id.as_str()],
            4,
            "the cursor crossed the reserved prefix without a delivered summary"
        );
        assert_eq!(
            machine
                .live_context_preparation_status(&session_id, &channel_id)
                .await
                .expect("status"),
            LiveContextPreparationStatus::Failed(LiveContextPreparationFailure::DeliveryAmbiguous),
            "forgoing the prefix does not rewrite the failure"
        );
    }

    #[tokio::test]
    async fn observation_cut_survives_deferred_materialization_and_late_resolution() {
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        let lease = machine
            .begin_live_context_preparation(&session_id, &channel_id, 0)
            .await
            .expect("lease");
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        user_turn_completes_on(&machine, &session_id, &channel_id).await;
        machine
            .mark_live_context_preparation_generating(&lease)
            .await
            .expect("generate");
        let pre = machine
            .record_live_context_observation(&lease, lease.new_observation_id())
            .await
            .expect("pre source");
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        let held = session.append_realtime_transcript_event(
            meerkat_core::RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "delayed-live".into(),
                previous_item_id: Some("prerequisite".into()),
                content_index: 0,
                text: "pre-cut live correction".into(),
            }
            .with_context_observation(Some(pre.observation_id().clone())),
        );
        assert!(held.materialized_messages.is_empty());
        let pre_assistant = machine
            .record_live_context_observation(&lease, lease.new_observation_id())
            .await
            .expect("pre assistant source");
        let interaction_id = meerkat_core::InteractionId::new();
        for event in [
            meerkat_core::RealtimeTranscriptEvent::ContextObservationBound {
                channel_id: channel_id.clone(),
                item_id: "deferred-assistant".into(),
                observation_id: pre_assistant.observation_id().clone(),
            },
            meerkat_core::RealtimeTranscriptEvent::ItemObserved {
                item_id: "deferred-assistant".into(),
                previous_item_id: Some("delayed-live".into()),
                role: meerkat_core::RealtimeTranscriptRole::Assistant,
                response_id: Some("observed-response".into()),
            },
            meerkat_core::RealtimeTranscriptEvent::AssistantPlaybackTargetAdmitted {
                channel_id: channel_id.to_string(),
                interaction_id,
                response_id: "observed-response".into(),
                item_id: "deferred-assistant".into(),
                content_index: 0,
            },
            meerkat_core::RealtimeTranscriptEvent::AssistantUnmeasuredSnapshotCommitted {
                channel_id: channel_id.to_string(),
                interaction_id,
                response_id: "observed-response".into(),
                item_id: "deferred-assistant".into(),
                content_index: 0,
                text: "pre-cut unmeasured speech".into(),
                evidence: meerkat_core::LiveAssistantPlaybackEvidence::ProviderManagedUnmeasured(
                    "pre-cut unmeasured speech".into(),
                ),
            },
        ] {
            assert!(
                session
                    .append_realtime_transcript_event(event)
                    .materialized_messages
                    .is_empty()
            );
        }
        let summary = machine
            .authorize_live_context_bootstrap_append(&lease, "exact historical summary")
            .await
            .expect("summary");
        machine
            .record_live_context_bootstrap_ack_cut(&summary)
            .await
            .expect("ACK intake cut");
        let post = machine
            .record_live_context_observation(&lease, lease.new_observation_id())
            .await
            .expect("source after ACK before resolve");
        let replay = machine
            .record_live_context_observation(&lease, pre.observation_id().clone())
            .await
            .expect("source replay");
        assert_eq!(replay.ordinal(), pre.ordinal());
        assert!(post.ordinal() > pre_assistant.ordinal());
        machine
            .record_live_context_bootstrap_ack_cut(&summary)
            .await
            .expect("ACK replay keeps cut");
        machine
            .resolve_live_context_bootstrap_append(
                &summary,
                meerkat_core::LiveAppendDeliveryOutcome::Acknowledged,
            )
            .await
            .expect("late resolution");
        session.append_realtime_transcript_event(
            meerkat_core::RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "prerequisite".into(),
                previous_item_id: None,
                content_index: 0,
                text: "ordinary prerequisite".into(),
            },
        );
        session.append_realtime_transcript_event(
            meerkat_core::RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "fresh-live".into(),
                previous_item_id: Some("delayed-live".into()),
                content_index: 0,
                text: "fresh already heard output".into(),
            }
            .with_context_observation(Some(post.observation_id().clone())),
        );
        // Fresh assistant output after the cut: the provider produced it after
        // acknowledging the summary, so it is excluded from live context and
        // must never be reasserted (the 73a0b869 self-echo).
        let post_assistant = machine
            .record_live_context_observation(&lease, lease.new_observation_id())
            .await
            .expect("post assistant source");
        // The deferred pre-cut target is still the channel's single active
        // playback target here, so the fresh output is modelled as a
        // provider-final assistant item (R5-7) rather than a second target.
        for event in [
            meerkat_core::RealtimeTranscriptEvent::ContextObservationBound {
                channel_id: channel_id.clone(),
                item_id: "fresh-assistant".into(),
                observation_id: post_assistant.observation_id().clone(),
            },
            meerkat_core::RealtimeTranscriptEvent::ItemObserved {
                item_id: "fresh-assistant".into(),
                previous_item_id: Some("fresh-live".into()),
                role: meerkat_core::RealtimeTranscriptRole::Assistant,
                response_id: Some("fresh-response".into()),
            },
            meerkat_core::RealtimeTranscriptEvent::AssistantTranscriptFinalText {
                response_id: "fresh-response".into(),
                item_id: "fresh-assistant".into(),
                content_index: 0,
                text: "fresh assistant speech after ack".into(),
            },
            meerkat_core::RealtimeTranscriptEvent::AssistantTurnCompleted {
                response_id: "fresh-response".into(),
                stop_reason: meerkat_core::StopReason::EndTurn,
                usage: meerkat_core::types::TurnUsage::host_declared(
                    meerkat_core::Provider::OpenAI,
                    "gpt-live-1",
                    meerkat_core::Usage::default(),
                ),
            },
        ] {
            session.append_realtime_transcript_event(event);
        }
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("commit");
        machine
            .enqueue_committed_live_transcript_boundary(&session_id, &committed, "after-cut-commit")
            .await
            .expect("delayed notification");
        {
            let rows = machine
                .shared
                .live_context_queued_rows
                .lock()
                .expect("rows");
            assert!(rows[&(session_id.clone(), 2)].is_causal_reassertion());
            assert!(rows[&(session_id.clone(), 3)].is_causal_reassertion());
            assert!(!rows[&(session_id.clone(), 4)].is_causal_reassertion());
            assert!(rows[&(session_id.clone(), 4)].provider_context().is_none());
            assert!(!rows[&(session_id.clone(), 5)].is_causal_reassertion());
            assert!(rows[&(session_id.clone(), 5)].provider_context().is_none());
        }
        let host = Arc::new(RecordingMirrorHost::default());
        machine.set_live_context_mirror_host(host.clone());
        machine
            .drain_live_context_outbox_for_channel(&session_id, &channel_id)
            .await
            .expect("ordered drain");
        {
            let appends = host.appends.lock().expect("appends");
            // The two pre-cut reassertions are the causal tail: one append,
            // in canonical order (Turbo S S99).
            assert_eq!(appends.len(), 2);
            assert!(appends[0].1.contains("ordinary prerequisite"));
            let correction_at = appends[1]
                .1
                .find("pre-cut live correction")
                .expect("correction in the tail");
            let speech_at = appends[1]
                .1
                .find("pre-cut unmeasured speech")
                .expect("unmeasured speech in the tail");
            assert!(correction_at < speech_at);
            assert!(appends[1].1.contains("spoken_unmeasured"));
            assert!(
                !appends
                    .iter()
                    .any(|(_, text)| text.contains("fresh already heard output"))
            );
            assert!(
                !appends
                    .iter()
                    .any(|(_, text)| text.contains("fresh assistant speech after ack")),
                "fresh post-ack assistant output must never echo back as thinking context"
            );
        }
        let other_session = SessionId::new();
        assert!(
            machine
                .record_live_context_observation(
                    &lease,
                    meerkat_core::LiveContextObservationId::new(
                        other_session.to_string(),
                        channel_id.clone()
                    )
                )
                .await
                .is_err(),
            "foreign namespace is not an admitted source"
        );
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AbandonLiveOpenAdmission {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                },
                "test:close-observation-scope",
            )
            .await
            .expect("close");
        assert!(
            machine
                .record_live_context_observation(&lease, pre.observation_id().clone())
                .await
                .is_err()
        );
        assert!(
            machine
                .record_live_context_bootstrap_ack_cut(&summary)
                .await
                .is_err()
        );
    }

    /// A registered session with its runtime binding prepared and no live
    /// channel opened yet.
    async fn unopened_experimental_live_session(machine: &crate::MeerkatMachine) -> SessionId {
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register session");
        let registered = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read registered runtime epoch");
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::PrepareBindings {
                    agent_runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId(
                        "runtime-bound-experimental-live".to_string(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(41),
                    generation: Some(crate::meerkat_machine::dsl::Generation(0)),
                    runtime_epoch_id: registered.active_runtime_epoch_id,
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                    residency_owner: crate::meerkat_machine::dsl::SessionResidencyOwner::Session,
                },
                "test:PrepareBindings",
            )
            .await
            .expect("prepare exact runtime binding");
        session_id
    }

    /// The public open entry refuses a directly constructed `Set(Minimal)`
    /// with a typed validation failure before the generated admission runs:
    /// the channel stays unbound and no preference is recorded. A valid level
    /// is then admitted and recorded, and an absent preference opens with
    /// none.
    #[tokio::test]
    async fn live_open_refuses_an_unsupported_member_turn_reasoning_before_admission() {
        use meerkat_core::lifecycle::run_primitive::RequestReasoningPreference;
        use meerkat_core::model_profile::capabilities::EffortLevel;
        let machine = crate::MeerkatMachine::ephemeral();
        let identity = meerkat_core::SessionLlmIdentity {
            model: "experimental-realtime-model".to_string(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };

        let session_id = unopened_experimental_live_session(&machine).await;
        let channel_id = meerkat_live::LiveChannelId::new("minimal-reasoning-live");
        let refused = machine
            .resolve_live_open_admission_with_member_turn_reasoning(
                &session_id,
                &channel_id,
                &identity,
                Some(RequestReasoningPreference::Set(EffortLevel::Minimal)),
            )
            .await;
        assert!(
            matches!(refused, Err(RuntimeDriverError::ValidationFailed { .. })),
            "{refused:?}"
        );
        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("state after refusal");
        assert!(
            !state
                .live_channel_identity_by_channel
                .contains_key(&channel_id.to_string())
        );
        assert!(state.live_member_turn_reasoning_by_channel.is_empty());

        machine
            .resolve_live_open_admission_with_member_turn_reasoning(
                &session_id,
                &channel_id,
                &identity,
                Some(RequestReasoningPreference::Set(EffortLevel::Low)),
            )
            .await
            .expect("a valid level is admitted");
        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("state after a valid open");
        assert!(
            state
                .live_channel_identity_by_channel
                .contains_key(&channel_id.to_string())
        );
        assert_eq!(
            state
                .live_member_turn_reasoning_by_channel
                .get(&channel_id.to_string()),
            Some(&crate::meerkat_machine::dsl::LiveMemberTurnReasoning::Low)
        );

        let absent_session = unopened_experimental_live_session(&machine).await;
        let absent_channel = meerkat_live::LiveChannelId::new("absent-reasoning-live");
        machine
            .resolve_live_open_admission_with_member_turn_reasoning(
                &absent_session,
                &absent_channel,
                &identity,
                None,
            )
            .await
            .expect("an absent preference is admitted");
        let state = machine
            .session_dsl_state(&absent_session)
            .await
            .expect("state after an open without a preference");
        assert!(
            state
                .live_channel_identity_by_channel
                .contains_key(&absent_channel.to_string())
        );
        assert!(state.live_member_turn_reasoning_by_channel.is_empty());
    }

    async fn prepared_experimental_live_machine() -> (
        crate::MeerkatMachine,
        SessionId,
        meerkat_live::LiveChannelId,
    ) {
        prepared_experimental_live_machine_on(crate::MeerkatMachine::ephemeral()).await
    }

    async fn stage_experimental_live_machine(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        canonical_seed_cursor: u64,
    ) {
        machine
            .resolve_live_execution_mode_admission(
                session_id,
                channel_id,
                "test-function-bridge",
                meerkat_core::LiveExecutionMode::FunctionBridge,
                meerkat_core::LiveExecutionCapabilities {
                    function_bridge: true,
                    client_context: false,
                },
            )
            .await
            .expect("resolve exact test live execution mode");
        machine
            .stage_experimental_live_execution(session_id, channel_id, canonical_seed_cursor)
            .await
            .expect("stage exact experimental execution");
    }

    async fn bind_experimental_live_machine(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        canonical_seed_cursor: u64,
    ) {
        let state = machine
            .session_dsl_state(session_id)
            .await
            .expect("read active runtime identity");
        let runtime_id = state.active_runtime_id.expect("active runtime id");
        let fence_token = state.active_fence_token.expect("active runtime fence");
        let generation = state
            .active_runtime_generation
            .expect("active runtime generation");
        let pending_receipt = state
            .live_experimental_pending_receipt_by_channel
            .get(&channel_id.to_string())
            .cloned()
            .expect("staged test channel has a pending receipt");
        machine
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RegisterLivePlaybackOwner {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                    runtime_id: runtime_id.clone(),
                    fence_token,
                    generation,
                    owner_id: "test-playback-owner".to_string(),
                    readiness_id: "test-playback-readiness".to_string(),
                    pending_receipt,
                },
                "test:RegisterLivePlaybackOwner",
            )
            .await
            .expect("register test playback owner readiness");
        machine
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveWebrtcAnswerAcceptedAndBindExecution {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                    answer_observation_sequence: 1,
                    runtime_id,
                    fence_token,
                    generation,
                    canonical_seed_cursor,
                    activation_receipt: "test-activation-receipt".to_string(),
                },
                "test:RecordLiveWebrtcAnswerAcceptedAndBindExecution",
            )
            .await
            .expect("bind experimental live execution");
    }

    fn merge_turn_commit(
        session_id: &SessionId,
        reply_text: &str,
    ) -> meerkat_core::lifecycle::core_executor::BoundSessionCommit {
        merge_turn_commit_under(session_id, reply_text, None)
    }

    /// A post-close merge turn whose rows carry the voice delegation's
    /// interaction, as the mob's delivery correlation stamps them.
    fn merge_turn_commit_under(
        session_id: &SessionId,
        reply_text: &str,
        interaction_id: Option<meerkat_core::interaction::InteractionId>,
    ) -> meerkat_core::lifecycle::core_executor::BoundSessionCommit {
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        let mut merged = meerkat_core::UserMessage::text("Result of the voice request");
        merged.transcript_role = meerkat_core::types::TranscriptUserRole::InjectedContext;
        merged.identity.interaction_id = interaction_id;
        session.push(meerkat_core::Message::User(merged));
        let mut reply = meerkat_core::types::BlockAssistantMessage::snapshot(vec![
            meerkat_core::AssistantBlock::Text {
                text: reply_text.into(),
                meta: None,
            },
        ]);
        reply.identity.interaction_id = interaction_id;
        reply.identity.turn_input = Some(meerkat_core::types::TranscriptTurnInput::RuntimeAuthored);
        session.push(meerkat_core::Message::BlockAssistant(reply));
        meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
            .expect("seal the merge turn")
    }

    /// A host-typed turn (`TranscriptTurnInput::TypedText` on its user row and
    /// reply): the text chat.
    fn typed_turn_commit(
        session_id: &SessionId,
        typed: &str,
        reply_text: &str,
    ) -> meerkat_core::lifecycle::core_executor::BoundSessionCommit {
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        let mut user = meerkat_core::UserMessage::text(typed);
        user.identity.turn_input = Some(meerkat_core::types::TranscriptTurnInput::TypedText);
        session.push(meerkat_core::Message::User(user));
        let mut reply = meerkat_core::types::BlockAssistantMessage::snapshot(vec![
            meerkat_core::AssistantBlock::Text {
                text: reply_text.into(),
                meta: None,
            },
        ]);
        reply.identity.turn_input = Some(meerkat_core::types::TranscriptTurnInput::TypedText);
        session.push(meerkat_core::Message::BlockAssistant(reply));
        meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
            .expect("seal the typed turn")
    }

    /// #1614 (S105 R3): a typed correction committed mid-call reaches the
    /// channel as quiet text-chat context, both its user row and its reply,
    /// never as an ordinary (voiced) append: voiced, the model read it aloud
    /// and replayed stale results with it.
    #[tokio::test]
    async fn a_typed_turn_mid_call_is_quiet_text_chat_context() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let barrier = Arc::new(MirrorAppendBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let host = Arc::new(RecordingMirrorHost {
            first_append_barrier: Some(barrier.clone()),
            ..Default::default()
        });
        machine.set_live_context_mirror_host(host.clone());
        let key = (session_id.clone(), channel_id.clone());
        // The conversation has started: the user's first turn finished.
        let (provider_binding, turn) = first_user_turn(&machine, &session_id, &channel_id).await;
        machine
            .observe_live_provider_turn_started(&meerkat_live::LiveSidebandObservation::new(
                provider_binding.clone(),
                meerkat_live::LiveSidebandObservationKind::TurnStarted {
                    turn: turn.clone(),
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("the user's first turn starts");
        machine
            .observe_live_provider_turn_finished(&meerkat_live::LiveSidebandObservation::new(
                provider_binding.clone(),
                meerkat_live::LiveSidebandObservationKind::TurnFinished {
                    turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                    transcript: "pick a number and double it".into(),
                },
            ))
            .await
            .expect("the user's first turn finishes");
        let finished = machine
            .shared
            .live_context_drain_tasks
            .lock()
            .expect("drain tasks")
            .get(&key)
            .cloned();
        if let Some(finished) = finished {
            finished
                .wait()
                .await
                .expect("the turn-finish drain completes");
        }
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &typed_turn_commit(
                    &session_id,
                    "Correction: the numbers are 21 and 42.",
                    "The numbers are 21 and 42.",
                ),
                "store-commit",
            )
            .await
            .expect("enqueue the typed turn");
        // S98: the next provider user turn starts before the first receipt.
        // The reply must already be on its way, even if this turn stays open.
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            barrier.entered.notified(),
        )
        .await
        .expect("the first quiet append reached the provider");
        let next_turn = meerkat_live::LiveSidebandTurnRef::__from_provider_observation(
            &channel_id,
            "second-user-turn".into(),
            "private-second-user-turn".into(),
        )
        .expect("turn");
        machine
            .observe_live_provider_turn_started(&meerkat_live::LiveSidebandObservation::new(
                provider_binding,
                meerkat_live::LiveSidebandObservationKind::TurnStarted {
                    turn: next_turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("the next user turn starts during delivery");
        barrier.release.add_permits(1);
        machine
            .drain_live_context_outbox_for_channel(&session_id, &channel_id)
            .await
            .expect("drain the typed turn");
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        assert!(
            state
                .live_provider_turn_by_channel
                .contains_key(channel_id.as_str())
        );
        assert_eq!(
            state
                .live_context_cursor_by_channel
                .get(channel_id.as_str()),
            Some(&2)
        );
        assert_live_context_outbox_is_empty(
            &machine,
            &state,
            &session_id,
            "typed turn acknowledged",
        );
        let appends = host.appends.lock().expect("appends");
        assert_eq!(appends.len(), 1, "{appends:?}");
        assert!(
            appends[0]
                .1
                .contains("Correction: the numbers are 21 and 42.")
        );
        assert!(appends[0].1.contains("The numbers are 21 and 42."));
        assert_eq!(
            host.append_kinds.lock().expect("kinds").as_slice(),
            &[crate::live_execution::LiveContextAppendKind::TextChatReplay],
            "quiet text chat, never an Ordinary (voiced) append"
        );
    }

    /// On a channel seeded at open, runtime work output committed after the
    /// provider session was created is never appended into silence (it was
    /// read aloud over the user's first question) nor mid-utterance: queued
    /// before the conversation it waits, the user's first turn starting does
    /// not release it, and the finished turn does.
    #[tokio::test]
    async fn a_seeded_channel_holds_runtime_work_through_the_first_user_turn() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let host = Arc::new(RecordingMirrorHost::default());
        machine.set_live_context_mirror_host(host.clone());
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &merge_turn_commit(&session_id, "Done, the file is written."),
                "store-commit",
            )
            .await
            .expect("enqueue the merge turn");
        machine
            .drain_live_context_outbox_for_channel(&session_id, &channel_id)
            .await
            .expect("drain while quiet");
        assert!(
            host.appends.lock().expect("appends").is_empty(),
            "never appended into silence"
        );
        let key = (session_id.clone(), channel_id.clone());
        let (provider_binding, turn) = first_user_turn(&machine, &session_id, &channel_id).await;
        machine
            .observe_live_provider_turn_started(&meerkat_live::LiveSidebandObservation::new(
                provider_binding.clone(),
                meerkat_live::LiveSidebandObservationKind::TurnStarted {
                    turn: turn.clone(),
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("the user's first turn starts");
        let started = machine
            .shared
            .live_context_drain_tasks
            .lock()
            .expect("drain tasks")
            .get(&key)
            .cloned()
            .expect("the turn start requested a drain");
        started
            .wait()
            .await
            .expect("the turn-start drain completes");
        assert!(
            host.appends.lock().expect("appends").is_empty(),
            "held while the user's turn is open"
        );
        machine
            .observe_live_provider_turn_finished(&meerkat_live::LiveSidebandObservation::new(
                provider_binding,
                meerkat_live::LiveSidebandObservationKind::TurnFinished {
                    turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                    transcript: "what happened while I was gone".into(),
                },
            ))
            .await
            .expect("the user's first turn finishes");
        let finished = machine
            .shared
            .live_context_drain_tasks
            .lock()
            .expect("drain tasks")
            .get(&key)
            .cloned()
            .expect("the turn finish requested a drain");
        finished
            .wait()
            .await
            .expect("the turn-finish drain completes");
        let appends = host.appends.lock().expect("appends");
        assert_eq!(appends.len(), 1, "{appends:?}");
        assert!(
            !appends[0].1.contains("Finished voice request"),
            "runtime work with no recorded voice request keeps its plain row"
        );
        assert_eq!(
            host.append_kinds.lock().expect("kinds").as_slice(),
            &[crate::live_execution::LiveContextAppendKind::RuntimeWorkReplay],
        );
    }

    /// Turbo S S104 R3/R4 on 10f4f053c: the reply to a post-close merge,
    /// committed under the voice delegation's interaction whose title the
    /// merge recorded, replays on the reopened channel framed as that
    /// request's result (the user's own words and the typed fact that they
    /// have not heard it), at the same release point as any runtime work.
    #[tokio::test]
    async fn a_post_close_merge_reply_replays_as_its_voice_request_result() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let host = Arc::new(RecordingMirrorHost::default());
        machine.set_live_context_mirror_host(host.clone());
        let interaction = meerkat_core::interaction::InteractionId(uuid::Uuid::new_v4());
        let title = "Start a job for me: write a short ode to coffee. Read it back to me.";
        machine.record_post_close_result_title(&session_id, interaction, title);
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &merge_turn_commit_under(
                    &session_id,
                    "The completed ode reads: O coffee, a faithful lantern.",
                    Some(interaction),
                ),
                "store-commit",
            )
            .await
            .expect("enqueue the merge turn");
        machine
            .drain_live_context_outbox_for_channel(&session_id, &channel_id)
            .await
            .expect("drain while quiet");
        assert!(
            host.appends.lock().expect("appends").is_empty(),
            "never appended into silence"
        );
        let key = (session_id.clone(), channel_id.clone());
        let (provider_binding, turn) = first_user_turn(&machine, &session_id, &channel_id).await;
        machine
            .observe_live_provider_turn_started(&meerkat_live::LiveSidebandObservation::new(
                provider_binding.clone(),
                meerkat_live::LiveSidebandObservationKind::TurnStarted {
                    turn: turn.clone(),
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("the user's first turn starts");
        let started = machine
            .shared
            .live_context_drain_tasks
            .lock()
            .expect("drain tasks")
            .get(&key)
            .cloned()
            .expect("the turn start requested a drain");
        started
            .wait()
            .await
            .expect("the turn-start drain completes");
        machine
            .observe_live_provider_turn_finished(&meerkat_live::LiveSidebandObservation::new(
                provider_binding,
                meerkat_live::LiveSidebandObservationKind::TurnFinished {
                    turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                    transcript: "what happened while I was gone".into(),
                },
            ))
            .await
            .expect("the user's first turn finishes");
        let finished = machine
            .shared
            .live_context_drain_tasks
            .lock()
            .expect("drain tasks")
            .get(&key)
            .cloned()
            .expect("the turn finish requested a drain");
        finished
            .wait()
            .await
            .expect("the turn-finish drain completes");
        let appends = host.appends.lock().expect("appends");
        assert_eq!(appends.len(), 1, "{appends:?}");
        let context = &appends[0].1;
        assert!(
            context.starts_with(&crate::live_execution::post_close_result_context(title, "")),
            "framed as the request's result: {context}"
        );
        assert!(
            context.contains("O coffee, a faithful lantern."),
            "{context}"
        );
        assert_eq!(
            host.append_kinds.lock().expect("kinds").as_slice(),
            &[crate::live_execution::LiveContextAppendKind::RuntimeWorkReplay],
            "still quiet runtime work"
        );
    }

    async fn first_user_turn(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> (
        meerkat_live::ProviderWebrtcBinding,
        meerkat_live::LiveSidebandTurnRef,
    ) {
        let state = machine
            .session_dsl_state(session_id)
            .await
            .expect("read the bound runtime identity");
        let provider_binding = meerkat_live::ProviderWebrtcBinding::new(
            channel_id.clone(),
            session_id.clone(),
            meerkat_live::LiveRuntimeBindingGeneration::new(
                state
                    .live_execution_generation_by_channel
                    .get(&channel_id.to_string())
                    .map(|generation| generation.0)
                    .expect("bound generation"),
            ),
            meerkat_live::LiveRuntimeBindingFence::new(
                state
                    .live_execution_fence_by_channel
                    .get(&channel_id.to_string())
                    .map(|fence| fence.0)
                    .expect("bound fence"),
            ),
        );
        let turn = meerkat_live::LiveSidebandTurnRef::__from_provider_observation(
            channel_id,
            "first-user-turn".into(),
            "private-first-user-turn".into(),
        )
        .expect("turn");
        (provider_binding, turn)
    }

    fn advance_staged_seed(
        state: &crate::meerkat_machine::dsl::MeerkatMachineState,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        previous_seed_cursor: u64,
    ) -> crate::meerkat_machine::dsl::MeerkatMachineInput {
        crate::meerkat_machine::dsl::MeerkatMachineInput::AdvanceLiveExperimentalStagedSeed {
            session_id: session_id.to_string(),
            channel_id: channel_id.to_string(),
            runtime_id: state.active_runtime_id.clone().expect("active runtime"),
            fence_token: state.active_fence_token.expect("active fence"),
            generation: state.active_runtime_generation.expect("active generation"),
            previous_seed_cursor,
            next_seed_cursor: previous_seed_cursor + 1,
        }
    }

    fn user_rows_commit(
        session_id: &SessionId,
        texts: &[&str],
    ) -> meerkat_core::lifecycle::core_executor::BoundSessionCommit {
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        for text in texts {
            session.push(meerkat_core::Message::User(
                meerkat_core::UserMessage::text(*text),
            ));
        }
        meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
            .expect("seal the user rows")
    }

    fn assert_live_context_outbox_is_empty(
        machine: &crate::MeerkatMachine,
        state: &crate::meerkat_machine::dsl::MeerkatMachineState,
        session_id: &SessionId,
        context: &str,
    ) {
        assert!(
            state.live_context_queued_append_by_cursor.is_empty()
                && state.live_context_queued_session_by_append.is_empty()
                && state.live_context_queued_cursor_by_append.is_empty()
                && state.live_context_queued_digest_by_append.is_empty()
                && state.live_context_queued_commit_token_by_append.is_empty()
                && state.live_context_queued_disposition_by_append.is_empty(),
            "{context}: the generated outbox is empty"
        );
        assert!(
            !machine
                .shared
                .live_context_queued_rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .keys()
                .any(|(row_session, _)| row_session == session_id),
            "{context}: no runtime row custody is left"
        );
    }

    /// Unbinding the session's channel ends its outbox, in generated truth
    /// and in runtime row custody: the next channel is seeded from the
    /// committed transcript and is never owed a closed channel's row.
    #[tokio::test]
    async fn a_close_ends_its_channels_outbox() {
        let (machine, session_id, first) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &first, 0).await;
        bind_experimental_live_machine(&machine, &session_id, &first, 0).await;
        // Held on the first channel: the conversation never started there.
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &merge_turn_commit(&session_id, "Stale reply from the first call."),
                "store-commit",
            )
            .await
            .expect("queue on the first channel");
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        assert!(
            !state.live_context_queued_append_by_cursor.is_empty(),
            "the merge turn is queued on the first channel"
        );
        let binding = machine
            .live_delegation_runtime_binding(&session_id, &first)
            .await
            .expect("first binding");
        machine
            .__test_close_live_context_channel(&binding)
            .await
            .expect("close the first channel");
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        assert_live_context_outbox_is_empty(&machine, &state, &session_id, "after close");
    }

    /// An abandoned admission ends its outbox exactly as a close does.
    #[tokio::test]
    async fn an_abandoned_admission_ends_its_channels_outbox() {
        let (machine, session_id, first) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &first, 0).await;
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &merge_turn_commit(&session_id, "Reply committed during the open."),
                "store-commit",
            )
            .await
            .expect("queue on the staged channel");
        assert!(
            !machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_queued_append_by_cursor
                .is_empty(),
            "the merge turn is queued on the staged channel"
        );
        machine
            .abandon_live_open_admission(&session_id, &first)
            .await
            .expect("abandon the admission");
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        assert_live_context_outbox_is_empty(&machine, &state, &session_id, "after abandon");
    }

    /// Upgrade safety for the outbox invariants: a build before this fix
    /// left a closed channel's rows queued, which generated recovery now
    /// rejects. No persisted surface carries the outbox (the state is never
    /// serialized; a session's authority is rebuilt from its lifecycle record
    /// and the live bridge recovery image), so such a session restarts with an
    /// empty outbox and recovers. Should the outbox ever become persisted,
    /// this test fails and recovery needs a typed normalization first.
    #[tokio::test]
    async fn a_session_left_with_a_closed_channels_rows_recovers_with_an_empty_outbox() {
        let (machine, session_id, first) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &first, 0).await;
        bind_experimental_live_machine(&machine, &session_id, &first, 0).await;
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &merge_turn_commit(&session_id, "Reply queued before the close."),
                "store-commit",
            )
            .await
            .expect("queue on the first channel");
        // The state an earlier build's close left behind: everything this
        // build's close does, except that the rows stay queued.
        let queued = machine.session_dsl_state(&session_id).await.expect("state");
        let binding = machine
            .live_delegation_runtime_binding(&session_id, &first)
            .await
            .expect("first binding");
        machine
            .__test_close_live_context_channel(&binding)
            .await
            .expect("close the first channel");
        let mut legacy = machine.session_dsl_state(&session_id).await.expect("state");
        legacy.live_context_queued_session_by_append =
            queued.live_context_queued_session_by_append.clone();
        legacy.live_context_queued_cursor_by_append =
            queued.live_context_queued_cursor_by_append.clone();
        legacy.live_context_queued_digest_by_append =
            queued.live_context_queued_digest_by_append.clone();
        legacy.live_context_queued_commit_token_by_append =
            queued.live_context_queued_commit_token_by_append.clone();
        legacy.live_context_queued_disposition_by_append =
            queued.live_context_queued_disposition_by_append.clone();
        legacy.live_context_queued_append_by_cursor =
            queued.live_context_queued_append_by_cursor.clone();
        assert!(!legacy.live_context_queued_append_by_cursor.is_empty());
        match crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(
            legacy.clone(),
        ) {
            Err(crate::meerkat_machine::dsl::MeerkatMachineTransitionError::RecoveredStateInvariantRejected {
                invariant,
                ..
            }) => assert_eq!(invariant, "live_context_outbox_has_no_closed_channel_leftover"),
            Err(other) => panic!("the leftover is rejected by its invariant: {other:?}"),
            Ok(_) => panic!("the leftover is rejected as recovered state"),
        }

        // What a restart actually recovers: the persisted live bridge image
        // over a fresh state in the persisted lifecycle phase.
        let image = crate::live_execution::LiveBridgeRecoveryImage::capture(&legacy)
            .expect("capture the persisted live bridge image");
        let persisted = serde_json::to_value(&image).expect("persist the image");
        let image: crate::live_execution::LiveBridgeRecoveryImage =
            serde_json::from_value(persisted).expect("load the image");
        let mut restored = crate::meerkat_machine::dsl::MeerkatMachineState {
            lifecycle_phase: legacy.lifecycle_phase,
            ..Default::default()
        };
        image
            .restore_into(&mut restored)
            .expect("restore the image");
        let recovered =
            crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(restored)
                .expect("the restarted session recovers");
        let state = recovered.state();
        assert!(
            state.live_context_queued_append_by_cursor.is_empty()
                && state.live_context_queued_session_by_append.is_empty()
                && state.live_context_queued_cursor_by_append.is_empty()
                && state.live_context_queued_digest_by_append.is_empty()
                && state.live_context_queued_commit_token_by_append.is_empty()
                && state.live_context_queued_disposition_by_append.is_empty(),
            "the restarted session's outbox is empty"
        );
    }

    /// Compaction after a close (#1349 follow-up): rows queued for a channel
    /// that closed must not survive a transcript rewrite that shrinks the
    /// session. Left behind, they sat above the next channel's smaller seed:
    /// the drain selected a stale row on the new channel, and the enqueue
    /// started past the stale cursor, so the real rows after the rewrite were
    /// never queued.
    #[tokio::test]
    async fn rows_queued_before_a_close_do_not_survive_a_compaction() {
        let (machine, session_id, first) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &first, 0).await;
        bind_experimental_live_machine(&machine, &session_id, &first, 0).await;
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &user_rows_commit(
                    &session_id,
                    &[
                        "First call opening row.",
                        "First call second row.",
                        "First call third row.",
                    ],
                ),
                "store-commit-before-close",
            )
            .await
            .expect("queue on the first channel");
        let binding = machine
            .live_delegation_runtime_binding(&session_id, &first)
            .await
            .expect("first binding");
        machine
            .__test_close_live_context_channel(&binding)
            .await
            .expect("close the first channel");

        // Compaction rewrites the transcript to one summary row; the next
        // channel is seeded at that smaller committed boundary.
        let second = meerkat_live::LiveChannelId::new("bound-experimental-live-after-compaction");
        machine
            .resolve_live_open_admission(
                &session_id,
                &second,
                &meerkat_core::SessionLlmIdentity {
                    model: "experimental-realtime-model".to_string(),
                    provider: meerkat_core::Provider::OpenAI,
                    self_hosted_server_id: None,
                    provider_params: None,
                    auth_binding: None,
                },
            )
            .await
            .expect("admit the second channel");
        stage_experimental_live_machine(&machine, &session_id, &second, 1).await;
        bind_experimental_live_machine(&machine, &session_id, &second, 1).await;
        let host = Arc::new(RecordingMirrorHost::default());
        machine.set_live_context_mirror_host(host.clone());
        let (provider_binding, turn) = first_user_turn(&machine, &session_id, &second).await;
        machine
            .observe_live_provider_turn_started(&meerkat_live::LiveSidebandObservation::new(
                provider_binding.clone(),
                meerkat_live::LiveSidebandObservationKind::TurnStarted {
                    turn: turn.clone(),
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("the user speaks on the second channel");
        machine
            .observe_live_provider_turn_finished(&meerkat_live::LiveSidebandObservation::new(
                provider_binding,
                meerkat_live::LiveSidebandObservationKind::TurnFinished {
                    turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                    transcript: "what changed".into(),
                },
            ))
            .await
            .expect("the user's turn finishes");

        // A row committed after the rewrite takes canonical cursor 2.
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &user_rows_commit(
                    &session_id,
                    &[
                        "Summary of the compacted call.",
                        "Typed after the compaction.",
                    ],
                ),
                "store-commit-after-compaction",
            )
            .await
            .expect("queue the row after the compaction");
        machine
            .drain_live_context_outbox_for_channel(&session_id, &second)
            .await
            .expect("drain the second channel");
        let appends: Vec<String> = host
            .appends
            .lock()
            .expect("appends")
            .iter()
            .map(|(_, text)| text.clone())
            .collect();
        assert!(
            appends
                .iter()
                .any(|text| text.contains("Typed after the compaction.")),
            "the row after the compaction reaches the second channel: {appends:?}"
        );
        assert!(
            !appends.iter().any(|text| text.contains("First call")),
            "no row of the closed channel reaches the second channel: {appends:?}"
        );
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        assert_eq!(
            state
                .live_context_cursor_by_channel
                .get(&second.to_string())
                .copied(),
            Some(2),
            "the second channel's outbox advanced past the new row"
        );
    }

    /// The edge moves only an unbound stage, one row at a time, from exactly
    /// its current cursor.
    #[tokio::test]
    async fn a_staged_seed_advance_refuses_a_stale_step_and_a_bound_channel() {
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 3).await;
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        let mut skipping = advance_staged_seed(&state, &session_id, &channel_id, 3);
        if let crate::meerkat_machine::dsl::MeerkatMachineInput::AdvanceLiveExperimentalStagedSeed {
            next_seed_cursor,
            ..
        } = &mut skipping
        {
            *next_seed_cursor = 5;
        }
        assert!(
            machine
                .apply_session_dsl_input(&session_id, skipping, "test:skip")
                .await
                .is_err(),
            "one row at a time"
        );
        assert!(
            machine
                .apply_session_dsl_input(
                    &session_id,
                    advance_staged_seed(&state, &session_id, &channel_id, 2),
                    "test:stale",
                )
                .await
                .is_err(),
            "only from the current staged cursor"
        );
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 3).await;
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        assert!(
            machine
                .apply_session_dsl_input(
                    &session_id,
                    advance_staged_seed(&state, &session_id, &channel_id, 3),
                    "test:bound",
                )
                .await
                .is_err(),
            "a bound channel's seed is final"
        );
    }

    /// On a channel seeded at open, runtime work output committed while a user
    /// turn is open (first input delta through the finished turn) is held, a
    /// thinking append mid-utterance makes the model speak over the user, and
    /// the finished user turn itself requests the drain that replays it.
    #[tokio::test]
    async fn a_seeded_channel_holds_runtime_work_while_a_user_turn_is_open() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let host = Arc::new(RecordingMirrorHost::default());
        machine.set_live_context_mirror_host(host.clone());
        let key = (session_id.clone(), channel_id.clone());
        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read the bound runtime identity");
        let provider_binding = meerkat_live::ProviderWebrtcBinding::new(
            channel_id.clone(),
            session_id.clone(),
            meerkat_live::LiveRuntimeBindingGeneration::new(
                state
                    .live_execution_generation_by_channel
                    .get(&channel_id.to_string())
                    .map(|generation| generation.0)
                    .expect("bound generation"),
            ),
            meerkat_live::LiveRuntimeBindingFence::new(
                state
                    .live_execution_fence_by_channel
                    .get(&channel_id.to_string())
                    .map(|fence| fence.0)
                    .expect("bound fence"),
            ),
        );
        let turn = meerkat_live::LiveSidebandTurnRef::__from_provider_observation(
            &channel_id,
            "first-user-turn".into(),
            "private-first-user-turn".into(),
        )
        .expect("turn");
        machine
            .observe_live_provider_turn_started(&meerkat_live::LiveSidebandObservation::new(
                provider_binding.clone(),
                meerkat_live::LiveSidebandObservationKind::TurnStarted {
                    turn: turn.clone(),
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("the user's first turn starts");
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &merge_turn_commit(&session_id, "Done, the file is written."),
                "store-commit",
            )
            .await
            .expect("enqueue the merge turn mid-utterance");
        machine
            .drain_live_context_outbox_for_channel(&session_id, &channel_id)
            .await
            .expect("drain while the user turn is open");
        assert!(
            host.appends.lock().expect("appends").is_empty(),
            "held while the user turn is open: never appended mid-utterance"
        );
        machine
            .observe_live_provider_turn_finished(&meerkat_live::LiveSidebandObservation::new(
                provider_binding,
                meerkat_live::LiveSidebandObservationKind::TurnFinished {
                    turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                    transcript: "what happened while I was gone".into(),
                },
            ))
            .await
            .expect("the user's first turn finishes");
        let finished = machine
            .shared
            .live_context_drain_tasks
            .lock()
            .expect("drain tasks")
            .get(&key)
            .cloned()
            .expect("the turn finish requested a drain");
        finished
            .wait()
            .await
            .expect("the turn-finish drain completes");
        let appends = host.appends.lock().expect("appends");
        assert_eq!(appends.len(), 1, "{appends:?}");
        assert!(appends[0].1.contains("Done, the file is written."));
        assert_eq!(
            host.append_kinds.lock().expect("kinds").as_slice(),
            &[crate::live_execution::LiveContextAppendKind::RuntimeWorkReplay],
        );
    }

    async fn bound_experimental_live_machine(
        canonical_seed_cursor: u64,
    ) -> (
        crate::MeerkatMachine,
        SessionId,
        meerkat_live::LiveChannelId,
    ) {
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, canonical_seed_cursor)
            .await;
        bind_experimental_live_machine(&machine, &session_id, &channel_id, canonical_seed_cursor)
            .await;
        (machine, session_id, channel_id)
    }

    async fn bound_experimental_live_machine_on(
        machine: crate::MeerkatMachine,
        canonical_seed_cursor: u64,
    ) -> (
        crate::MeerkatMachine,
        SessionId,
        meerkat_live::LiveChannelId,
    ) {
        let (machine, session_id, channel_id) =
            prepared_experimental_live_machine_on(machine).await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, canonical_seed_cursor)
            .await;
        bind_experimental_live_machine(&machine, &session_id, &channel_id, canonical_seed_cursor)
            .await;
        (machine, session_id, channel_id)
    }

    /// The provider's observation of the user turn `turn_name` on a bound
    /// voice channel, under the channel's current execution binding: the
    /// turn's start, or its end when `finished`.
    async fn held_turn_row_observation(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        turn_name: &str,
        finished: bool,
    ) -> meerkat_live::LiveSidebandObservation {
        let state = machine
            .session_dsl_state(session_id)
            .await
            .expect("readable session state");
        let channel = channel_id.to_string();
        let fence_token = *state
            .live_execution_fence_by_channel
            .get(&channel)
            .expect("the channel has an execution fence");
        let generation = *state
            .live_execution_generation_by_channel
            .get(&channel)
            .expect("the channel has an execution generation");
        let provider_binding = meerkat_live::ProviderWebrtcBinding::new(
            channel_id.clone(),
            session_id.clone(),
            meerkat_live::LiveRuntimeBindingGeneration::new(generation.0),
            meerkat_live::LiveRuntimeBindingFence::new(fence_token.0),
        );
        let turn = meerkat_live::LiveSidebandTurnRef::__from_provider_observation(
            channel_id,
            turn_name.to_string(),
            format!("provider-{turn_name}"),
        )
        .expect("turn");
        let kind = if finished {
            meerkat_live::LiveSidebandObservationKind::TurnFinished {
                turn,
                role: meerkat_live::LiveSidebandTurnRole::User,
                transcript: "spoken input".into(),
            }
        } else {
            meerkat_live::LiveSidebandObservationKind::TurnStarted {
                turn,
                role: meerkat_live::LiveSidebandTurnRole::User,
            }
        };
        meerkat_live::LiveSidebandObservation::new(provider_binding, kind)
    }

    /// One user turn observation for the turn `turn_name` through the
    /// public observation API: the turn's start, or its end when `finished`.
    async fn observe_held_turn_row_user_turn(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        turn_name: &str,
        finished: bool,
    ) -> Result<(), RuntimeDriverError> {
        let observation =
            held_turn_row_observation(machine, session_id, channel_id, turn_name, finished).await;
        if finished {
            machine
                .observe_live_provider_turn_finished(&observation)
                .await
                .map(|_| ())
        } else {
            machine
                .observe_live_provider_turn_started(&observation)
                .await
                .map(|_| ())
        }
    }

    /// The authority a turn start returns says whether the start took the
    /// place of a turn the channel still recorded as open. A holder of a
    /// record of the channel's open turn (the delegation coordinator)
    /// replaces its record on that fact alone.
    #[tokio::test]
    async fn a_turn_start_over_a_held_turn_says_so_on_its_authority() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let first =
            held_turn_row_observation(&machine, &session_id, &channel_id, "first-turn", false)
                .await;
        let first = machine
            .observe_live_provider_turn_started(&first)
            .await
            .expect("the first turn starts");
        assert!(
            !first.superseded_held_turn(),
            "a start on a channel with no open turn supersedes nothing"
        );

        let second =
            held_turn_row_observation(&machine, &session_id, &channel_id, "second-turn", false)
                .await;
        let second = machine
            .observe_live_provider_turn_started(&second)
            .await
            .expect("the second turn starts while the first is still recorded as open");
        assert!(
            second.superseded_held_turn(),
            "the start that took the place of a held turn says so"
        );
        assert_ne!(second.interaction_id(), first.interaction_id());

        observe_held_turn_row_user_turn(&machine, &session_id, &channel_id, "second-turn", true)
            .await
            .expect("the second turn ends");
        let third =
            held_turn_row_observation(&machine, &session_id, &channel_id, "third-turn", false)
                .await;
        let third = machine
            .observe_live_provider_turn_started(&third)
            .await
            .expect("the third turn starts after the second ended");
        assert!(
            !third.superseded_held_turn(),
            "a start after a finished turn supersedes nothing"
        );
    }

    /// A user turn is open on a bound voice channel when the runtime's
    /// executor stops. The turn's end, told while the runtime is stopped, is
    /// refused, and nothing tells it again. The session registers again with
    /// the channel still bound, and the user speaks: the next turn starts, the
    /// turn that was held is abandoned, and the channel goes on taking turns.
    #[tokio::test]
    async fn a_user_turn_open_at_an_executor_stop_does_not_hold_the_channel_after_the_session_registers_again()
     {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let channel = channel_id.to_string();
        observe_held_turn_row_user_turn(&machine, &session_id, &channel_id, "first-turn", false)
            .await
            .expect("premise: the user's first turn starts on the bound channel");
        let held_interaction = machine
            .session_dsl_state(&session_id)
            .await
            .expect("state with the first turn open")
            .live_active_interaction_by_channel
            .get(&channel)
            .cloned()
            .expect("premise: the first turn's interaction is active");

        machine
            .stop_runtime_executor(&session_id, "the executor stops while the user speaks")
            .await
            .expect("premise: the executor stop is taken");
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state while stopped")
                .lifecycle_phase,
            crate::meerkat_machine::dsl::MeerkatPhase::Stopped,
            "premise: the runtime is stopped"
        );
        observe_held_turn_row_user_turn(&machine, &session_id, &channel_id, "first-turn", true)
            .await
            .expect_err("premise: the turn's end is refused while the runtime is stopped");
        machine
            .register_session(session_id.clone())
            .await
            .expect("premise: the session registers again");
        let back = machine
            .session_dsl_state(&session_id)
            .await
            .expect("state after the session registered again");
        assert_eq!(
            back.lifecycle_phase,
            crate::meerkat_machine::dsl::MeerkatPhase::Idle,
            "premise: the session is back in Idle"
        );
        assert!(
            machine
                .live_delegation_runtime_binding(&session_id, &channel_id)
                .await
                .is_ok(),
            "premise: the channel is still bound"
        );
        assert!(
            back.live_provider_turn_by_channel.contains_key(&channel),
            "premise: the channel still records the first turn as open"
        );

        observe_held_turn_row_user_turn(&machine, &session_id, &channel_id, "second-turn", false)
            .await
            .expect(
                "the user's next turn starts on a channel that still records the earlier turn open",
            );
        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("state after the next turn started");
        assert!(
            state
                .live_abandoned_interactions
                .contains(&held_interaction),
            "the held turn's interaction is abandoned"
        );
        let next_interaction = state
            .live_active_interaction_by_channel
            .get(&channel)
            .cloned()
            .expect("the new turn's interaction is active");
        assert_ne!(next_interaction, held_interaction);
        assert!(
            !state
                .live_awaiting_assistant_interaction_by_channel
                .contains_key(&channel),
            "the held turn is not recorded as finished"
        );

        observe_held_turn_row_user_turn(&machine, &session_id, &channel_id, "first-turn", true)
            .await
            .expect_err("the held turn's end, arriving late, is refused");
        observe_held_turn_row_user_turn(&machine, &session_id, &channel_id, "second-turn", true)
            .await
            .expect("the new turn ends");
        observe_held_turn_row_user_turn(&machine, &session_id, &channel_id, "third-turn", false)
            .await
            .expect("the channel goes on taking turns");
    }

    async fn running_client_context_worker() -> (
        crate::MeerkatMachine,
        SessionId,
        meerkat_live::LiveChannelId,
        meerkat_core::OperationId,
        meerkat_core::InteractionId,
        String,
    ) {
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        machine
            .resolve_live_execution_mode_admission(
                &session_id,
                &channel_id,
                "test-client-context-restart",
                meerkat_core::LiveExecutionMode::ClientContext,
                meerkat_core::LiveExecutionCapabilities {
                    function_bridge: false,
                    client_context: true,
                },
            )
            .await
            .expect("admit ClientContext execution mode");
        machine
            .stage_experimental_live_execution(&session_id, &channel_id, 0)
            .await
            .expect("stage ClientContext execution");
        bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;

        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read ClientContext runtime binding");
        let runtime_id = state.active_runtime_id.expect("active runtime id");
        let fence_token = state.active_fence_token.expect("active runtime fence");
        let generation = state
            .active_runtime_generation
            .expect("active runtime generation");
        let interaction_id = meerkat_core::InteractionId::new();
        let operation_id = meerkat_core::OperationId::new();
        let dsl_operation_id = crate::meerkat_machine::dsl::OperationId::from_domain(&operation_id);
        let provider_turn_ref = "provider-client-context-restart".to_string();
        let worker_identity = format!("live-delegation-{operation_id}");

        for (input, label) in [
            (
                crate::meerkat_machine::dsl::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
                    channel_id: channel_id.to_string(),
                    runtime_id: runtime_id.clone(),
                    fence_token,
                    generation,
                    interaction_id: interaction_id.to_string(),
                    provider_turn_ref: provider_turn_ref.clone(),
                },
                "test:ObserveClientContextTurnStarted",
            ),
            (
                crate::meerkat_machine::dsl::MeerkatMachineInput::AdmitLiveDelegation {
                    channel_id: channel_id.to_string(),
                    runtime_id: runtime_id.clone(),
                    fence_token,
                    generation,
                    interaction_id: interaction_id.to_string(),
                    operation_id: dsl_operation_id.clone(),
                    provider_turn_correlation: provider_turn_ref.clone(),
                    delegation_identity_present: true,
                    actionable_input_present: true,
                    exact_join: true,
                },
                "test:AdmitClientContextDelegation",
            ),
            (
                crate::meerkat_machine::dsl::MeerkatMachineInput::ReconcileLiveDelegationTranscript {
                    channel_id: channel_id.to_string(),
                    runtime_id: runtime_id.clone(),
                    fence_token,
                    generation,
                    interaction_id: interaction_id.to_string(),
                    operation_id: dsl_operation_id.clone(),
                    provider_turn_correlation: provider_turn_ref,
                    final_transcript_committed: true,
                    normalized_digest_matches: true,
                },
                "test:ReconcileClientContextTranscript",
            ),
            (
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveDelegationWorkerStart {
                    channel_id: channel_id.to_string(),
                    runtime_id: runtime_id.clone(),
                    fence_token,
                    generation,
                    interaction_id: interaction_id.to_string(),
                    operation_id: dsl_operation_id.clone(),
                    provider_turn_correlation: "provider-client-context-restart".to_string(),
                    worker_identity: worker_identity.clone(),
                    worker_ownership: crate::live_execution::LiveDelegationWorkerOwnership::OwnedMember,
                },
                "test:AuthorizeClientContextWorkerStart",
            ),
            (
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
                    channel_id: channel_id.to_string(),
                    runtime_id,
                    fence_token,
                    generation,
                    interaction_id: interaction_id.to_string(),
                    operation_id: dsl_operation_id,
                    worker_identity: worker_identity.clone(),
                    started: true,
                },
                "test:ResolveClientContextWorkerStart",
            ),
        ] {
            machine
                .apply_session_dsl_input(&session_id, input, label)
                .await
                .expect("prepare exact running ClientContext worker");
        }

        (
            machine,
            session_id,
            channel_id,
            operation_id,
            interaction_id,
            worker_identity,
        )
    }

    async fn record_client_context_worker_terminal(
        machine: &crate::MeerkatMachine,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        operation_id: &meerkat_core::OperationId,
        interaction_id: meerkat_core::InteractionId,
        worker_identity: &str,
    ) {
        let state = machine
            .session_dsl_state(session_id)
            .await
            .expect("read current ClientContext worker binding");
        machine
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveDelegationWorkerTerminal {
                    channel_id: channel_id.to_string(),
                    runtime_id: state.active_runtime_id.expect("active runtime id"),
                    fence_token: state.active_fence_token.expect("active runtime fence"),
                    generation: state
                        .active_runtime_generation
                        .expect("active runtime generation"),
                    interaction_id: interaction_id.to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation_id,
                    ),
                    worker_identity: worker_identity.to_string(),
                    terminal: crate::meerkat_machine::dsl::LiveDelegationWorkerTerminalKind::Completed,
                },
                "test:RecordClientContextWorkerTerminal",
            )
            .await
            .expect("record exact ClientContext worker terminal");
    }

    #[tokio::test]
    async fn client_context_restart_reconciles_fresh_terminal_only_after_exact_revocation() {
        let (machine, session_id, channel_id, operation_id, interaction_id, worker_identity) =
            running_client_context_worker().await;
        let active = machine
            .live_delegation_recovery_snapshots(&session_id)
            .await
            .expect("project active ClientContext worker");
        assert_eq!(active.len(), 1);
        let active = active.into_iter().next().expect("one active worker");
        assert_eq!(
            active.phase(),
            crate::live_execution::LiveDelegationRecoveryPhase::Running
        );
        assert!(
            machine
                .reconcile_revoked_live_delegation_worker_after_restart(
                    &active,
                    crate::live_execution::LiveDelegationWorkerTerminalKind::Completed,
                )
                .await
                .is_err(),
            "an active/current provider channel must refuse restart reconciliation"
        );

        machine
            .abandon_live_open_admission(&session_id, &channel_id)
            .await
            .expect("revoke original ClientContext channel");
        let revoked = machine
            .live_delegation_recovery_snapshots(&session_id)
            .await
            .expect("project revoked ClientContext worker")
            .into_iter()
            .next()
            .expect("one revoked worker");
        let mismatched_worker = crate::live_execution::LiveDelegationRecoverySnapshot::new(
            session_id.clone(),
            channel_id.clone(),
            operation_id.clone(),
            interaction_id,
            format!("{worker_identity}-mismatch"),
            revoked.worker_ownership(),
            revoked.phase(),
            revoked.terminal(),
            revoked.late(),
            revoked.result_eligible(),
        );
        assert!(
            machine
                .reconcile_revoked_live_delegation_worker_after_restart(
                    &mismatched_worker,
                    crate::live_execution::LiveDelegationWorkerTerminalKind::Completed,
                )
                .await
                .is_err(),
            "restart reconciliation must reject a caller-substituted worker identity"
        );

        let reconciled = machine
            .reconcile_revoked_live_delegation_worker_after_restart(
                &revoked,
                crate::live_execution::LiveDelegationWorkerTerminalKind::Completed,
            )
            .await
            .expect("reconcile exact durable terminal after revocation");
        assert_eq!(reconciled.operation_id(), &operation_id);
        assert_eq!(reconciled.interaction_id(), interaction_id);
        assert_eq!(reconciled.worker_identity(), worker_identity);
        assert_eq!(
            reconciled.phase(),
            crate::live_execution::LiveDelegationRecoveryPhase::Retired
        );
        assert_eq!(
            reconciled.terminal(),
            Some(crate::live_execution::LiveDelegationWorkerTerminalKind::Completed)
        );
        assert!(reconciled.late());
        assert!(!reconciled.result_eligible());

        let replay = machine
            .reconcile_revoked_live_delegation_worker_after_restart(
                &revoked,
                crate::live_execution::LiveDelegationWorkerTerminalKind::Completed,
            )
            .await
            .expect("exact restart reconciliation replay converges");
        assert_eq!(replay, reconciled);

        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read restart-fenced generated state");
        let dsl_operation_id = crate::meerkat_machine::dsl::OperationId::from_domain(&operation_id);
        assert!(
            !state
                .live_result_released_operations
                .contains(&dsl_operation_id)
        );
        assert!(
            !state
                .live_result_delivery_channel_by_operation
                .contains_key(&dsl_operation_id)
        );
        assert!(
            !state
                .live_result_delivery_digest_by_operation
                .contains_key(&dsl_operation_id)
        );
        assert!(
            !state
                .live_result_delivery_observation_by_operation
                .contains_key(&dsl_operation_id)
        );
    }

    #[tokio::test]
    async fn client_context_restart_retires_already_terminal_worker_idempotently() {
        let (machine, session_id, channel_id, operation_id, interaction_id, worker_identity) =
            running_client_context_worker().await;
        record_client_context_worker_terminal(
            &machine,
            &session_id,
            &channel_id,
            &operation_id,
            interaction_id,
            &worker_identity,
        )
        .await;
        machine
            .abandon_live_open_admission(&session_id, &channel_id)
            .await
            .expect("revoke terminal ClientContext channel");
        let terminal = machine
            .live_delegation_recovery_snapshots(&session_id)
            .await
            .expect("project terminal ClientContext worker")
            .into_iter()
            .next()
            .expect("one terminal worker");
        assert_eq!(
            terminal.phase(),
            crate::live_execution::LiveDelegationRecoveryPhase::Terminal
        );
        assert!(terminal.result_eligible());

        let first = machine
            .reconcile_revoked_live_delegation_worker_after_restart(
                &terminal,
                crate::live_execution::LiveDelegationWorkerTerminalKind::Completed,
            )
            .await
            .expect("fence already-recorded terminal after restart");
        let replay = machine
            .reconcile_revoked_live_delegation_worker_after_restart(
                &terminal,
                crate::live_execution::LiveDelegationWorkerTerminalKind::Completed,
            )
            .await
            .expect("replay exact terminal restart reconciliation");
        assert_eq!(first, replay);
        assert_eq!(
            replay.phase(),
            crate::live_execution::LiveDelegationRecoveryPhase::Retired
        );
        assert!(replay.late());
        assert!(!replay.result_eligible());

        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read terminal replay state");
        let dsl_operation_id = crate::meerkat_machine::dsl::OperationId::from_domain(&operation_id);
        assert!(
            !state
                .live_result_released_operations
                .contains(&dsl_operation_id)
        );
        assert!(
            !state
                .live_result_delivery_channel_by_operation
                .contains_key(&dsl_operation_id)
        );
    }

    async fn admitted_live_bridge_operation_on(
        machine: crate::MeerkatMachine,
    ) -> (
        crate::MeerkatMachine,
        crate::live_execution::LiveBridgeOperationAdmission,
    ) {
        let (machine, session_id, channel_id) =
            bound_experimental_live_machine_on(machine, 0).await;
        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read active bridge binding");
        let runtime_id = state.active_runtime_id.expect("active runtime id");
        let fence_token = state.active_fence_token.expect("active runtime fence");
        let generation = state
            .active_runtime_generation
            .expect("active runtime generation");
        let interaction_id = meerkat_core::InteractionId::new();
        let provider_turn_ref = "test-channel-scoped-provider-turn".to_string();
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
                    channel_id: channel_id.to_string(),
                    runtime_id,
                    fence_token,
                    generation,
                    interaction_id: interaction_id.to_string(),
                    provider_turn_ref: provider_turn_ref.clone(),
                },
                "test:ObserveLiveProviderTurnStarted",
            )
            .await
            .expect("establish exact provider turn lineage");
        let provider = meerkat_core::LiveBridgeProviderCorrelation::new(
            provider_turn_ref,
            "test-channel-scoped-delegation",
            "test-channel-scoped-call",
        )
        .expect("valid provider correlation");
        let correlation =
            meerkat_core::LiveBridgeOperationCorrelation::new(channel_id, interaction_id, provider)
                .expect("valid bridge correlation");
        let canonical_context_revision = meerkat_core::Session::with_id(session_id.clone())
            .canonical_context_revision()
            .expect("derive exact test context revision");
        let request_digest = meerkat_core::LiveBridgeRequestDigest::derive(
            "production-shaped terminal replay request",
        )
        .expect("derive request digest");
        let admission = machine
            .admit_live_bridge_operation(
                &session_id,
                correlation,
                "test-durable-member",
                &canonical_context_revision,
                request_digest,
                None,
            )
            .await
            .expect("admit exact durable-member bridge operation");
        (machine, admission)
    }

    async fn admitted_live_bridge_operation() -> (
        crate::MeerkatMachine,
        crate::live_execution::LiveBridgeOperationAdmission,
    ) {
        admitted_live_bridge_operation_on(crate::MeerkatMachine::ephemeral()).await
    }

    async fn confirm_test_live_bridge_final_input(
        machine: &crate::MeerkatMachine,
        admission: &crate::live_execution::LiveBridgeOperationAdmission,
    ) -> crate::live_execution::LiveBridgeFinalInputAuthority {
        let binding = admission.binding();
        let correlation = admission.operation().domain_correlation();
        let (_, effects) = machine
            .apply_session_dsl_input(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::ConfirmLiveBridgeFinalInput {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    provider_turn_ref: correlation.provider().provider_turn_ref().to_string(),
                },
                "test:ConfirmLiveBridgeFinalInput",
            )
            .await
            .expect("confirm exact final input");
        machine
            .persist_live_bridge_recovery_state(
                admission.session_id(),
                "test:ConfirmLiveBridgeFinalInput",
            )
            .await
            .expect("persist exact final input");
        effects
            .as_slice()
            .iter()
            .find_map(|effect| {
                crate::live_execution::LiveBridgeFinalInputAuthority::from_generated_effect(
                    admission, effect,
                )
                .transpose()
            })
            .transpose()
            .expect("exact generated final-input effect")
            .expect("final-input authority")
    }

    async fn authorize_test_live_bridge_execution_start(
        machine: &crate::MeerkatMachine,
        admission: &crate::live_execution::LiveBridgeOperationAdmission,
    ) {
        confirm_test_live_bridge_final_input(machine, admission).await;
        machine
            .authorize_live_bridge_execution_start(admission)
            .await
            .expect("authorize exact durable execution start");
    }

    #[derive(Debug, Clone, Copy)]
    enum TestLiveBridgeClosePath {
        PlaybackOwnerLoss,
        CloseCustodyRevocation,
        CloseObservation,
    }

    async fn close_test_live_bridge_channel(
        machine: &crate::MeerkatMachine,
        admission: &crate::live_execution::LiveBridgeOperationAdmission,
        path: TestLiveBridgeClosePath,
    ) -> crate::live_execution::LiveBridgeRecoverySnapshot {
        let channel_id = admission
            .operation()
            .domain_correlation()
            .channel_id()
            .to_string();
        let input = match path {
            TestLiveBridgeClosePath::PlaybackOwnerLoss => {
                crate::meerkat_machine::dsl::MeerkatMachineInput::RevokeLivePlaybackOwner {
                    session_id: admission.session_id().to_string(),
                    channel_id,
                    owner_id: "test-playback-owner".to_string(),
                    readiness_id: "test-playback-readiness".to_string(),
                }
            }
            TestLiveBridgeClosePath::CloseCustodyRevocation => {
                crate::meerkat_machine::dsl::MeerkatMachineInput::RevokeLiveChannelCloseCustody {
                    session_id: admission.session_id().to_string(),
                    channel_id,
                    pending_receipt: None,
                    activation_receipt: Some("test-activation-receipt".to_string()),
                }
            }
            TestLiveBridgeClosePath::CloseObservation => {
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveCloseClosed {
                    session_id: admission.session_id().to_string(),
                    channel_id,
                    close_observation_sequence: 1,
                }
            }
        };
        machine
            .apply_session_dsl_input(admission.session_id(), input, "test:close live bridge")
            .await
            .expect("generated close transition accepts exact test custody");
        machine
            .persist_live_bridge_recovery_state(admission.session_id(), "test:close live bridge")
            .await
            .expect("persist generated bridge close state");
        let mut snapshots = machine
            .live_bridge_recovery_snapshots(admission.session_id())
            .await
            .expect("read closed bridge recovery snapshot");
        assert_eq!(snapshots.len(), 1);
        snapshots.pop().expect("one retained bridge operation")
    }

    async fn assert_running_close_then_reconcile(
        path: TestLiveBridgeClosePath,
        terminal: meerkat_core::MeerkatExecutionTerminal,
        result_digest: Option<&str>,
    ) {
        let (machine, admission) = admitted_live_bridge_operation().await;
        authorize_test_live_bridge_execution_start(&machine, &admission).await;
        let snapshot = close_test_live_bridge_channel(&machine, &admission, path).await;
        assert_eq!(snapshot.terminal(), None);
        assert_eq!(
            snapshot.phase(),
            meerkat_core::LiveBridgeOperationPhase::ExecutionRunning
        );
        assert_eq!(
            snapshot.cancellation_reason(),
            Some(meerkat_core::LiveBridgeCancellationReason::ChannelClose)
        );

        machine
            .reconcile_revoked_live_bridge_execution_terminal(&snapshot, terminal, result_digest)
            .await
            .expect("reconcile exact physical executor terminal after close");
        let settled = machine
            .live_bridge_recovery_snapshots(admission.session_id())
            .await
            .expect("read reconciled close snapshot");
        assert_eq!(settled[0].terminal(), Some(terminal));
        assert_eq!(settled[0].result_digest(), result_digest);
    }

    async fn settle_test_live_bridge_for_retirement(
        machine: &crate::MeerkatMachine,
        admission: &crate::live_execution::LiveBridgeOperationAdmission,
    ) {
        authorize_test_live_bridge_execution_start(machine, admission).await;
        machine
            .record_live_bridge_execution_terminal(
                admission,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:restart-retirement-result"),
            )
            .await
            .expect("record restart-test executor terminal");
        machine
            .record_live_bridge_outcome_receipt(admission.session_id(), admission.operation())
            .await
            .expect("record restart-test outcome receipt");
        close_test_live_bridge_channel(
            machine,
            admission,
            TestLiveBridgeClosePath::CloseCustodyRevocation,
        )
        .await;
    }

    #[tokio::test]
    async fn native_tool_settlement_retains_physical_result_and_retries_every_selected_effect() {
        use meerkat_core::ToolDispatchAdmission;
        let (machine, admission) = admitted_live_bridge_operation().await;
        let final_input = confirm_test_live_bridge_final_input(&machine, &admission).await;
        machine
            .authorize_live_bridge_execution_start(&admission)
            .await
            .unwrap();
        let gate = machine.live_bridge_tool_execution_gate(&admission);
        gate.release_final_input(&final_input).unwrap();
        let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let first = meerkat_core::ToolCallView {
            id: "completed",
            name: "tool",
            args: &args,
        };
        let second = meerkat_core::ToolCallView {
            id: "dropped",
            name: "tool",
            args: &args,
        };
        let kind = meerkat_core::LiveBridgeEffectKind::ToolDispatch;
        gate.await_dispatch_admission(first, None, kind)
            .await
            .unwrap();
        // This is the actual generated owner's existing fault: mutation has
        // committed in memory, but effect/receipt dispatch returns backoff.
        // It is not a failed database commit or proof of durability.
        machine
            .shared
            .test_fail_next_typed_dsl_post_commit_dispatch
            .store(true, std::sync::atomic::Ordering::Release);
        gate.record_dispatch_outcome(
            first,
            None,
            kind,
            meerkat_core::LiveBridgeEffectOutcome::Committed,
        )
        .await
        .unwrap_err();
        let (outcome, error) = gate.pending_settlement_for_test(first.id).await.unwrap();
        assert_eq!(
            outcome,
            Some(meerkat_core::LiveBridgeEffectOutcome::Committed)
        );
        assert!(matches!(
            error.as_deref(),
            Some(RuntimeDriverError::RecoveryBackoff { .. })
        ));
        gate.await_dispatch_admission(second, None, kind)
            .await
            .unwrap();
        machine
            .shared
            .test_fail_next_typed_dsl_post_commit_dispatch
            .store(true, std::sync::atomic::Ordering::Release);
        gate.settle_effects_before_terminal(&admission)
            .await
            .unwrap_err();
        let pending = [
            gate.pending_settlement_for_test(first.id).await,
            gate.pending_settlement_for_test(second.id).await,
        ];
        assert_eq!(
            pending.iter().filter(|entry| entry.is_some()).count(),
            1,
            "one failed receipt must not skip the other admission in the sweep"
        );
        if let Some((outcome, _)) = &pending[0] {
            assert_eq!(
                *outcome,
                Some(meerkat_core::LiveBridgeEffectOutcome::Committed)
            );
        }
        if let Some((outcome, _)) = &pending[1] {
            assert_eq!(
                *outcome,
                Some(meerkat_core::LiveBridgeEffectOutcome::Unknown)
            );
        }
        gate.settle_effects_before_terminal(&admission)
            .await
            .unwrap();
        assert!(gate.pending_settlement_for_test(first.id).await.is_none());
        assert!(gate.pending_settlement_for_test(second.id).await.is_none());
        assert!(
            gate.await_dispatch_admission(first, None, kind)
                .await
                .is_err(),
            "settlement retry never reopens the body dispatch gate"
        );
    }

    #[tokio::test]
    async fn live_bridge_terminal_commit_backoff_retry_returns_exact_replay_receipt() {
        let (machine, admission) = admitted_live_bridge_operation().await;
        authorize_test_live_bridge_execution_start(&machine, &admission).await;
        machine
            .shared
            .test_fail_next_typed_dsl_post_commit_dispatch
            .store(true, std::sync::atomic::Ordering::Release);

        let first = machine
            .record_live_bridge_execution_terminal(
                &admission,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:terminal-result"),
            )
            .await
            .expect_err("the injected post-commit failure must surface as recovery backoff");
        assert!(matches!(first, RuntimeDriverError::RecoveryBackoff { .. }));

        let escaped = machine
            .live_bridge_recovery_snapshots(admission.session_id())
            .await
            .expect("read durable bridge projection after escaped commit");
        assert_eq!(escaped.len(), 1);
        let escaped = &escaped[0];
        assert_eq!(escaped.operation(), admission.operation());
        assert_eq!(
            escaped.terminal(),
            Some(meerkat_core::MeerkatExecutionTerminal::Completed),
            "read-only recovery must observe a commit whose receipt dispatch escaped"
        );
        assert_eq!(escaped.result_digest(), Some("sha256:terminal-result"));
        assert_eq!(escaped.source_agent_identity(), "test-durable-member");

        let replay = machine
            .record_live_bridge_execution_terminal(
                &admission,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:terminal-result"),
            )
            .await
            .expect("an exact retry reconciles the committed terminal");
        assert!(replay.replayed());
        assert_eq!(
            replay.terminal(),
            meerkat_core::MeerkatExecutionTerminal::Completed
        );
        assert_eq!(replay.result_digest(), Some("sha256:terminal-result"));

        let mismatch = machine
            .record_live_bridge_execution_terminal(
                &admission,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:different-terminal-result"),
            )
            .await
            .expect_err("terminal reconciliation must reject a different digest");
        assert!(matches!(
            mismatch,
            RuntimeDriverError::ValidationFailed { .. }
        ));
    }

    #[tokio::test]
    async fn live_bridge_recovery_snapshot_fences_claimed_submission_without_resend_authority() {
        let (machine, admission) = admitted_live_bridge_operation().await;
        authorize_test_live_bridge_execution_start(&machine, &admission).await;
        let terminal = machine
            .record_live_bridge_execution_terminal(
                &admission,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:completed-output"),
            )
            .await
            .expect("record bridge terminal");
        let submission = machine
            .authorize_live_bridge_submission(
                &terminal,
                meerkat_core::LiveBridgeOutputKind::Success,
                "sha256:completed-output",
            )
            .await
            .expect("authorize exact provider submission");
        let _escaped_attempt = machine
            .claim_live_bridge_submission_attempt(&submission)
            .await
            .expect("consume the sole provider send attempt");

        let channel_id = admission.operation().domain_correlation().channel_id();
        machine
            .abandon_live_open_admission(admission.session_id(), channel_id)
            .await
            .expect("restart abandons stale channel without provider IO");

        let snapshots = machine
            .live_bridge_recovery_snapshots(admission.session_id())
            .await
            .expect("read abandoned bridge snapshot");
        assert_eq!(snapshots.len(), 1);
        assert_eq!(
            snapshots[0].submission_state(),
            Some(meerkat_core::LiveBridgeSubmissionState::SubmissionAmbiguous),
            "a consumed attempt is terminally ambiguous and cannot be resent"
        );
        assert_eq!(
            snapshots[0].terminal(),
            Some(meerkat_core::MeerkatExecutionTerminal::Completed),
            "channel abandonment must not rewrite the physical executor terminal"
        );
    }

    #[tokio::test]
    async fn live_bridge_abandon_before_execution_start_records_physical_cancelled() {
        let (machine, admission) = admitted_live_bridge_operation().await;
        let channel_id = admission.operation().domain_correlation().channel_id();
        machine
            .abandon_live_open_admission(admission.session_id(), channel_id)
            .await
            .expect("abandon pre-execution bridge");

        let snapshots = machine
            .live_bridge_recovery_snapshots(admission.session_id())
            .await
            .expect("read pre-execution abandonment");
        assert_eq!(snapshots.len(), 1);
        assert_eq!(
            snapshots[0].terminal(),
            Some(meerkat_core::MeerkatExecutionTerminal::Cancelled)
        );
        assert_eq!(
            snapshots[0].phase(),
            meerkat_core::LiveBridgeOperationPhase::ExecutionTerminal
        );
    }

    #[tokio::test]
    async fn live_bridge_revoked_running_execution_reconciles_terminal_exactly_once() {
        let (machine, admission) = admitted_live_bridge_operation().await;
        authorize_test_live_bridge_execution_start(&machine, &admission).await;
        let channel_id = admission.operation().domain_correlation().channel_id();
        machine
            .abandon_live_open_admission(admission.session_id(), channel_id)
            .await
            .expect("fence running bridge before recovery");

        let snapshots = machine
            .live_bridge_recovery_snapshots(admission.session_id())
            .await
            .expect("read fenced running bridge");
        assert_eq!(snapshots.len(), 1);
        let snapshot = &snapshots[0];
        assert_eq!(snapshot.terminal(), None);
        assert_eq!(
            snapshot.phase(),
            meerkat_core::LiveBridgeOperationPhase::ExecutionRunning
        );
        assert_eq!(snapshot.submission_state(), None);

        let first = machine
            .reconcile_revoked_live_bridge_execution_terminal(
                snapshot,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:recovered-physical-result"),
            )
            .await
            .expect("record exact recovered physical terminal");
        assert!(!first.replayed());
        let replay = machine
            .reconcile_revoked_live_bridge_execution_terminal(
                snapshot,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:recovered-physical-result"),
            )
            .await
            .expect("exact recovery replay is idempotent");
        assert!(replay.replayed());

        let settled = machine
            .live_bridge_recovery_snapshots(admission.session_id())
            .await
            .expect("read reconciled physical terminal");
        assert_eq!(
            settled[0].terminal(),
            Some(meerkat_core::MeerkatExecutionTerminal::Completed)
        );
        assert_eq!(
            settled[0].result_digest(),
            Some("sha256:recovered-physical-result")
        );
        assert_eq!(settled[0].submission_state(), None);
        assert!(
            !machine
                .live_channel_is_active_for_session(admission.session_id(), channel_id)
                .await,
            "terminal reconciliation must not reopen provider submission custody"
        );
    }

    #[tokio::test]
    async fn live_bridge_close_after_start_before_start_failure_reconciles_failed() {
        let (machine, admission) = admitted_live_bridge_operation().await;
        authorize_test_live_bridge_execution_start(&machine, &admission).await;
        let channel_id = admission.operation().domain_correlation().channel_id();
        machine
            .abandon_live_open_admission(admission.session_id(), channel_id)
            .await
            .expect("close channel after execution start authority");
        let snapshot = machine
            .live_bridge_recovery_snapshots(admission.session_id())
            .await
            .expect("read start-failure recovery snapshot")
            .pop()
            .expect("one bridge operation");

        let failed = machine
            .reconcile_revoked_live_bridge_execution_terminal(
                &snapshot,
                meerkat_core::MeerkatExecutionTerminal::Failed,
                None,
            )
            .await
            .expect("reconcile executor start failure after channel close");
        assert_eq!(
            failed.terminal(),
            meerkat_core::MeerkatExecutionTerminal::Failed
        );
        assert_eq!(failed.result_digest(), None);
        let settled = machine
            .live_bridge_recovery_snapshots(admission.session_id())
            .await
            .expect("read failed physical terminal");
        assert_eq!(
            settled[0].terminal(),
            Some(meerkat_core::MeerkatExecutionTerminal::Failed)
        );
        assert_eq!(settled[0].submission_state(), None);
    }

    #[tokio::test]
    async fn live_bridge_playback_owner_loss_keeps_running_terminal_reconcilable() {
        assert_running_close_then_reconcile(
            TestLiveBridgeClosePath::PlaybackOwnerLoss,
            meerkat_core::MeerkatExecutionTerminal::Completed,
            Some("sha256:playback-owner-late-result"),
        )
        .await;
    }

    #[tokio::test]
    async fn live_bridge_close_custody_loss_keeps_running_failure_reconcilable() {
        assert_running_close_then_reconcile(
            TestLiveBridgeClosePath::CloseCustodyRevocation,
            meerkat_core::MeerkatExecutionTerminal::Failed,
            None,
        )
        .await;
    }

    #[tokio::test]
    async fn live_bridge_close_observation_keeps_running_terminal_reconcilable() {
        assert_running_close_then_reconcile(
            TestLiveBridgeClosePath::CloseObservation,
            meerkat_core::MeerkatExecutionTerminal::Completed,
            Some("sha256:close-observation-late-result"),
        )
        .await;
    }

    #[tokio::test]
    async fn live_bridge_close_permanently_suppresses_authorized_provider_submission() {
        let (machine, admission) = admitted_live_bridge_operation().await;
        authorize_test_live_bridge_execution_start(&machine, &admission).await;
        let terminal = machine
            .record_live_bridge_execution_terminal(
                &admission,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:provider-suppression-output"),
            )
            .await
            .expect("record physical terminal before provider suppression");
        machine
            .authorize_live_bridge_submission(
                &terminal,
                meerkat_core::LiveBridgeOutputKind::Success,
                "sha256:provider-suppression-output",
            )
            .await
            .expect("authorize provider submission before close");

        let snapshot = close_test_live_bridge_channel(
            &machine,
            &admission,
            TestLiveBridgeClosePath::CloseCustodyRevocation,
        )
        .await;
        assert_eq!(
            snapshot.terminal(),
            Some(meerkat_core::MeerkatExecutionTerminal::Completed)
        );
        assert_eq!(
            snapshot.submission_state(),
            Some(meerkat_core::LiveBridgeSubmissionState::CallAbandonedByClose)
        );
    }

    #[tokio::test]
    async fn live_bridge_retirement_waits_for_custody_then_prunes_effect_companions() {
        let (machine, admission) = admitted_live_bridge_operation().await;
        confirm_test_live_bridge_final_input(&machine, &admission).await;
        let effect = machine
            .authorize_live_bridge_effect(
                &admission,
                meerkat_core::LiveBridgeEffectKind::ToolDispatch,
            )
            .await
            .expect("authorize one exact bridge effect");
        let dispatch = machine
            .consume_live_bridge_effect_authority(&effect)
            .await
            .expect("consume exact bridge effect authority");
        machine
            .record_live_bridge_effect_outcome(
                &dispatch,
                meerkat_core::LiveBridgeEffectOutcome::Committed,
            )
            .await
            .expect("record exact terminal bridge effect outcome");
        machine
            .authorize_live_bridge_execution_start(&admission)
            .await
            .expect("authorize execution after effect settlement");
        machine
            .record_live_bridge_execution_terminal(
                &admission,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:retirement-result"),
            )
            .await
            .expect("record exact executor terminal");
        machine
            .record_live_bridge_outcome_receipt(admission.session_id(), admission.operation())
            .await
            .expect("record append-only outcome receipt");

        let unsettled = machine
            .retire_settled_live_bridge_operation(admission.session_id(), admission.operation())
            .await
            .expect_err("active operation custody must prevent early retirement");
        assert!(matches!(
            unsettled,
            RuntimeDriverError::ValidationFailed { .. }
        ));

        close_test_live_bridge_channel(
            &machine,
            &admission,
            TestLiveBridgeClosePath::CloseCustodyRevocation,
        )
        .await;
        assert!(
            machine
                .retire_settled_live_bridge_operation(
                    admission.session_id(),
                    admission.operation(),
                )
                .await
                .expect("machine retires the fully settled operation")
        );
        let state = machine
            .session_dsl_state(admission.session_id())
            .await
            .expect("read compacted generated state");
        assert!(state.live_bridge_channel_by_operation.is_empty());
        assert!(state.live_bridge_effect_operation_by_authority.is_empty());
        assert!(state.live_bridge_effect_kind_by_authority.is_empty());
        assert!(state.live_bridge_consumed_effect_authorities.is_empty());
        assert!(state.live_bridge_in_flight_effect_authorities.is_empty());
        assert!(state.live_bridge_effect_outcome_by_authority.is_empty());
        assert!(
            !machine
                .retire_settled_live_bridge_operation(
                    admission.session_id(),
                    admission.operation(),
                )
                .await
                .expect("already-absent retirement retry converges")
        );
    }

    #[tokio::test]
    async fn live_bridge_retirement_waits_for_outcome_receipt_after_provider_suppression() {
        let (machine, admission) = admitted_live_bridge_operation().await;
        authorize_test_live_bridge_execution_start(&machine, &admission).await;
        machine
            .record_live_bridge_execution_terminal(
                &admission,
                meerkat_core::MeerkatExecutionTerminal::Failed,
                None,
            )
            .await
            .expect("record exact failed executor terminal");
        close_test_live_bridge_channel(
            &machine,
            &admission,
            TestLiveBridgeClosePath::PlaybackOwnerLoss,
        )
        .await;

        let unsettled = machine
            .retire_settled_live_bridge_operation(admission.session_id(), admission.operation())
            .await
            .expect_err("projection obligation must prevent early retirement");
        assert!(matches!(
            unsettled,
            RuntimeDriverError::ValidationFailed { .. }
        ));
        machine
            .record_live_bridge_outcome_receipt(admission.session_id(), admission.operation())
            .await
            .expect("record append-only outcome receipt after provider suppression");
        assert!(
            machine
                .retire_settled_live_bridge_operation(
                    admission.session_id(),
                    admission.operation(),
                )
                .await
                .expect("receipt closes the final retirement obligation")
        );
    }

    #[tokio::test]
    async fn live_bridge_retirement_converges_when_provider_terminal_precedes_outcome_receipt() {
        let (machine, admission) = admitted_live_bridge_operation().await;
        authorize_test_live_bridge_execution_start(&machine, &admission).await;
        let terminal = machine
            .record_live_bridge_execution_terminal(
                &admission,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:provider-first-output"),
            )
            .await
            .expect("record provider-first executor terminal");
        let submission = machine
            .authorize_live_bridge_submission(
                &terminal,
                meerkat_core::LiveBridgeOutputKind::Success,
                "sha256:provider-first-output",
            )
            .await
            .expect("authorize provider-first submission");
        let attempt = machine
            .claim_live_bridge_submission_attempt(&submission)
            .await
            .expect("claim provider-first submission");
        machine
            .record_live_bridge_submission_local_write(attempt)
            .await
            .expect("record provider-first local write");
        machine
            .resolve_live_bridge_submission(
                &submission,
                meerkat_core::LiveBridgeSubmissionObservation::ProviderProcessed,
            )
            .await
            .expect("record provider-processed terminal");

        let unsettled = machine
            .retire_settled_live_bridge_operation(admission.session_id(), admission.operation())
            .await
            .expect_err("provider terminal alone cannot satisfy projection receipt");
        assert!(matches!(
            unsettled,
            RuntimeDriverError::ValidationFailed { .. }
        ));
        machine
            .record_live_bridge_outcome_receipt(admission.session_id(), admission.operation())
            .await
            .expect("record provider-first outcome receipt");
        assert!(
            machine
                .retire_settled_live_bridge_operation(
                    admission.session_id(),
                    admission.operation(),
                )
                .await
                .expect("provider-first and receipt-second facts retire")
        );
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "sqlite-store"))]
    #[tokio::test]
    async fn live_bridge_recovery_snapshot_and_terminal_survive_cold_restart() {
        let dir = tempfile::TempDir::new().expect("temporary runtime store");
        let path = dir.path().join("live-bridge-restart.sqlite3");
        let (session_id, operation, ambiguous_session_id, ambiguous_operation) = {
            let store = std::sync::Arc::new(
                crate::store::SqliteRuntimeStore::new(path.clone())
                    .expect("create sqlite runtime store"),
            ) as std::sync::Arc<dyn crate::store::RuntimeStore>;
            let machine =
                crate::MeerkatMachine::persistent_without_blobs(store).expect("persistent machine");
            let (machine, admission) = admitted_live_bridge_operation_on(machine).await;
            authorize_test_live_bridge_execution_start(&machine, &admission).await;
            machine
                .abandon_live_open_admission(
                    admission.session_id(),
                    admission.operation().domain_correlation().channel_id(),
                )
                .await
                .expect("fence running bridge before cold restart");
            let (machine, ambiguous_admission) = admitted_live_bridge_operation_on(machine).await;
            authorize_test_live_bridge_execution_start(&machine, &ambiguous_admission).await;
            let terminal = machine
                .record_live_bridge_execution_terminal(
                    &ambiguous_admission,
                    meerkat_core::MeerkatExecutionTerminal::Completed,
                    Some("sha256:ambiguous-result"),
                )
                .await
                .expect("record terminal before ambiguous submission");
            let submission = machine
                .authorize_live_bridge_submission(
                    &terminal,
                    meerkat_core::LiveBridgeOutputKind::Success,
                    "sha256:ambiguous-result",
                )
                .await
                .expect("authorize submission before restart");
            let _attempt = machine
                .claim_live_bridge_submission_attempt(&submission)
                .await
                .expect("durably claim provider send before close");
            machine
                .abandon_live_open_admission(
                    ambiguous_admission.session_id(),
                    ambiguous_admission
                        .operation()
                        .domain_correlation()
                        .channel_id(),
                )
                .await
                .expect("close claimed submission as ambiguous");
            (
                admission.session_id().clone(),
                admission.operation().clone(),
                ambiguous_admission.session_id().clone(),
                ambiguous_admission.operation().clone(),
            )
        };

        let restarted_store = std::sync::Arc::new(
            crate::store::SqliteRuntimeStore::new(path).expect("reopen sqlite runtime store"),
        ) as std::sync::Arc<dyn crate::store::RuntimeStore>;
        let restarted = crate::MeerkatMachine::persistent_without_blobs(restarted_store)
            .expect("persistent machine");
        restarted
            .register_session(session_id.clone())
            .await
            .expect("recover persisted bridge session");
        restarted
            .register_session(ambiguous_session_id.clone())
            .await
            .expect("recover persisted ambiguous submission session");
        let recovered = restarted
            .live_bridge_recovery_snapshots(&session_id)
            .await
            .expect("read bridge snapshot after cold restart");
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].operation(), &operation);
        assert_eq!(recovered[0].terminal(), None);
        assert_eq!(
            recovered[0].phase(),
            meerkat_core::LiveBridgeOperationPhase::ExecutionRunning
        );
        assert_eq!(
            recovered[0].cancellation_reason(),
            Some(meerkat_core::LiveBridgeCancellationReason::ChannelClose)
        );
        let ambiguous = restarted
            .live_bridge_recovery_snapshots(&ambiguous_session_id)
            .await
            .expect("read ambiguous bridge after cold restart");
        assert_eq!(ambiguous.len(), 1);
        assert_eq!(ambiguous[0].operation(), &ambiguous_operation);
        assert_eq!(
            ambiguous[0].terminal(),
            Some(meerkat_core::MeerkatExecutionTerminal::Completed)
        );
        assert_eq!(
            ambiguous[0].result_digest(),
            Some("sha256:ambiguous-result")
        );
        assert_eq!(
            ambiguous[0].submission_state(),
            Some(meerkat_core::LiveBridgeSubmissionState::SubmissionAmbiguous)
        );

        let terminal = restarted
            .reconcile_revoked_live_bridge_execution_terminal(
                &recovered[0],
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:cold-restart-result"),
            )
            .await
            .expect("reconcile physical terminal after cold restart");
        assert_eq!(terminal.operation(), &operation);
        assert!(!terminal.replayed());
        let settled = restarted
            .live_bridge_recovery_snapshots(&session_id)
            .await
            .expect("read settled bridge after cold restart");
        assert_eq!(
            settled[0].result_digest(),
            Some("sha256:cold-restart-result")
        );
        assert_eq!(settled[0].submission_state(), None);

        drop(restarted);
        let final_store = std::sync::Arc::new(
            crate::store::SqliteRuntimeStore::new(dir.path().join("live-bridge-restart.sqlite3"))
                .expect("reopen sqlite runtime store after terminal reconciliation"),
        ) as std::sync::Arc<dyn crate::store::RuntimeStore>;
        let final_machine = crate::MeerkatMachine::persistent_without_blobs(final_store)
            .expect("persistent machine");
        final_machine
            .register_session(session_id.clone())
            .await
            .expect("recover settled bridge session");
        final_machine
            .register_session(ambiguous_session_id.clone())
            .await
            .expect("recover ambiguous bridge session a second time");
        let final_settled = final_machine
            .live_bridge_recovery_snapshots(&session_id)
            .await
            .expect("read terminal bridge after second restart");
        assert_eq!(
            final_settled[0].result_digest(),
            Some("sha256:cold-restart-result")
        );
        let final_ambiguous = final_machine
            .live_bridge_recovery_snapshots(&ambiguous_session_id)
            .await
            .expect("read ambiguous bridge after second restart");
        assert_eq!(
            final_ambiguous[0].submission_state(),
            Some(meerkat_core::LiveBridgeSubmissionState::SubmissionAmbiguous)
        );
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "sqlite-store"))]
    #[tokio::test]
    async fn restored_running_bridge_is_restart_fenced_before_terminal_reconciliation() {
        let dir = tempfile::TempDir::new().expect("temporary runtime store");
        let path = dir.path().join("live-bridge-abrupt-restart.sqlite3");
        let (session_id, operation) = {
            let store = std::sync::Arc::new(
                crate::store::SqliteRuntimeStore::new(path.clone())
                    .expect("create sqlite runtime store"),
            ) as std::sync::Arc<dyn crate::store::RuntimeStore>;
            let machine =
                crate::MeerkatMachine::persistent_without_blobs(store).expect("persistent machine");
            let (machine, admission) = admitted_live_bridge_operation_on(machine).await;
            authorize_test_live_bridge_execution_start(&machine, &admission).await;
            (
                admission.session_id().clone(),
                admission.operation().clone(),
            )
        };

        let restarted_store = std::sync::Arc::new(
            crate::store::SqliteRuntimeStore::new(path.clone())
                .expect("reopen sqlite runtime store after abrupt drop"),
        ) as std::sync::Arc<dyn crate::store::RuntimeStore>;
        let restarted = crate::MeerkatMachine::persistent_without_blobs(restarted_store)
            .expect("persistent machine");
        restarted
            .register_session(session_id.clone())
            .await
            .expect("recover abruptly dropped bridge session");
        let recovered = restarted
            .live_bridge_recovery_snapshots(&session_id)
            .await
            .expect("read abruptly dropped running bridge");
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].operation(), &operation);
        assert_eq!(
            recovered[0].phase(),
            meerkat_core::LiveBridgeOperationPhase::ExecutionRunning
        );
        assert_eq!(recovered[0].terminal(), None);
        assert_eq!(recovered[0].cancellation_reason(), None);
        assert!(
            !restarted
                .live_channel_is_active_for_session(
                    &session_id,
                    operation.domain_correlation().channel_id(),
                )
                .await,
            "cold recovery must not restore stale live binding atoms"
        );

        let fenced = restarted
            .fence_restored_live_bridge_operation_for_restart(&recovered[0])
            .await
            .expect("fence restored bridge before child observation");
        assert_eq!(
            fenced.cancellation_reason(),
            Some(meerkat_core::LiveBridgeCancellationReason::Restart)
        );
        assert_eq!(
            fenced.phase(),
            meerkat_core::LiveBridgeOperationPhase::ExecutionRunning
        );
        assert_eq!(fenced.terminal(), None);
        assert_eq!(fenced.submission_state(), None);
        let replayed_fence = restarted
            .fence_restored_live_bridge_operation_for_restart(&fenced)
            .await
            .expect("exact restart fence replay is idempotent");
        assert_eq!(replayed_fence, fenced);

        restarted
            .reconcile_revoked_live_bridge_execution_terminal(
                &fenced,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:late-executor-result"),
            )
            .await
            .expect("reconcile late executor terminal after restart fence");
        let settled = restarted
            .live_bridge_recovery_snapshots(&session_id)
            .await
            .expect("read restart-fenced terminal");
        assert_eq!(
            settled[0].terminal(),
            Some(meerkat_core::MeerkatExecutionTerminal::Completed)
        );
        assert_eq!(
            settled[0].result_digest(),
            Some("sha256:late-executor-result")
        );
        assert_eq!(settled[0].submission_state(), None);
        assert_eq!(
            settled[0].cancellation_reason(),
            Some(meerkat_core::LiveBridgeCancellationReason::Restart),
            "late physical terminal must not reopen provider submission custody"
        );

        drop(restarted);
        let final_store = std::sync::Arc::new(
            crate::store::SqliteRuntimeStore::new(path)
                .expect("reopen sqlite runtime store after late terminal"),
        ) as std::sync::Arc<dyn crate::store::RuntimeStore>;
        let final_machine = crate::MeerkatMachine::persistent_without_blobs(final_store)
            .expect("persistent machine");
        final_machine
            .register_session(session_id.clone())
            .await
            .expect("recover restart-fenced terminal session");
        let final_snapshot = final_machine
            .live_bridge_recovery_snapshots(&session_id)
            .await
            .expect("read restart-fenced terminal after second reopen");
        assert_eq!(final_snapshot, settled);
    }

    #[tokio::test]
    async fn live_bridge_external_authority_waits_for_durable_lifecycle_acknowledgement() {
        let start_store = std::sync::Arc::new(crate::store::InMemoryRuntimeStore::new());
        let start_machine = crate::MeerkatMachine::persistent_without_blobs(start_store.clone())
            .expect("persistent machine");
        let (start_machine, start_admission) =
            admitted_live_bridge_operation_on(start_machine).await;
        confirm_test_live_bridge_final_input(&start_machine, &start_admission).await;
        start_store.fail_next_machine_lifecycle_commit();
        let start_error = start_machine
            .authorize_live_bridge_execution_start(&start_admission)
            .await
            .expect_err("execution start authority must not escape before persistence");
        assert!(start_error.to_string().contains("lifecycle persist failed"));
        let start_session_id = start_admission.session_id().clone();
        let start_operation = start_admission.operation().clone();
        drop(start_machine);

        let restarted_start = crate::MeerkatMachine::persistent_without_blobs(start_store.clone())
            .expect("persistent machine");
        restarted_start
            .register_session(start_session_id.clone())
            .await
            .expect("recover pre-start durable image");
        let pre_start = restarted_start
            .live_bridge_recovery_snapshots(&start_session_id)
            .await
            .expect("read pre-start durable image");
        assert_eq!(pre_start[0].operation(), &start_operation);
        assert_eq!(
            pre_start[0].phase(),
            meerkat_core::LiveBridgeOperationPhase::FinalInputAuthorized,
            "a failed lifecycle commit must not make executor start recoverable as accepted"
        );

        let lost_start_store = std::sync::Arc::new(crate::store::InMemoryRuntimeStore::new());
        let lost_start_machine =
            crate::MeerkatMachine::persistent_without_blobs(lost_start_store.clone())
                .expect("persistent machine");
        let (lost_start_machine, lost_start_admission) =
            admitted_live_bridge_operation_on(lost_start_machine).await;
        confirm_test_live_bridge_final_input(&lost_start_machine, &lost_start_admission).await;
        lost_start_store.lose_next_machine_lifecycle_commit_acknowledgement();
        let lost_start_error = lost_start_machine
            .authorize_live_bridge_execution_start(&lost_start_admission)
            .await
            .expect_err("acknowledgement loss must not release execution start authority");
        assert!(
            lost_start_error
                .to_string()
                .contains("lifecycle persist failed")
        );
        let lost_start_session_id = lost_start_admission.session_id().clone();
        drop(lost_start_machine);
        let restarted_lost_start =
            crate::MeerkatMachine::persistent_without_blobs(lost_start_store)
                .expect("persistent machine");
        restarted_lost_start
            .register_session(lost_start_session_id.clone())
            .await
            .expect("recover committed execution start marker");
        let committed_start = restarted_lost_start
            .live_bridge_recovery_snapshots(&lost_start_session_id)
            .await
            .expect("read committed execution start marker");
        assert_eq!(
            committed_start[0].phase(),
            meerkat_core::LiveBridgeOperationPhase::ExecutionRunning,
            "acknowledgement loss must preserve the no-replay marker even though no start authority escaped"
        );

        let submission_store = std::sync::Arc::new(crate::store::InMemoryRuntimeStore::new());
        let submission_machine =
            crate::MeerkatMachine::persistent_without_blobs(submission_store.clone())
                .expect("persistent machine");
        let (submission_machine, submission_admission) =
            admitted_live_bridge_operation_on(submission_machine).await;
        authorize_test_live_bridge_execution_start(&submission_machine, &submission_admission)
            .await;
        let terminal = submission_machine
            .record_live_bridge_execution_terminal(
                &submission_admission,
                meerkat_core::MeerkatExecutionTerminal::Completed,
                Some("sha256:ack-lost-result"),
            )
            .await
            .expect("record terminal before submission claim");
        let submission = submission_machine
            .authorize_live_bridge_submission(
                &terminal,
                meerkat_core::LiveBridgeOutputKind::Success,
                "sha256:ack-lost-result",
            )
            .await
            .expect("authorize provider submission");
        submission_store.lose_next_machine_lifecycle_commit_acknowledgement();
        let claim_error = submission_machine
            .claim_live_bridge_submission_attempt(&submission)
            .await
            .expect_err("provider send claim must not escape after acknowledgement loss");
        assert!(claim_error.to_string().contains("lifecycle persist failed"));
        let submission_session_id = submission_admission.session_id().clone();
        let submission_operation = submission_admission.operation().clone();
        drop(submission_machine);

        let restarted_submission =
            crate::MeerkatMachine::persistent_without_blobs(submission_store)
                .expect("persistent machine");
        restarted_submission
            .register_session(submission_session_id.clone())
            .await
            .expect("recover committed submission claim");
        let claimed = restarted_submission
            .live_bridge_recovery_snapshots(&submission_session_id)
            .await
            .expect("read committed submission claim");
        assert_eq!(
            claimed[0].submission_state(),
            Some(meerkat_core::LiveBridgeSubmissionState::SubmissionAttemptClaimed)
        );
        let recovered = restarted_submission
            .recover_live_bridge_submission(&submission_session_id, &submission_operation)
            .await
            .expect("fence acknowledged-or-not submission as ambiguous");
        assert_eq!(
            recovered.state(),
            meerkat_core::LiveBridgeSubmissionState::SubmissionAmbiguous
        );
        let replay = restarted_submission
            .recover_live_bridge_submission(&submission_session_id, &submission_operation)
            .await
            .expect("exact ambiguity recovery replay converges");
        assert_eq!(
            replay.state(),
            meerkat_core::LiveBridgeSubmissionState::SubmissionAmbiguous
        );
    }

    #[tokio::test]
    async fn live_bridge_retirement_converges_across_both_persistence_crash_windows() {
        let before_store = std::sync::Arc::new(crate::store::InMemoryRuntimeStore::new());
        let before_machine = crate::MeerkatMachine::persistent_without_blobs(before_store.clone())
            .expect("persistent machine");
        let (before_machine, before_admission) =
            admitted_live_bridge_operation_on(before_machine).await;
        settle_test_live_bridge_for_retirement(&before_machine, &before_admission).await;
        let before_session_id = before_admission.session_id().clone();
        let before_operation = before_admission.operation().clone();
        drop(before_machine);

        let restarted_before =
            crate::MeerkatMachine::persistent_without_blobs(before_store.clone())
                .expect("persistent machine");
        restarted_before
            .register_session(before_session_id.clone())
            .await
            .expect("recover terminal bridge before retirement");
        let recovered = restarted_before
            .live_bridge_recovery_snapshots(&before_session_id)
            .await
            .expect("read terminal bridge before retirement");
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].operation(), &before_operation);
        let recovered_state = restarted_before
            .session_dsl_state(&before_session_id)
            .await
            .expect("read recovered retirement facts");
        let dsl_operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(before_operation.operation_id());
        assert!(
            recovered_state
                .live_bridge_execution_started_operations
                .contains(&dsl_operation_id)
        );
        assert!(
            recovered_state
                .live_bridge_outcome_receipt_required_operations
                .contains(&dsl_operation_id)
        );
        assert!(
            recovered_state
                .live_bridge_outcome_receipt_operations
                .contains(&dsl_operation_id)
        );
        assert!(
            restarted_before
                .retire_settled_live_bridge_operation(&before_session_id, &before_operation)
                .await
                .expect("retire recovered fully settled bridge")
        );
        drop(restarted_before);

        let after_retirement = crate::MeerkatMachine::persistent_without_blobs(before_store)
            .expect("persistent machine");
        after_retirement
            .register_session(before_session_id.clone())
            .await
            .expect("recover bridge after retirement persistence");
        assert!(
            after_retirement
                .live_bridge_recovery_snapshots(&before_session_id)
                .await
                .expect("read compacted recovery image")
                .is_empty()
        );
        assert!(
            !after_retirement
                .retire_settled_live_bridge_operation(&before_session_id, &before_operation)
                .await
                .expect("post-restart already-absent retry converges")
        );

        let lost_ack_store = std::sync::Arc::new(crate::store::InMemoryRuntimeStore::new());
        let lost_ack_machine =
            crate::MeerkatMachine::persistent_without_blobs(lost_ack_store.clone())
                .expect("persistent machine");
        let (lost_ack_machine, lost_ack_admission) =
            admitted_live_bridge_operation_on(lost_ack_machine).await;
        settle_test_live_bridge_for_retirement(&lost_ack_machine, &lost_ack_admission).await;
        let lost_ack_session_id = lost_ack_admission.session_id().clone();
        let lost_ack_operation = lost_ack_admission.operation().clone();
        lost_ack_store.lose_next_machine_lifecycle_commit_acknowledgement();
        let lost_ack = lost_ack_machine
            .retire_settled_live_bridge_operation(&lost_ack_session_id, &lost_ack_operation)
            .await
            .expect_err("retirement acknowledgement loss must surface");
        assert!(lost_ack.to_string().contains("lifecycle persist failed"));
        drop(lost_ack_machine);

        let restarted_lost_ack = crate::MeerkatMachine::persistent_without_blobs(lost_ack_store)
            .expect("persistent machine");
        restarted_lost_ack
            .register_session(lost_ack_session_id.clone())
            .await
            .expect("recover committed retirement after acknowledgement loss");
        assert!(
            restarted_lost_ack
                .live_bridge_recovery_snapshots(&lost_ack_session_id)
                .await
                .expect("read committed retirement after acknowledgement loss")
                .is_empty()
        );
        assert!(
            !restarted_lost_ack
                .retire_settled_live_bridge_operation(&lost_ack_session_id, &lost_ack_operation,)
                .await
                .expect("acknowledgement-loss retry converges as already absent")
        );
    }

    #[tokio::test]
    async fn live_bridge_generated_admission_refuses_operation_beyond_durable_bound() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let initial = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read active channel state");
        let runtime_id = initial.active_runtime_id.clone().expect("runtime id");
        let fence_token = initial.active_fence_token.expect("runtime fence");
        let generation = initial
            .active_runtime_generation
            .expect("runtime generation");
        let interaction_id = meerkat_core::InteractionId::new();
        let provider_turn_ref = "capacity-provider-turn".to_string();
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
                    channel_id: channel_id.to_string(),
                    runtime_id: runtime_id.clone(),
                    fence_token,
                    generation,
                    interaction_id: interaction_id.to_string(),
                    provider_turn_ref: provider_turn_ref.clone(),
                },
                "test:ObserveLiveProviderTurnStartedForCapacity",
            )
            .await
            .expect("establish provider lineage for bounded admission");
        let mut bounded = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read bounded base state");
        for ordinal in 0..crate::live_execution::MAX_DURABLE_LIVE_BRIDGE_OPERATIONS {
            let operation_id = crate::meerkat_machine::dsl::OperationId(format!(
                "\"00000000-0000-0000-0000-{ordinal:012}\""
            ));
            let historical_channel = format!("historical-live-channel:{ordinal}");
            bounded
                .live_bridge_channel_by_operation
                .insert(operation_id.clone(), historical_channel.clone());
            bounded.live_bridge_interaction_by_operation.insert(
                operation_id.clone(),
                format!("00000000-0000-0000-0001-{ordinal:012}"),
            );
            bounded
                .live_bridge_provider_turn_by_operation
                .insert(operation_id.clone(), format!("historical-turn:{ordinal}"));
            bounded.live_bridge_provider_delegation_by_operation.insert(
                operation_id.clone(),
                format!("historical-delegation:{ordinal}"),
            );
            bounded
                .live_bridge_provider_call_by_operation
                .insert(operation_id.clone(), format!("historical-call:{ordinal}"));
            bounded.live_bridge_agent_identity_by_operation.insert(
                operation_id.clone(),
                crate::meerkat_machine::dsl::AgentIdentity("bounded-source".to_string()),
            );
            bounded.live_bridge_context_revision_by_operation.insert(
                operation_id.clone(),
                format!("sha256:historical-context:{ordinal}"),
            );
            bounded.live_bridge_request_digest_by_operation.insert(
                operation_id.clone(),
                format!("sha256:historical-request:{ordinal}"),
            );
            bounded.live_bridge_phase_by_operation.insert(
                operation_id.clone(),
                crate::meerkat_machine::dsl::LiveBridgeOperationPhase::ExecutionTerminal,
            );
            bounded.live_bridge_execution_terminal_by_operation.insert(
                operation_id.clone(),
                crate::meerkat_machine::dsl::MeerkatExecutionTerminal::Cancelled,
            );
            bounded.live_bridge_cancellation_reason_by_operation.insert(
                operation_id,
                crate::meerkat_machine::dsl::LiveBridgeCancellationReason::ChannelClose,
            );
            bounded
                .live_revoked_execution_channels
                .insert(historical_channel.clone());
            bounded.live_execution_phase_by_channel.insert(
                historical_channel,
                crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Revoked,
            );
        }
        let bounded_authority =
            crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(bounded)
                .expect("128-operation generated state remains valid");
        machine
            .restore_session_dsl_state(&session_id, bounded_authority.snapshot())
            .await;
        let before = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read exact bounded state");
        crate::live_execution::LiveBridgeRecoveryImage::capture(&before)
            .expect("128 operations remain persistable");

        let next_operation = meerkat_core::OperationId::new();
        let refusal = machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AdmitLiveBridgeOperation {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                    runtime_id,
                    fence_token,
                    generation,
                    interaction_id: interaction_id.to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        &next_operation,
                    ),
                    provider_turn_ref,
                    provider_delegation_ref: "capacity-delegation".to_string(),
                    provider_call_ref: "capacity-call".to_string(),
                    agent_identity: crate::meerkat_machine::dsl::AgentIdentity(
                        "bounded-source".to_string(),
                    ),
                    canonical_context_revision: "sha256:capacity-context".to_string(),
                    request_digest: "sha256:capacity-request".to_string(),
                    structural_lineage_proven: true,
                    original_work: String::new(),
                },
                "test:AdmitLiveBridgeOperationBeyondCapacity",
            )
            .await
            .expect_err("129th operation must be refused before mutation or effect");
        assert!(refusal.contains("guard rejected"));
        let after = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read state after bounded refusal");
        assert_eq!(
            after, before,
            "bounded refusal must not mutate generated truth"
        );
    }

    #[test]
    fn live_bridge_generated_retirement_supports_more_than_128_sequential_operations() {
        let initial = crate::meerkat_machine::dsl::MeerkatMachineState {
            lifecycle_phase: crate::meerkat_machine::dsl::MeerkatPhase::Idle,
            ..Default::default()
        };
        let mut authority =
            crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(initial)
                .expect("recover empty generated bridge authority");
        for ordinal in 0..=crate::live_execution::MAX_DURABLE_LIVE_BRIDGE_OPERATIONS {
            let operation_id = crate::meerkat_machine::dsl::OperationId(format!(
                "00000000-0000-0000-0002-{ordinal:012}"
            ));
            let authority_id = format!("settled-effect:{ordinal}");
            let mut state = authority.state().clone();
            state
                .live_bridge_channel_by_operation
                .insert(operation_id.clone(), format!("retired-channel:{ordinal}"));
            state.live_bridge_interaction_by_operation.insert(
                operation_id.clone(),
                format!("retired-interaction:{ordinal}"),
            );
            state
                .live_bridge_provider_turn_by_operation
                .insert(operation_id.clone(), format!("retired-turn:{ordinal}"));
            state.live_bridge_provider_delegation_by_operation.insert(
                operation_id.clone(),
                format!("retired-delegation:{ordinal}"),
            );
            state
                .live_bridge_provider_call_by_operation
                .insert(operation_id.clone(), format!("retired-call:{ordinal}"));
            state.live_bridge_agent_identity_by_operation.insert(
                operation_id.clone(),
                crate::meerkat_machine::dsl::AgentIdentity("retired-source".to_string()),
            );
            state.live_bridge_context_revision_by_operation.insert(
                operation_id.clone(),
                format!("sha256:retired-context:{ordinal}"),
            );
            state.live_bridge_request_digest_by_operation.insert(
                operation_id.clone(),
                format!("sha256:retired-request:{ordinal}"),
            );
            state.live_bridge_phase_by_operation.insert(
                operation_id.clone(),
                crate::meerkat_machine::dsl::LiveBridgeOperationPhase::ExecutionTerminal,
            );
            state.live_bridge_execution_terminal_by_operation.insert(
                operation_id.clone(),
                crate::meerkat_machine::dsl::MeerkatExecutionTerminal::Cancelled,
            );
            state.live_bridge_cancellation_reason_by_operation.insert(
                operation_id.clone(),
                crate::meerkat_machine::dsl::LiveBridgeCancellationReason::ChannelClose,
            );
            state
                .live_bridge_effect_operation_by_authority
                .insert(authority_id.clone(), operation_id.clone());
            state.live_bridge_effect_kind_by_authority.insert(
                authority_id.clone(),
                crate::meerkat_machine::dsl::LiveBridgeEffectKind::ToolDispatch,
            );
            state
                .live_bridge_consumed_effect_authorities
                .insert(authority_id.clone());
            state.live_bridge_effect_outcome_by_authority.insert(
                authority_id,
                crate::meerkat_machine::dsl::LiveBridgeEffectOutcome::Committed,
            );
            authority =
                crate::meerkat_machine::dsl::MeerkatMachineAuthority::recover_from_state(state)
                    .expect("recover one fully settled generated bridge operation");

            let transition = crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                &mut authority,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RetireSettledLiveBridgeOperation {
                    operation_id: operation_id.clone(),
                },
            )
            .expect("generated authority retires one fully settled bridge operation");
            assert!(transition.effects().iter().any(|effect| matches!(
                effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveBridgeOperationRetirementResolved {
                    operation_id: effect_operation_id,
                    retired_now: true,
                } if effect_operation_id == &operation_id
            )));
            let compacted = authority.state();
            assert!(compacted.live_bridge_channel_by_operation.is_empty());
            assert!(
                compacted
                    .live_bridge_effect_operation_by_authority
                    .is_empty()
            );
            assert!(compacted.live_bridge_effect_kind_by_authority.is_empty());
            assert!(compacted.live_bridge_consumed_effect_authorities.is_empty());
            assert!(
                compacted
                    .live_bridge_in_flight_effect_authorities
                    .is_empty()
            );
            assert!(compacted.live_bridge_effect_outcome_by_authority.is_empty());
        }
    }

    fn insert_test_assistant_output_handle(
        machine: &crate::MeerkatMachine,
        binding: crate::live_execution::LiveDelegationRuntimeBinding,
        assistant_turn_ref: &str,
        output_id: &str,
    ) {
        let handle = LiveAssistantOutputHandle {
            binding: binding.clone(),
            interaction_id: meerkat_core::InteractionId::new(),
            origin: crate::meerkat_machine::dsl::LiveAssistantTurnOrigin::ForegroundCorrelated,
            assistant_turn_ref: assistant_turn_ref.to_string(),
            playback_segment: 0,
            output_id: output_id.to_string(),
            target: Arc::new(std::sync::Mutex::new(Some((
                "response".to_string(),
                "item".to_string(),
                0,
            )))),
            terminal_reserved: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            terminal_consumed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        machine
            .shared
            .live_assistant_output_by_turn
            .lock()
            .expect("assistant output turn registry lock")
            .insert(
                (
                    binding.session_id().clone(),
                    binding.channel_id().clone(),
                    assistant_turn_ref.to_string(),
                ),
                handle.clone(),
            );
        machine
            .shared
            .live_assistant_output_by_id
            .lock()
            .expect("assistant output id registry lock")
            .insert(output_id.to_string(), handle);
    }

    #[tokio::test]
    async fn assistant_output_reservation_requires_current_binding_and_retirement_removes_lookup() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let current = machine
            .live_delegation_runtime_binding(&session_id, &channel_id)
            .await
            .expect("read exact current execution binding");
        insert_test_assistant_output_handle(
            &machine,
            current.clone(),
            "assistant-current",
            "output-current",
        );

        let reservation = machine
            .reserve_live_assistant_output_handle(&session_id, &channel_id, "output-current")
            .await
            .expect("exact current output reserves under lifecycle lease");
        drop(reservation);
        machine
            .reserve_live_assistant_output_handle(&session_id, &channel_id, "output-current")
            .await
            .expect("dropped pre-acceptance reservation releases exact custody")
            .release();

        let stale = crate::live_execution::LiveDelegationRuntimeBinding::new(
            session_id.clone(),
            channel_id.clone(),
            current.runtime_id().clone(),
            current.fence_token().saturating_add(1),
            current.generation(),
        );
        insert_test_assistant_output_handle(&machine, stale, "assistant-stale", "output-stale");
        assert!(
            machine
                .reserve_live_assistant_output_handle(&session_id, &channel_id, "output-stale")
                .await
                .is_err(),
            "a stale replacement incarnation cannot reserve terminal authority"
        );

        machine.retire_live_assistant_output_handles(&session_id, &channel_id);
        assert!(
            machine
                .live_assistant_output_handle("output-current")
                .is_none()
        );
        assert!(
            machine
                .live_assistant_output_handle("output-stale")
                .is_none()
        );
    }

    /// #1821: a deferred close settlement holds a closed channel's outputs
    /// while it replays rows that need them. A retirement requested meanwhile
    /// waits for the last hold, then runs; nothing becomes reservable.
    #[tokio::test]
    async fn a_retirement_requested_under_a_hold_runs_when_the_last_hold_ends() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let current = machine
            .live_delegation_runtime_binding(&session_id, &channel_id)
            .await
            .expect("read exact current execution binding");
        insert_test_assistant_output_handle(&machine, current, "assistant-held", "output-held");

        let first = machine.hold_live_assistant_output_handles(&session_id, &channel_id);
        let second = machine.hold_live_assistant_output_handles(&session_id, &channel_id);
        machine.retire_live_assistant_output_handles(&session_id, &channel_id);
        assert!(
            machine
                .live_assistant_output_handle_for_turn(&session_id, &channel_id, "assistant-held")
                .is_some(),
            "a held channel keeps its outputs addressable"
        );
        drop(first);
        assert!(
            machine
                .live_assistant_output_handle("output-held")
                .is_some(),
            "the retirement waits for the last hold"
        );
        drop(second);
        assert!(
            machine
                .live_assistant_output_handle("output-held")
                .is_none(),
            "the last hold runs the retirement requested under it"
        );
        assert!(
            machine
                .live_assistant_output_handle_for_turn(&session_id, &channel_id, "assistant-held")
                .is_none()
        );

        // A hold that ends with no retirement requested leaves the outputs.
        insert_test_assistant_output_handle(
            &machine,
            machine
                .live_delegation_runtime_binding(&session_id, &channel_id)
                .await
                .expect("read exact current execution binding"),
            "assistant-kept",
            "output-kept",
        );
        drop(machine.hold_live_assistant_output_handles(&session_id, &channel_id));
        assert!(
            machine
                .live_assistant_output_handle("output-kept")
                .is_some()
        );
    }

    #[tokio::test]
    async fn exact_publication_custody_holds_lifecycle_and_stale_binding_is_rejected() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let current = machine
            .live_delegation_runtime_binding(&session_id, &channel_id)
            .await
            .expect("read exact current execution binding");
        let provider_binding = meerkat_live::ProviderWebrtcBinding::new(
            channel_id.clone(),
            session_id.clone(),
            meerkat_live::LiveRuntimeBindingGeneration::new(current.generation()),
            meerkat_live::LiveRuntimeBindingFence::new(current.fence_token()),
        );
        let admission = machine
            .acquire_live_binding_publication_custody(&provider_binding)
            .await
            .expect("current publication binding is classified");
        assert!(matches!(
            admission,
            LiveBindingPublicationAdmission::Current(_)
        ));
        let LiveBindingPublicationAdmission::Current(custody) = admission else {
            return;
        };
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(20),
                machine.acquire_live_open_lifecycle_lease(&session_id),
            )
            .await
            .is_err(),
            "publication custody retains the lifecycle gate through write settlement"
        );
        drop(custody);
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            machine.acquire_live_open_lifecycle_lease(&session_id),
        )
        .await
        .expect("dropping publication custody releases lifecycle progress")
        .expect("lifecycle lease remains available");

        for stale in [
            meerkat_live::ProviderWebrtcBinding::new(
                channel_id.clone(),
                session_id.clone(),
                meerkat_live::LiveRuntimeBindingGeneration::new(
                    current.generation().saturating_add(1),
                ),
                meerkat_live::LiveRuntimeBindingFence::new(current.fence_token()),
            ),
            meerkat_live::ProviderWebrtcBinding::new(
                channel_id.clone(),
                session_id.clone(),
                meerkat_live::LiveRuntimeBindingGeneration::new(current.generation()),
                meerkat_live::LiveRuntimeBindingFence::new(current.fence_token().saturating_add(1)),
            ),
        ] {
            assert!(matches!(
                machine
                    .acquire_live_binding_publication_custody(&stale)
                    .await
                    .expect("stale publication binding is classified"),
                LiveBindingPublicationAdmission::Stale
            ));
        }
    }

    #[tokio::test]
    async fn ordinary_public_live_channel_makes_post_commit_mirror_a_no_op() {
        let machine = crate::MeerkatMachine::ephemeral();
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register session");
        let registered = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read registered runtime epoch");
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::PrepareBindings {
                    agent_runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId(
                        "runtime-ordinary-public-live".to_string(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(43),
                    generation: Some(crate::meerkat_machine::dsl::Generation(0)),
                    runtime_epoch_id: registered.active_runtime_epoch_id,
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                    residency_owner: crate::meerkat_machine::dsl::SessionResidencyOwner::Session,
                },
                "test:PrepareBindings",
            )
            .await
            .expect("prepare ordinary runtime binding");
        let channel_id = meerkat_live::LiveChannelId::new("ordinary-public-live");
        let identity = meerkat_core::SessionLlmIdentity {
            model: "ordinary-realtime-model".to_string(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        machine
            .resolve_live_open_admission(&session_id, &channel_id, &identity)
            .await
            .expect("ordinary public live admission");
        assert!(
            machine
                .has_live_context_projection_target(&session_id)
                .await,
            "the preflight follows active live-channel ownership"
        );

        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("ordinary parent text"),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("seal exact committed session boundary");

        let rows = machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &committed,
                "store-issued-commit-authority",
            )
            .await
            .expect("ordinary public channel must not make canonical commit fail");
        assert_eq!(rows, 0);

        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read generated session state");
        assert_eq!(
            live_context_execution_binding_is_complete(&state, channel_id.as_str()),
            Ok(false),
            "ordinary public realtime channels have no experimental outbox binding"
        );
        assert!(state.live_context_queued_session_by_append.is_empty());
        assert!(
            machine
                .shared
                .live_context_queued_rows
                .lock()
                .expect("queued rows lock")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn prebind_commit_retains_only_the_suffix_after_staged_seed_k() {
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 1).await;
        let host = Arc::new(RecordingMirrorHost::default());
        machine.set_live_context_mirror_host(host.clone());

        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("seed acknowledged during answer"),
        ));
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("committed while answer was pending"),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("seal exact pre-bind committed boundary");

        let rows = machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &committed,
                "pre-bind-current-store-authority",
            )
            .await
            .expect("staged experimental channel retains the suffix after K");
        assert_eq!(rows, 1);
        assert!(
            host.appends.lock().expect("append record lock").is_empty(),
            "pre-bind custody never sends before provider seed acknowledgement"
        );
        {
            let queued = machine
                .shared
                .live_context_queued_rows
                .lock()
                .expect("queued rows lock");
            assert_eq!(queued.len(), 1);
            assert!(queued.contains_key(&(session_id.clone(), 2)));
        }

        bind_experimental_live_machine(&machine, &session_id, &channel_id, 1).await;
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("answer-ready drain sends the retained suffix");
        assert_eq!(host.appends.lock().expect("append record lock").len(), 1);

        let caught_up = machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &committed,
                "answer-ready-current-store-authority",
            )
            .await
            .expect("defensive store catch-up does not duplicate retained rows");
        assert_eq!(caught_up, 0);
        assert_eq!(
            host.appends.lock().expect("append record lock").len(),
            1,
            "the exact canonical suffix reaches the provider once"
        );
    }

    #[tokio::test]
    async fn overlapping_live_and_delayed_parent_commits_do_not_reauthorize_pending_context() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let machine = Arc::new(machine);
        let barrier = Arc::new(MirrorAppendBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let host = Arc::new(RecordingMirrorHost {
            first_append_barrier: Some(Arc::clone(&barrier)),
            ..Default::default()
        });
        machine.set_live_context_mirror_host(host.clone());
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("delayed background peer result"),
        ));
        let committed = meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(
            Arc::new(session.clone()),
        )
        .expect("seal parent boundary");
        let sending_machine = Arc::clone(&machine);
        let sending_session = session_id.clone();
        let sending = tokio::spawn(async move {
            sending_machine
                .enqueue_committed_parent_session_boundary(
                    &sending_session,
                    &committed,
                    "parent-commit-before-delivery",
                )
                .await
        });
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            barrier.entered.notified(),
        )
        .await
        .expect("first append is authorized and awaiting provider acknowledgement");
        assert!(
            sending.is_finished(),
            "canonical commit must not await provider ACK"
        );

        session.append_realtime_transcript_event_for_channel(
            meerkat_core::RealtimeTranscriptEvent::UserTranscriptFinal {
                item_id: "voice-overlap".to_string(),
                previous_item_id: None,
                content_index: 0,
                text: "voice row already present in provider".to_string(),
            },
            channel_id.clone(),
        );
        let voice = meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(
            session.clone(),
        ))
        .expect("seal concurrent voice boundary");
        machine
            .enqueue_committed_live_transcript_boundary(
                &session_id,
                &voice,
                "voice-commit-during-pending-append",
            )
            .await
            .expect("concurrent committed voice projection must defer, not fail its guard");

        let observing_machine = Arc::clone(&machine);
        let observing_session = session_id.clone();
        let observer = tokio::spawn(async move {
            observing_machine
                .drain_live_context_outbox(&observing_session)
                .await
        });
        tokio::task::yield_now().await;
        observer.abort();
        assert!(
            observer
                .await
                .expect_err("cancel drain observer only")
                .is_cancelled()
        );
        barrier.release.add_permits(1);
        sending
            .await
            .expect("sending task")
            .expect("original append completes");
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("drain deferred voice coverage");
        assert_eq!(host.appends.lock().expect("appends").len(), 1);
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_cursor_by_channel
                .get(channel_id.as_str()),
            Some(&2)
        );

        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text(
                "later asynchronous background update after initial work",
            ),
        ));
        let later =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("seal later boundary");
        machine
            .enqueue_committed_parent_session_boundary(&session_id, &later, "later-peer-commit")
            .await
            .expect("later background update remains deliverable");
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("drain delayed context");
        assert_eq!(host.appends.lock().expect("appends").len(), 2);
        assert_eq!(
            machine
                .session_dsl_state(&session_id)
                .await
                .expect("state")
                .live_context_cursor_by_channel
                .get(channel_id.as_str()),
            Some(&3)
        );
    }

    #[tokio::test]
    async fn context_append_authorization_defers_at_a_new_provider_turn_without_reminting() {
        assert_context_append_authorization_defers_without_reminting(false).await;
    }

    #[tokio::test]
    async fn bootstrap_readiness_ignores_deferred_replay_and_wakes_on_provider_progress() {
        assert_context_append_authorization_defers_without_reminting(true).await;
    }

    async fn assert_context_append_authorization_defers_without_reminting(concurrent: bool) {
        use crate::live_execution::LiveContextAppendAdmission;
        let (machine, session_id, channel_id, lease) = if concurrent {
            let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
            stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
            let lease = machine
                .begin_live_context_preparation(&session_id, &channel_id, 0)
                .await
                .expect("reserve");
            machine
                .mark_live_context_preparation_generating(&lease)
                .await
                .expect("generate");
            bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
            user_turn_completes_on(&machine, &session_id, &channel_id).await;
            let append = machine
                .authorize_live_context_bootstrap_append(&lease, "empty source summary")
                .await
                .expect("authorize");
            machine
                .record_live_context_bootstrap_ack_cut(&append)
                .await
                .expect("ACK cut");
            machine
                .resolve_live_context_bootstrap_append(
                    &append,
                    meerkat_core::LiveAppendDeliveryOutcome::Acknowledged,
                )
                .await
                .expect("acknowledge");
            (machine, session_id, channel_id, Some(lease))
        } else {
            let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
            (machine, session_id, channel_id, None)
        };
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("typed background update"),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("seal canonical background update");
        machine
            .enqueue_committed_parent_session_boundary(&session_id, &committed, "store-commit")
            .await
            .expect("enqueue without provider host");
        let queued = machine
            .shared
            .live_context_queued_rows
            .lock()
            .expect("queued")
            .get(&(session_id.clone(), 1))
            .expect("exact row")
            .clone();
        let binding = queued.binding();
        let provider_binding = meerkat_live::ProviderWebrtcBinding::new(
            channel_id.clone(),
            session_id.clone(),
            meerkat_live::LiveRuntimeBindingGeneration::new(binding.generation()),
            meerkat_live::LiveRuntimeBindingFence::new(binding.fence_token()),
        );
        let turn = meerkat_live::LiveSidebandTurnRef::__from_provider_observation(
            &channel_id,
            "new-user-turn".into(),
            "private-user-turn".into(),
        )
        .expect("turn");
        machine
            .observe_live_provider_turn_started(&meerkat_live::LiveSidebandObservation::new(
                provider_binding.clone(),
                meerkat_live::LiveSidebandObservationKind::TurnStarted {
                    turn: turn.clone(),
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("new provider turn wins after row selection");
        let mut readiness_changed = lease
            .as_ref()
            .map(|lease| Box::pin(lease.cancellation.changed.notified()));
        assert!(matches!(
            machine
                .authorize_queued_live_context_append(&queued)
                .await
                .expect("typed deferral"),
            LiveContextAppendAdmission::Deferred
        ));
        if let Some(changed) = readiness_changed.as_mut() {
            assert!(
                futures::poll!(changed).is_pending(),
                "no-op deferral must not self-wake the barrier"
            );
        }
        machine
            .observe_live_provider_turn_finished(&meerkat_live::LiveSidebandObservation::new(
                provider_binding,
                meerkat_live::LiveSidebandObservationKind::TurnFinished {
                    turn,
                    role: meerkat_live::LiveSidebandTurnRole::User,
                    transcript: "new spoken input".into(),
                },
            ))
            .await
            .expect("finish exact provider turn");
        if let Some(changed) = readiness_changed.as_mut() {
            assert!(
                futures::poll!(changed).is_ready(),
                "actual provider progress wakes the barrier"
            );
        }
        let LiveContextAppendAdmission::Authorized(authority) = machine
            .authorize_queued_live_context_append(&queued)
            .await
            .expect("authorized after finish")
        else {
            panic!("safe boundary must authorize exact queue head")
        };
        assert!(matches!(
            machine
                .authorize_queued_live_context_append(&queued)
                .await
                .expect("pending replay"),
            LiveContextAppendAdmission::Deferred
        ));
        machine
            .resolve_live_context_append(
                binding.runtime_id(),
                binding.fence_token(),
                binding.generation(),
                &authority,
                meerkat_core::LiveAppendDeliveryOutcome::Acknowledged,
            )
            .await
            .expect("delivery receipt");
        assert!(matches!(
            machine
                .authorize_queued_live_context_append(&queued)
                .await
                .expect("delivered replay"),
            LiveContextAppendAdmission::AlreadyCovered
        ));
        // A different channel cannot use the delivered-append set as authority.
        let conflict = crate::live_execution::LiveContextQueuedRow::from_generated_effect(
            &crate::live_execution::LiveDelegationRuntimeBinding::new(
                session_id.clone(),
                meerkat_core::LiveChannelId::new("wrong-channel"),
                binding.runtime_id().clone(),
                binding.fence_token(),
                binding.generation(),
            ),
            queued.append_id(),
            queued.row().clone(),
            &crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveContextRowQueued {
                session_id: session_id.to_string(),
                channel_id: "wrong-channel".into(),
                append_id: queued.append_id().into(),
                canonical_cursor: 1,
                disposition:
                    crate::meerkat_machine::dsl::LiveContextRowDisposition::MirrorParentText,
            },
        )
        .expect("test emitted exact foreign binding")
        .expect("foreign row");
        assert!(
            machine
                .authorize_queued_live_context_append(&conflict)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn committed_runtime_notification_failure_remains_observable_until_successful_retry() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let host = Arc::new(RecordingMirrorHost::default());
        machine.set_live_context_mirror_host(host.clone());
        machine.notify_committed_live_context(&session_id);
        assert!(
            machine
                .drain_live_context_outbox(&session_id)
                .await
                .is_err()
        );
        assert!(matches!(
            machine
                .quiesce_live_context_outbox_for_channel(&session_id, &channel_id)
                .await,
            crate::live_context_mirror::LiveContextDrainCompletion::Failed(_)
        ));
        assert!(
            machine
                .drain_live_context_outbox(&session_id)
                .await
                .is_err(),
            "close observation must not consume the failed source-read outcome"
        );
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("retained canonical fact"),
        ));
        *host.committed.lock().expect("committed") = Some((
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("canonical body"),
            "retry-store-authority".to_string(),
        ));
        machine.notify_committed_live_context(&session_id);
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("explicit notification retries exact canonical scan");
        assert_eq!(host.appends.lock().expect("appends").len(), 1);
    }

    #[tokio::test]
    async fn committed_runtime_notification_rebinds_owned_projection_after_close() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let machine = Arc::new(machine);
        let barrier = Arc::new(MirrorAppendBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("before close"),
        ));
        let first = meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(
            session.clone(),
        ))
        .expect("first committed body");
        let host = Arc::new(RecordingMirrorHost {
            committed: std::sync::Mutex::new(Some((first, "first-store-authority".to_string()))),
            first_read_barrier: Some(Arc::clone(&barrier)),
            ..Default::default()
        });
        machine.set_live_context_mirror_host(host.clone());
        machine.notify_committed_live_context(&session_id);
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            barrier.entered.notified(),
        )
        .await
        .expect("owned read starts");
        let observing_machine = Arc::clone(&machine);
        let observing_session = session_id.clone();
        let observer = tokio::spawn(async move {
            observing_machine
                .drain_live_context_outbox(&observing_session)
                .await
        });
        tokio::task::yield_now().await;
        observer.abort();
        assert!(
            observer
                .await
                .expect_err("observer cancelled")
                .is_cancelled()
        );
        assert!(matches!(
            tokio::time::timeout(
                std::time::Duration::from_secs(1),
                machine.quiesce_live_context_outbox_for_channel(&session_id, &channel_id),
            )
            .await
            .expect("close must not join a source read held behind unrelated background work"),
            crate::live_context_mirror::LiveContextDrainCompletion::Succeeded
        ));
        machine
            .apply_session_dsl_input(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveCloseClosed {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                    close_observation_sequence: 1,
                },
                "test:RecordLiveCloseClosed",
            )
            .await
            .expect("generated fixture close");
        let replacement = meerkat_core::LiveChannelId::new("replacement-after-owned-read");
        machine
            .resolve_live_open_admission(
                &session_id,
                &replacement,
                &meerkat_core::SessionLlmIdentity {
                    model: "context-fixture-model".to_string(),
                    provider: meerkat_core::Provider::OpenAI,
                    self_hosted_server_id: None,
                    provider_params: None,
                    auth_binding: None,
                },
            )
            .await
            .expect("fresh channel");
        stage_experimental_live_machine(&machine, &session_id, &replacement, 1).await;
        bind_experimental_live_machine(&machine, &session_id, &replacement, 1).await;
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("after reopen"),
        ));
        *host.committed.lock().expect("committed") = Some((
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("later committed body"),
            "later-store-authority".to_string(),
        ));
        barrier.release.add_permits(1);
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            machine.drain_live_context_outbox(&session_id),
        )
        .await
        .expect("owned read and delivery complete")
        .expect("current context delivery");
        let appends = host.appends.lock().expect("appends");
        assert_eq!(appends.len(), 1);
        assert_eq!(appends[0].0, replacement.to_string());
        assert!(appends[0].1.contains("after reopen"));
        assert!(!appends[0].1.contains("before close"));
    }

    #[tokio::test]
    async fn mixed_parent_and_live_suffixes_preserve_origin_in_both_arrival_orders() {
        for live_first in [false, true] {
            let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
            let host = Arc::new(RecordingMirrorHost::default());
            machine.set_live_context_mirror_host(host.clone());
            let mut session = meerkat_core::Session::with_id(session_id.clone());
            session.push(meerkat_core::Message::User(
                meerkat_core::UserMessage::text("typed parent prompt"),
            ));
            session.push(meerkat_core::Message::BlockAssistant(
                meerkat_core::types::BlockAssistantMessage::new(
                    vec![meerkat_core::AssistantBlock::Text {
                        text: "typed parent answer".to_string(),
                        meta: None,
                    }],
                    meerkat_core::StopReason::EndTurn,
                ),
            ));
            session.append_realtime_transcript_event_for_channel(
                meerkat_core::RealtimeTranscriptEvent::UserTranscriptFinal {
                    item_id: "mixed-voice-row".to_string(),
                    previous_item_id: None,
                    content_index: 0,
                    text: "already spoken user input".to_string(),
                },
                channel_id.clone(),
            );
            let committed = meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(
                Arc::new(session),
            )
            .expect("store-sealed mixed origin snapshot");
            for live in [live_first, !live_first] {
                if live {
                    machine
                        .enqueue_committed_live_transcript_boundary(
                            &session_id,
                            &committed,
                            "mixed-store-token",
                        )
                        .await
                        .expect("live handoff does not reclassify parent rows");
                } else {
                    machine
                        .enqueue_committed_parent_session_boundary(
                            &session_id,
                            &committed,
                            "mixed-store-token",
                        )
                        .await
                        .expect("deferred parent read does not echo live rows");
                }
            }
            machine
                .drain_live_context_outbox(&session_id)
                .await
                .expect("drain exact mixed suffix");
            {
                let appends = host.appends.lock().expect("appends");
                assert_eq!(appends.len(), 2);
                assert!(appends[0].1.contains("typed parent prompt"));
                assert!(appends[1].1.contains("typed parent answer"));
                assert!(
                    appends
                        .iter()
                        .all(|(_, text)| !text.contains("already spoken user input"))
                );
            }
            assert_eq!(
                machine
                    .session_dsl_state(&session_id)
                    .await
                    .expect("state")
                    .live_context_cursor_by_channel
                    .get(channel_id.as_str()),
                Some(&3)
            );
        }
    }

    #[tokio::test]
    async fn exact_parent_commit_reaches_only_the_active_bound_channel_once() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;

        let host = Arc::new(RecordingMirrorHost::default());
        machine.set_live_context_mirror_host(host.clone());
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("one exact external parent append"),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("seal exact committed session boundary");

        let rows = machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &committed,
                "exact-store-issued-commit-authority",
            )
            .await
            .expect("committed parent boundary mirrors");
        assert_eq!(rows, 1);

        let duplicate_rows = machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &committed,
                "exact-store-issued-commit-authority",
            )
            .await
            .expect("repeated exact committed boundary is idempotent");
        assert_eq!(
            duplicate_rows, 0,
            "the exact committed row is not re-enqueued"
        );
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("observe owned delivery completion");

        {
            let appends = host.appends.lock().expect("append record lock");
            assert_eq!(appends.len(), 1, "one commit produces one provider append");
            assert_eq!(appends[0].0, channel_id.to_string());
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&appends[0].1)
                    .expect("context payload is JSON"),
                serde_json::json!({
                    "role": "user",
                    "text": "one exact external parent append",
                })
            );
        }

        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read acknowledged cursor");
        assert_eq!(
            state
                .live_context_cursor_by_channel
                .get(channel_id.as_str()),
            Some(&1),
            "only provider acknowledgement advances exact canonical coverage"
        );
        assert!(
            machine
                .shared
                .live_context_queued_rows
                .lock()
                .expect("queued rows lock")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn answer_ready_catchup_starts_after_the_acknowledged_seed_cursor() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(1).await;
        let host = Arc::new(RecordingMirrorHost::default());
        machine.set_live_context_mirror_host(host.clone());

        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("already acknowledged seed"),
        ));
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("committed while answer was pending"),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("seal exact answer-ready committed boundary");

        let rows = machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &committed,
                "answer-ready-current-store-authority",
            )
            .await
            .expect("answer-ready catch-up mirrors only the suffix after seed K");
        assert_eq!(rows, 1);
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("observe catch-up delivery completion");

        {
            let appends = host.appends.lock().expect("append record lock");
            assert_eq!(appends.len(), 1, "the acknowledged seed is never replayed");
            assert_eq!(appends[0].0, channel_id.to_string());
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&appends[0].1)
                    .expect("context payload is JSON"),
                serde_json::json!({
                    "role": "user",
                    "text": "committed while answer was pending",
                })
            );
        }

        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("read acknowledged catch-up cursor");
        assert_eq!(
            state
                .live_context_cursor_by_channel
                .get(channel_id.as_str()),
            Some(&2),
            "provider acknowledgement advances from seed K to the exact suffix boundary"
        );
    }

    #[tokio::test]
    async fn close_interrupted_delivery_neither_retries_nor_opens_replacement() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let host = Arc::new(AmbiguousMirrorHost {
            interrupt_on_close: true,
            ..Default::default()
        });
        machine.set_live_context_mirror_host(host.clone());
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("append whose partial consumption is unknown"),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("seal canonical boundary");
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &committed,
                "close-interrupted-store-authority",
            )
            .await
            .expect("record interrupted delivery without automatic recovery");
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("drain does not retry");
        assert_eq!(host.appends.lock().expect("append records").len(), 1);
        assert!(host.recoveries.lock().expect("recovery records").is_empty());
        let state = machine
            .session_dsl_state(&session_id)
            .await
            .expect("generated state");
        assert_eq!(
            state
                .live_context_cursor_by_channel
                .get(channel_id.as_str()),
            Some(&0)
        );
        assert!(
            state
                .live_context_recovery_replacement_by_channel
                .is_empty()
        );
    }

    /// What a row holds once an append that was in flight has been answered
    /// ambiguous and the close's quiesce step has joined the delivery.
    struct AmbiguousAppendInFlight {
        machine: crate::MeerkatMachine,
        host: Arc<AmbiguousMirrorHost>,
        session_id: SessionId,
        channel_id: meerkat_live::LiveChannelId,
        binding: crate::live_execution::LiveDelegationRuntimeBinding,
        completion: crate::live_context_mirror::LiveContextDrainCompletion,
    }

    /// One row's append is held in flight and then answered ambiguous.
    /// `summary_failed` takes the order of a history summary that failed
    /// during the call: the reserved prefix is forgone and the row committed
    /// during the call is appended at once. Otherwise the row is an ordinary
    /// append on a channel that never had a summary. With `close_begins` the
    /// channel's close custody is revoked while the append is in flight, as
    /// the first step of an explicit close does. `recovery_fails` is the
    /// host's answer to a replacement it is asked to realize.
    async fn ambiguous_append_in_flight(
        summary_failed: bool,
        close_begins: bool,
        recovery_fails: bool,
    ) -> AmbiguousAppendInFlight {
        let barrier = Arc::new(MirrorAppendBarrier {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let host = Arc::new(AmbiguousMirrorHost {
            append_barrier: Some(Arc::clone(&barrier)),
            ..Default::default()
        });
        host.fail_recovery
            .store(recovery_fails, std::sync::atomic::Ordering::SeqCst);
        let (machine, session_id, channel_id) = prepared_experimental_live_machine().await;
        stage_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
        if summary_failed {
            let lease = machine
                .begin_live_context_preparation(&session_id, &channel_id, 1)
                .await
                .expect("reserve");
            machine
                .mark_live_context_preparation_generating(&lease)
                .await
                .expect("generate");
            machine.set_live_context_mirror_host(host.clone());
            bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
            user_turn_completes_on(&machine, &session_id, &channel_id).await;
            commit_one_typed_row_after_the_reserved_prefix(
                &machine,
                &session_id,
                "typed during the call",
            )
            .await;
            assert!(
                host.appends.lock().expect("append records").is_empty(),
                "nothing is appended while the summary is being generated"
            );
            machine
                .fail_live_context_preparation(
                    &lease,
                    crate::live_execution::LiveContextPreparationFailure::Generation,
                )
                .await
                .expect("the generation failure is recorded");
        } else {
            machine.set_live_context_mirror_host(host.clone());
            bind_experimental_live_machine(&machine, &session_id, &channel_id, 0).await;
            machine
                .enqueue_committed_parent_session_boundary(
                    &session_id,
                    &user_rows_commit(&session_id, &["typed during the call"]),
                    "store-tail",
                )
                .await
                .expect("queue the row");
        }
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            barrier.entered.notified(),
        )
        .await
        .expect("the row's append is in flight");
        let binding = machine
            .live_delegation_runtime_binding(&session_id, &channel_id)
            .await
            .expect("the channel's binding");
        if close_begins {
            machine
                .revoke_bound_live_channel_close_custody(&session_id, &channel_id)
                .await
                .expect("the close revokes the channel's custody")
                .expect("an experimental channel holds close custody");
        }
        barrier.release.add_permits(1);
        let completion = machine
            .quiesce_live_context_outbox_for_channel(&session_id, &channel_id)
            .await;
        AmbiguousAppendInFlight {
            machine,
            host,
            session_id,
            channel_id,
            binding,
            completion,
        }
    }

    /// The append a close found in flight is spent and nothing more: no
    /// replacement is asked of the host, the delivery did not fail, and the
    /// close that follows leaves no recovery owed and no row behind.
    async fn assert_a_close_spends_an_ambiguous_append_without_a_replacement(
        case: AmbiguousAppendInFlight,
        context: &str,
    ) {
        let AmbiguousAppendInFlight {
            machine,
            host,
            session_id,
            channel_id,
            binding,
            completion,
        } = case;
        let append_id = {
            let appends = host.appends.lock().expect("append records");
            assert_eq!(appends.len(), 1, "{context}: the row is appended once");
            appends[0].append_id().to_string()
        };
        assert!(
            host.recoveries.lock().expect("recovery records").is_empty(),
            "{context}: the drain requests no replacement for a channel that is closing"
        );
        assert!(
            matches!(
                completion,
                crate::live_context_mirror::LiveContextDrainCompletion::Succeeded
            ),
            "{context}: the close joins a delivery that did not fail: {completion:?}"
        );
        machine
            .drain_live_context_outbox_for_channel(&session_id, &channel_id)
            .await
            .unwrap_or_else(|error| panic!("{context}: no failure is retained: {error}"));
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        assert!(
            state
                .live_context_recovery_replacement_by_channel
                .is_empty()
                && state.live_context_recovery_source_by_replacement.is_empty(),
            "{context}: no recovery is authorized"
        );
        assert!(
            state.live_context_ambiguous_no_retry.contains(&append_id),
            "{context}: the ambiguous append is spent"
        );
        assert!(
            !state
                .live_context_pending_append_by_channel
                .contains_key(channel_id.as_str()),
            "{context}: no append stays pending"
        );
        assert_eq!(
            host.appends.lock().expect("append records").len(),
            1,
            "{context}: the spent append is never sent again"
        );

        machine
            .__test_close_live_context_channel(&binding)
            .await
            .unwrap_or_else(|error| panic!("{context}: the close commits: {error}"));
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        assert_live_context_outbox_is_empty(&machine, &state, &session_id, context);
        assert!(
            state
                .live_context_recovery_replacement_by_channel
                .is_empty(),
            "{context}: the closed channel owes no replacement"
        );
        assert!(
            host.recoveries.lock().expect("recovery records").is_empty(),
            "{context}: no replacement was requested after the close"
        );
    }

    /// A history summary fails during the call, the row committed during the
    /// call is appended at once, and the caller hangs up while that append is
    /// in flight. No later row changes the seed cursor. The recording host
    /// would accept a recovery request, but the drain makes none.
    #[tokio::test]
    async fn an_ambiguous_append_in_flight_at_a_close_requests_no_replacement() {
        assert_a_close_spends_an_ambiguous_append_without_a_replacement(
            ambiguous_append_in_flight(true, true, false).await,
            "after a failed summary",
        )
        .await;
        assert_a_close_spends_an_ambiguous_append_without_a_replacement(
            ambiguous_append_in_flight(false, true, false).await,
            "on a channel without a summary",
        )
        .await;
    }

    /// Even when the recording host would refuse a recovery request, the
    /// close makes no such request and retains no delivery failure.
    #[tokio::test]
    async fn an_ambiguous_append_in_flight_at_a_close_retains_no_delivery_failure() {
        assert_a_close_spends_an_ambiguous_append_without_a_replacement(
            ambiguous_append_in_flight(true, true, true).await,
            "after a failed summary",
        )
        .await;
    }

    /// Control: without a close the same ambiguous append still authorizes
    /// exactly one replacement, seeded at the row the append carried.
    #[tokio::test]
    async fn an_ambiguous_append_on_a_channel_that_is_not_closing_still_requests_its_replacement() {
        for summary_failed in [true, false] {
            let case = ambiguous_append_in_flight(summary_failed, false, false).await;
            assert!(
                matches!(
                    case.completion,
                    crate::live_context_mirror::LiveContextDrainCompletion::Succeeded
                ),
                "summary failed {summary_failed}: {:?}",
                case.completion
            );
            let recoveries = case
                .host
                .recoveries
                .lock()
                .expect("recovery records")
                .clone();
            assert_eq!(recoveries.len(), 1, "summary failed {summary_failed}");
            assert_eq!(recoveries[0].0, case.channel_id.to_string());
            assert_ne!(recoveries[0].1, case.channel_id.to_string());
            let state = case
                .machine
                .session_dsl_state(&case.session_id)
                .await
                .expect("state");
            assert_eq!(
                state
                    .live_context_recovery_replacement_by_channel
                    .get(case.channel_id.as_str()),
                Some(&recoveries[0].1),
                "summary failed {summary_failed}: the replacement is the one authorized"
            );
        }
    }

    #[tokio::test]
    async fn ambiguous_delivery_is_never_retried_and_rejects_a_late_old_ack() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let host = Arc::new(AmbiguousMirrorHost::default());
        machine.set_live_context_mirror_host(host.clone());
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("ambiguous external parent append"),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("seal exact committed session boundary");

        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &committed,
                "ambiguous-store-issued-commit-authority",
            )
            .await
            .expect("ambiguity resolves into generated recovery authority");
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect("a later drain must not resend the ambiguous edge");

        let stale_authority = {
            let sent = host.appends.lock().expect("append record lock");
            assert_eq!(sent.len(), 1, "ambiguous delivery is never retried");
            sent[0].clone()
        };
        {
            let recoveries = host.recoveries.lock().expect("recovery record lock");
            assert_eq!(recoveries.len(), 1);
            assert_eq!(recoveries[0].0, channel_id.to_string());
            assert_ne!(recoveries[0].1, channel_id.to_string());
            assert_eq!(recoveries[0].2, 1);
        }

        let binding = machine
            .live_delegation_runtime_binding(&session_id, &channel_id)
            .await
            .expect("read exact old binding");
        assert!(
            machine
                .resolve_live_context_append(
                    binding.runtime_id(),
                    binding.fence_token(),
                    binding.generation(),
                    &stale_authority,
                    meerkat_core::LiveAppendDeliveryOutcome::Acknowledged,
                )
                .await
                .is_err(),
            "a late acknowledgement for the ambiguous old edge is stale"
        );
    }

    /// A recovery whose replacement could not be realized ends through the
    /// generated cancellation (#1349 follow-up 2b): it is never left live, so
    /// the source channel's close ends the outbox and a reopen starts with
    /// no live obligation and no carried row.
    #[tokio::test]
    async fn a_failed_recovery_realization_ends_its_obligation() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let host = Arc::new(AmbiguousMirrorHost::default());
        host.fail_recovery
            .store(true, std::sync::atomic::Ordering::SeqCst);
        machine.set_live_context_mirror_host(host.clone());
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &user_rows_commit(&session_id, &["Ambiguous row."]),
                "store-commit-1",
            )
            .await
            .expect("queue the row");
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect_err("the failed realization is still reported");
        let replacement = host.recoveries.lock().expect("recoveries")[0].1.clone();
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        assert!(
            state
                .live_cancelled_recovery_channels
                .contains(&replacement),
            "the unrealized recovery is cancelled"
        );
        assert!(
            !state
                .live_context_recovery_replacement_by_channel
                .values()
                .any(|other| !state.live_cancelled_recovery_channels.contains(other)),
            "no live recovery obligation remains"
        );

        // A row committed afterwards is not carried for the cancelled
        // replacement: the source's close ends the outbox.
        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &user_rows_commit(&session_id, &["Ambiguous row.", "Typed after the failure."]),
                "store-commit-2",
            )
            .await
            .expect("queue the later row");
        let binding = machine
            .live_delegation_runtime_binding(&session_id, &channel_id)
            .await
            .expect("source binding");
        machine
            .__test_close_live_context_channel(&binding)
            .await
            .expect("close the source channel");
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        assert_live_context_outbox_is_empty(
            &machine,
            &state,
            &session_id,
            "after the source closes",
        );

        // The reopen is a plain channel with no obligation to wait on.
        let reopened = meerkat_live::LiveChannelId::new("bound-experimental-live-reopened");
        machine
            .resolve_live_open_admission(
                &session_id,
                &reopened,
                &meerkat_core::SessionLlmIdentity {
                    model: "experimental-realtime-model".to_string(),
                    provider: meerkat_core::Provider::OpenAI,
                    self_hosted_server_id: None,
                    provider_params: None,
                    auth_binding: None,
                },
            )
            .await
            .expect("admit the reopen");
        stage_experimental_live_machine(&machine, &session_id, &reopened, 2).await;
        bind_experimental_live_machine(&machine, &session_id, &reopened, 2).await;
        let state = machine.session_dsl_state(&session_id).await.expect("state");
        assert_live_context_outbox_is_empty(
            &machine,
            &state,
            &session_id,
            "after the reopen binds",
        );
        assert_eq!(
            state
                .live_context_cursor_by_channel
                .get(&reopened.to_string())
                .copied(),
            Some(2)
        );
    }

    #[tokio::test]
    async fn ambiguity_recovery_io_failure_never_restores_retryable_append() {
        let (machine, session_id, channel_id) = bound_experimental_live_machine(0).await;
        let host = Arc::new(AmbiguousMirrorHost::default());
        host.fail_recovery
            .store(true, std::sync::atomic::Ordering::SeqCst);
        machine.set_live_context_mirror_host(host.clone());
        let mut session = meerkat_core::Session::with_id(session_id.clone());
        session.push(meerkat_core::Message::User(
            meerkat_core::UserMessage::text("ambiguous append with failed physical replacement"),
        ));
        let committed =
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(session))
                .expect("seal exact committed session boundary");

        machine
            .enqueue_committed_parent_session_boundary(
                &session_id,
                &committed,
                "ambiguous-failed-recovery-store-authority",
            )
            .await
            .expect("canonical enqueue succeeds independently of provider recovery");
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect_err("physical replacement failure remains a separately observed live error");

        assert!(
            machine
                .shared
                .live_context_queued_rows
                .lock()
                .expect("queued rows lock")
                .is_empty(),
            "generated ambiguity terminality permanently releases old append custody"
        );
        machine
            .drain_live_context_outbox(&session_id)
            .await
            .expect_err("a later observer still sees the retained recovery failure");
        assert!(
            matches!(
                machine
                    .quiesce_live_context_outbox_for_channel(&session_id, &channel_id)
                    .await,
                crate::live_context_mirror::LiveContextDrainCompletion::Failed(_)
            ),
            "quiescence is distinct from successful delivery"
        );
        machine
            .drain_live_context_outbox_for_channel(&session_id, &channel_id)
            .await
            .expect_err("quiescing never clears a delivery failure");
        assert_eq!(
            host.appends.lock().expect("append record lock").len(),
            1,
            "physical recovery failure never emits a duplicate provider append"
        );
        assert_eq!(
            host.recoveries.lock().expect("recovery record lock").len(),
            1,
            "replacement realization is attempted exactly once"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
type AcceptInputWithCompletionFuture<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = Result<
                    (AcceptOutcome, Option<crate::completion::CompletionHandle>),
                    RuntimeDriverError,
                >,
            > + Send
            + 'a,
    >,
>;

#[cfg(target_arch = "wasm32")]
type AcceptInputWithCompletionFuture<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = Result<
                    (AcceptOutcome, Option<crate::completion::CompletionHandle>),
                    RuntimeDriverError,
                >,
            > + 'a,
    >,
>;

#[cfg(not(target_arch = "wasm32"))]
type AcceptCommandEndFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = super::AcceptCommandEnd> + Send + 'a>>;

#[cfg(target_arch = "wasm32")]
type AcceptCommandEndFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = super::AcceptCommandEnd> + 'a>>;

#[cfg(feature = "live")]
fn dsl_live_channel_status_from_observation(
    status: &meerkat_core::live_adapter::LiveAdapterStatus,
) -> (
    crate::meerkat_machine::dsl::LiveChannelPublicStatus,
    Option<crate::meerkat_machine::dsl::LiveChannelDegradationReason>,
    Option<String>,
) {
    use crate::meerkat_machine::dsl::{
        LiveChannelDegradationReason as DslReason, LiveChannelPublicStatus as DslStatus,
    };
    use meerkat_core::live_adapter::LiveAdapterStatus;

    match status {
        LiveAdapterStatus::Idle => (DslStatus::Idle, None, None),
        LiveAdapterStatus::Opening => (DslStatus::Opening, None, None),
        LiveAdapterStatus::Ready => (DslStatus::Ready, None, None),
        LiveAdapterStatus::Closing => (DslStatus::Closing, None, None),
        LiveAdapterStatus::Closed => (DslStatus::Closed, None, None),
        LiveAdapterStatus::Degraded { reason } => {
            let (reason, detail) = dsl_live_channel_degradation_reason(reason);
            (DslStatus::Degraded, Some(reason), detail)
        }
        other => (
            DslStatus::Degraded,
            Some(DslReason::Unknown),
            Some(format!("{other:?}")),
        ),
    }
}

#[cfg(feature = "live")]
fn dsl_live_channel_degradation_reason(
    reason: &meerkat_core::live_adapter::LiveDegradationReason,
) -> (
    crate::meerkat_machine::dsl::LiveChannelDegradationReason,
    Option<String>,
) {
    use crate::meerkat_machine::dsl::LiveChannelDegradationReason as DslReason;
    use meerkat_core::live_adapter::LiveDegradationReason;

    match reason {
        LiveDegradationReason::RateLimited => (DslReason::RateLimited, None),
        LiveDegradationReason::ProviderThrottled => (DslReason::ProviderThrottled, None),
        LiveDegradationReason::NetworkUnstable => (DslReason::NetworkUnstable, None),
        LiveDegradationReason::Other { detail } => {
            (DslReason::Other, Some(detail.clone().into_owned()))
        }
        other => (DslReason::Unknown, Some(format!("{other:?}"))),
    }
}

#[cfg(feature = "live")]
fn dsl_live_command_kind(
    kind: meerkat_live::LiveCommandAcceptanceKind,
) -> crate::meerkat_machine::dsl::LiveCommandPublicKind {
    match kind {
        meerkat_live::LiveCommandAcceptanceKind::SendInput => {
            crate::meerkat_machine::dsl::LiveCommandPublicKind::SendInput
        }
        meerkat_live::LiveCommandAcceptanceKind::CommitInput => {
            crate::meerkat_machine::dsl::LiveCommandPublicKind::CommitInput
        }
        meerkat_live::LiveCommandAcceptanceKind::Interrupt => {
            crate::meerkat_machine::dsl::LiveCommandPublicKind::Interrupt
        }
        meerkat_live::LiveCommandAcceptanceKind::TruncateAssistantOutput => {
            crate::meerkat_machine::dsl::LiveCommandPublicKind::TruncateAssistantOutput
        }
        meerkat_live::LiveCommandAcceptanceKind::CompleteAssistantPlayback => {
            crate::meerkat_machine::dsl::LiveCommandPublicKind::CompleteAssistantPlayback
        }
    }
}

#[cfg(feature = "live")]
fn dsl_live_command_rejection_reason(
    error: &meerkat_live::LiveAdapterHostError,
) -> crate::meerkat_machine::dsl::LiveCommandRejectionReason {
    use crate::meerkat_machine::dsl::LiveCommandRejectionReason as DslReason;
    use meerkat_live::LiveAdapterHostError;

    match error {
        LiveAdapterHostError::ChannelNotFound(_) => DslReason::ChannelNotFound,
        LiveAdapterHostError::NoAdapter(_) => DslReason::NoAdapter,
        LiveAdapterHostError::ChannelNotReady(_, _) => DslReason::ChannelNotReady,
        LiveAdapterHostError::UnsupportedCommand(_) => DslReason::UnsupportedCommand,
        LiveAdapterHostError::AdapterError(_) => DslReason::AdapterError,
        _ => DslReason::InternalHostError,
    }
}

#[cfg(feature = "live")]
fn dsl_live_channel_request_rejection_reason(
    error: &meerkat_live::LiveAdapterHostError,
) -> crate::meerkat_machine::dsl::LiveChannelRequestRejectionReason {
    use crate::meerkat_machine::dsl::LiveChannelRequestRejectionReason as DslReason;
    use meerkat_live::LiveAdapterHostError;

    match error {
        LiveAdapterHostError::ChannelNotFound(_) => DslReason::ChannelNotFound,
        LiveAdapterHostError::NoAdapter(_) => DslReason::NoAdapter,
        _ => DslReason::InternalHostError,
    }
}

#[cfg(feature = "live")]
fn extract_live_websocket_token_admission(
    effects: &[crate::meerkat_machine::dsl::MeerkatMachineEffect],
    session_id: &str,
    channel_id: &str,
    token: &str,
    transition: &str,
) -> Result<LiveWebsocketTokenAdmissionAuthority, RuntimeDriverError> {
    effects
        .iter()
        .find_map(|effect| match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveWebsocketTokenAdmissionResolved {
                session_id: effect_session_id,
                channel_id: effect_channel_id,
                token: effect_token,
                admitted,
                rejection,
                public_error_class,
                sequence,
            } if effect_session_id == session_id
                && effect_channel_id == channel_id
                && effect_token == token =>
            {
                Some(LiveWebsocketTokenAdmissionAuthority {
                    admitted: *admitted,
                    rejection: *rejection,
                    public_error_class: *public_error_class,
                    sequence: *sequence,
                })
            }
            _ => None,
        })
        .ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "{transition} for channel '{channel_id}' emitted no LiveWebsocketTokenAdmissionResolved effect"
            ))
        })
}

/// Machine-generated authority for runtime cleanup after a completion waiter
/// resolves. The action is projected from a generated DSL effect; surfaces use
/// this wrapper instead of matching completion outcomes locally.
///
/// A surface matches [`Self::action`] exhaustively: the action says whether
/// the runtime is kept, retired, or retired as the runtime of an archived
/// session. There is no boolean form of that answer, so a surface cannot
/// retire a runtime without saying which cleanup it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeCompletionCleanupAuthority {
    pub action: crate::meerkat_machine::dsl::RuntimeCompletionCleanupAction,
    pub pre_admission_action: crate::meerkat_machine::dsl::RuntimeCompletionPreAdmissionAction,
    pub outcome: crate::meerkat_machine::dsl::RuntimeCompletionObservedOutcome,
    pub live_session: crate::meerkat_machine::dsl::RuntimeCompletionLiveSessionObservation,
    pub archived_by_authority: bool,
}

impl RuntimeCompletionCleanupAuthority {
    pub fn releases_pre_admission(self) -> bool {
        matches!(
            self.pre_admission_action,
            crate::meerkat_machine::dsl::RuntimeCompletionPreAdmissionAction::ReleasePreAdmission
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RuntimeCompletionCleanupEffect {
    action: crate::meerkat_machine::dsl::RuntimeCompletionCleanupAction,
    pre_admission_action: crate::meerkat_machine::dsl::RuntimeCompletionPreAdmissionAction,
}

fn runtime_completion_cleanup_effect_from_effects(
    session_id: &SessionId,
    effects: &[crate::meerkat_machine::dsl::MeerkatMachineEffect],
) -> Result<RuntimeCompletionCleanupEffect, RuntimeDriverError> {
    let expected_session_id = crate::meerkat_machine::dsl::SessionId::from_domain(session_id);
    effects
        .iter()
        .find_map(|effect| match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::RuntimeCompletionCleanupResolved {
                session_id: effect_session_id,
                action,
                pre_admission_action,
            } if effect_session_id == &expected_session_id => Some(RuntimeCompletionCleanupEffect {
                action: *action,
                pre_admission_action: *pre_admission_action,
            }),
            _ => None,
        })
        .ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "ResolveRuntimeCompletionCleanup for session '{session_id}' emitted no RuntimeCompletionCleanupResolved effect"
            ))
        })
}

/// Machine-generated authority for mechanical completion-waiter failures.
/// The generated effect owns both admission release and the public failure
/// class/reason; surfaces only map these closed values to transport envelopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeCompletionWaitFailureAuthority {
    pub failure: crate::meerkat_machine::dsl::RuntimeCompletionWaitFailureObservation,
    pub pre_admission_action: crate::meerkat_machine::dsl::RuntimeCompletionPreAdmissionAction,
    pub public_error_class:
        crate::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicErrorClass,
    pub public_reason: crate::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicReason,
    pub resumable: bool,
}

impl RuntimeCompletionWaitFailureAuthority {
    pub fn releases_pre_admission(self) -> bool {
        matches!(
            self.pre_admission_action,
            crate::meerkat_machine::dsl::RuntimeCompletionPreAdmissionAction::ReleasePreAdmission
        )
    }
}

fn runtime_completion_wait_failure_authority_from_effects(
    session_id: &SessionId,
    failure: crate::meerkat_machine::dsl::RuntimeCompletionWaitFailureObservation,
    effects: &[crate::meerkat_machine::dsl::MeerkatMachineEffect],
) -> Result<RuntimeCompletionWaitFailureAuthority, RuntimeDriverError> {
    let expected_session_id = crate::meerkat_machine::dsl::SessionId::from_domain(session_id);
    effects
        .iter()
        .find_map(|effect| match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::RuntimeCompletionWaitFailureResolved {
                session_id: effect_session_id,
                failure: effect_failure,
                pre_admission_action,
                public_error_class,
                public_reason,
                resumable,
            } if effect_session_id == &expected_session_id && *effect_failure == failure => {
                Some(RuntimeCompletionWaitFailureAuthority {
                    failure: *effect_failure,
                    pre_admission_action: *pre_admission_action,
                    public_error_class: *public_error_class,
                    public_reason: *public_reason,
                    resumable: *resumable,
                })
            }
            _ => None,
        })
        .ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "ResolveRuntimeCompletionWaitFailure for session '{session_id}' emitted no RuntimeCompletionWaitFailureResolved effect"
            ))
        })
}

impl MeerkatMachine {
    pub async fn resolve_runtime_completion_cleanup(
        &self,
        session_id: &SessionId,
        observation: crate::completion::CompletionCleanupObservation,
        archived_by_authority: bool,
        live_session: crate::meerkat_machine::dsl::RuntimeCompletionLiveSessionObservation,
    ) -> Result<RuntimeCompletionCleanupAuthority, RuntimeDriverError> {
        let observed_outcome = observation.observed_outcome();
        let input =
            crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveRuntimeCompletionCleanup {
                session_id: crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
                observation_session_id: crate::meerkat_machine::dsl::SessionId::from_domain(
                    observation.owner_session_id(),
                ),
                observation_agent_runtime_id: observation.owner_agent_runtime_id().cloned(),
                observation_fence_token: observation.owner_fence_token(),
                observation_runtime_generation: observation.owner_runtime_generation(),
                observation_runtime_epoch_id: observation.owner_runtime_epoch_id().cloned(),
                outcome: observed_outcome,
                archived_by_authority,
                live_session,
            };
        let effects = self
            .preview_session_dsl_input(session_id, input, "ResolveRuntimeCompletionCleanup")
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        let cleanup_effect = runtime_completion_cleanup_effect_from_effects(session_id, &effects)?;
        Ok(RuntimeCompletionCleanupAuthority {
            action: cleanup_effect.action,
            pre_admission_action: cleanup_effect.pre_admission_action,
            outcome: observed_outcome,
            live_session,
            archived_by_authority,
        })
    }

    pub async fn resolve_runtime_completion_wait_failure(
        &self,
        session_id: &SessionId,
        error: &crate::completion::CompletionWaitError,
    ) -> Result<RuntimeCompletionWaitFailureAuthority, RuntimeDriverError> {
        // A refused result disclosure is not a waiter failure: the input
        // completed and its cleanup ran. Surfaces report it themselves.
        let Some(failure) = error.wait_failure_observation() else {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "a refused result disclosure is not a completion waiter failure"
                    .to_string(),
            });
        };
        let input =
            crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveRuntimeCompletionWaitFailure {
                session_id: crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
                failure,
            };
        let effects = match self.session_dsl_authority(session_id).await {
            Ok(authority) => Self::preview_dsl_input_on_shared_authority(
                &authority,
                input,
                "ResolveRuntimeCompletionWaitFailure",
            ),
            // A graceful stop answers a kept input's waiter while the session
            // unregisters, so the session may be gone by the time its surface
            // asks. The generated arm for that failure reads no session state
            // and answers on a fresh authority; every session-scoped arm
            // refuses there, and the refusal stays the missing session's.
            Err(missing) => Self::preview_dsl_input_on_authority(
                crate::meerkat_machine::dsl::MeerkatMachineAuthority::new(),
                input,
                "ResolveRuntimeCompletionWaitFailure",
            )
            .map_err(|_| missing),
        }
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        runtime_completion_wait_failure_authority_from_effects(session_id, failure, &effects)
    }

    /// Project the exact generated binding used for every live delegation input.
    pub async fn live_delegation_runtime_binding(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) -> Result<crate::live_execution::LiveDelegationRuntimeBinding, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let channel = channel_id.to_string();
        if state.live_channel_session_by_channel.get(&channel) != Some(&session_id.to_string()) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation channel is not bound to the requested session".to_string(),
            });
        }
        let runtime_id = state
            .live_execution_runtime_id_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live delegation channel has no generated runtime binding".to_string(),
            })?;
        let fence = state
            .live_execution_fence_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live delegation channel has no generated fence binding".to_string(),
            })?;
        let generation = state
            .live_execution_generation_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live delegation channel has no generated generation binding".to_string(),
            })?;
        Ok(crate::live_execution::LiveDelegationRuntimeBinding::new(
            session_id.clone(),
            channel_id.clone(),
            crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
            fence.0,
            generation.0,
        ))
    }

    /// Acquire writer-settlement custody for one exact provider binding.
    ///
    /// The session lifecycle lease is acquired before generated binding
    /// validation and remains embedded in the returned opaque custody. A
    /// close or replacement therefore cannot cross the caller's write and
    /// flush boundary. Stale copied binding atoms yield `Stale` without any
    /// machine mutation.
    #[cfg(feature = "live")]
    pub async fn acquire_live_binding_publication_custody(
        &self,
        binding: &meerkat_live::ProviderWebrtcBinding,
    ) -> Result<LiveBindingPublicationAdmission, RuntimeDriverError> {
        let lifecycle_lease = self
            .acquire_live_open_lifecycle_lease(binding.session_id())
            .await?;
        let current = self
            .live_delegation_runtime_binding(binding.session_id(), binding.channel_id())
            .await;
        let exact = current.is_ok_and(|current| {
            current.generation() == binding.runtime_generation().get()
                && current.fence_token() == binding.runtime_fence().get()
        });
        if !exact {
            return Ok(LiveBindingPublicationAdmission::Stale);
        }
        Ok(LiveBindingPublicationAdmission::Current(
            LiveBindingPublicationCustody {
                binding: binding.clone(),
                _lifecycle_lease: lifecycle_lease,
            },
        ))
    }

    /// Resolve one provider-neutral execution mode from the selected profile
    /// and independently observed composition capabilities.
    #[cfg(feature = "live")]
    pub(crate) async fn resolve_live_execution_mode_admission(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        profile_id: &str,
        requested_mode: meerkat_core::LiveExecutionMode,
        capabilities: meerkat_core::LiveExecutionCapabilities,
    ) -> Result<crate::live_execution::LiveExecutionModeAdmission, RuntimeDriverError> {
        if profile_id.is_empty() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live execution profile id must be present".to_string(),
            });
        }
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveExecutionModeAdmission {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                    profile_id: profile_id.to_string(),
                    requested_mode: crate::live_execution::live_execution_mode_to_dsl(
                        requested_mode,
                    ),
                    function_bridge_available: capabilities.function_bridge,
                    client_context_available: capabilities.client_context,
                },
                "ResolveLiveExecutionModeAdmission",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(admission) =
                crate::live_execution::LiveExecutionModeAdmission::from_generated_effect(
                    session_id,
                    channel_id,
                    profile_id,
                    requested_mode,
                    capabilities,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(admission);
            }
        }
        Err(RuntimeDriverError::ValidationFailed {
            reason: "requested live execution mode is unavailable or already resolved".to_string(),
        })
    }

    /// Resolve mode from a composition-owned catalog selection. Raw mode and
    /// capability atoms remain crate-private and cannot be surface-minted.
    #[cfg(feature = "live")]
    pub async fn resolve_live_execution_profile_admission(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        selection: &crate::live_execution::LiveExecutionProfileSelection,
    ) -> Result<crate::live_execution::LiveExecutionModeAdmission, RuntimeDriverError> {
        self.resolve_live_execution_mode_admission(
            session_id,
            channel_id,
            selection.profile_id(),
            selection.mode(),
            selection.capabilities(),
        )
        .await
    }

    /// Stage generated pre-answer custody for a strict experimental live
    /// channel. The shared strict-open coordinator calls this only while
    /// holding its sealed experimental admission witness.
    #[cfg(feature = "live")]
    pub async fn stage_experimental_live_execution(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        canonical_seed_cursor: u64,
    ) -> Result<ExperimentalLiveExecutionStageAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let runtime_id = state.active_runtime_id.as_ref().ok_or_else(|| {
            tracing::warn!(
                %session_id,
                stage = "live_execution_staging",
                cause = "missing_runtime_identity",
                "Live runtime placement unavailable"
            );
            RuntimeDriverError::ValidationFailed {
                reason: "experimental live staging has no active runtime identity".to_string(),
            }
        })?;
        let fence = state.active_fence_token.ok_or_else(|| {
            tracing::warn!(
                %session_id,
                stage = "live_execution_staging",
                cause = "missing_runtime_fence",
                "Live runtime placement unavailable"
            );
            RuntimeDriverError::ValidationFailed {
                reason: "experimental live staging has no active runtime fence".to_string(),
            }
        })?;
        let generation = state.active_runtime_generation.ok_or_else(|| {
            tracing::warn!(
                %session_id,
                stage = "live_execution_staging",
                cause = "missing_runtime_generation",
                "Live runtime placement unavailable"
            );
            RuntimeDriverError::ValidationFailed {
                reason: "experimental live staging has no active runtime generation".to_string(),
            }
        })?;
        let channel = channel_id.to_string();
        let runtime_binding = crate::live_execution::LiveDelegationRuntimeBinding::new(
            session_id.clone(),
            channel_id.clone(),
            crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
            fence.0,
            generation.0,
        );
        let pending_receipt = uuid::Uuid::new_v4().to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::StageExperimentalLiveExecution {
                    session_id: session_id.to_string(),
                    channel_id: channel.clone(),
                    runtime_id: runtime_id.clone(),
                    fence_token: fence,
                    generation,
                    canonical_seed_cursor,
                    pending_receipt: pending_receipt.clone(),
                },
                "StageExperimentalLiveExecution",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        if effects.as_slice().iter().any(|effect| {
            matches!(
                effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::ExperimentalLiveExecutionStaged {
                    session_id: effect_session,
                    channel_id: effect_channel,
                    canonical_seed_cursor: effect_cursor,
                    pending_receipt: effect_pending_receipt,
                    ..
                } if effect_session == &session_id.to_string()
                    && effect_channel == &channel
                    && *effect_cursor == canonical_seed_cursor
                    && effect_pending_receipt == &pending_receipt
            )
        }) {
            Ok(ExperimentalLiveExecutionStageAuthority {
                binding: runtime_binding,
                canonical_seed_cursor,
                pending_receipt,
            })
        } else {
            Err(RuntimeDriverError::Internal(
                "generated experimental live staging emitted no matching authority".to_string(),
            ))
        }
    }

    #[cfg(feature = "live")]
    pub async fn register_live_playback_owner(
        &self,
        stage: &ExperimentalLiveExecutionStageAuthority,
        owner_id: &str,
    ) -> Result<LivePlaybackOwnerReadinessAuthority, RuntimeDriverError> {
        if owner_id.is_empty() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live playback owner id must be present".to_string(),
            });
        }
        let binding = stage.binding();
        let readiness_id = uuid::Uuid::new_v4().to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                binding.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::RegisterLivePlaybackOwner {
                    session_id: binding.session_id().to_string(),
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    owner_id: owner_id.to_string(),
                    readiness_id: readiness_id.clone(),
                    pending_receipt: stage.pending_receipt().to_string(),
                },
                "RegisterLivePlaybackOwner",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        if effects.as_slice().iter().any(|effect| {
            matches!(
                effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LivePlaybackOwnerReady {
                    session_id,
                    channel_id,
                    owner_id: effect_owner,
                    readiness_id: effect_readiness,
                    phase: crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Pending,
                } if session_id == &binding.session_id().to_string()
                    && channel_id == binding.channel_id().as_str()
                    && effect_owner == owner_id
                    && effect_readiness == &readiness_id
            )
        }) {
            return Ok(LivePlaybackOwnerReadinessAuthority {
                binding: stage.binding().clone(),
                pending_receipt: stage.pending_receipt().to_string(),
                owner_id: owner_id.to_string(),
                readiness_id,
            });
        }
        Err(RuntimeDriverError::Internal(
            "RegisterLivePlaybackOwner emitted no exact readiness authority".to_string(),
        ))
    }

    /// Reacquire the sealed pending carrier from its opaque machine receipt.
    /// This supports stateless surfaces without a shadow receipt ledger.
    #[cfg(feature = "live")]
    pub async fn validate_live_pending_channel_receipt(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        pending_receipt: &str,
    ) -> Result<ExperimentalLiveExecutionStageAuthority, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        Self::live_pending_stage_from_state(&state, session_id, channel_id, pending_receipt)
    }

    /// The sealed pending carrier `pending_receipt` names in one machine
    /// snapshot. Every read that answers from the stage uses this one
    /// projection over its own snapshot, so no answer combines two snapshots.
    #[cfg(feature = "live")]
    fn live_pending_stage_from_state(
        state: &crate::meerkat_machine::dsl::MeerkatMachineState,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        pending_receipt: &str,
    ) -> Result<ExperimentalLiveExecutionStageAuthority, RuntimeDriverError> {
        let channel = channel_id.as_str();
        if state.live_channel_session_by_channel.get(channel) != Some(&session_id.to_string())
            || state.live_execution_phase_by_channel.get(channel)
                != Some(&crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Pending)
            || state
                .live_experimental_pending_receipt_by_channel
                .get(channel)
                .map(String::as_str)
                != Some(pending_receipt)
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "opaque live pending receipt is not current".to_string(),
            });
        }
        // The phase is Pending here, and `live_pending_phase_has_its_stage`
        // gives a Pending channel all four stage records, so these four
        // lookups cannot fail while it holds; kept as typed fail-closed
        // answers.
        let runtime_id = state
            .live_experimental_staged_runtime_by_channel
            .get(channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "pending live channel has no staged runtime".to_string(),
            })?;
        let fence = state
            .live_experimental_staged_fence_by_channel
            .get(channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "pending live channel has no staged fence".to_string(),
            })?;
        let generation = state
            .live_experimental_staged_generation_by_channel
            .get(channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "pending live channel has no staged generation".to_string(),
            })?;
        let canonical_seed_cursor = state
            .live_experimental_staged_seed_cursor_by_channel
            .get(channel)
            .copied()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "pending live channel has no canonical seed cursor".to_string(),
            })?;
        Ok(ExperimentalLiveExecutionStageAuthority {
            binding: crate::live_execution::LiveDelegationRuntimeBinding::new(
                session_id.clone(),
                channel_id.clone(),
                crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
                fence.0,
                generation.0,
            ),
            canonical_seed_cursor,
            pending_receipt: pending_receipt.to_string(),
        })
    }

    /// Reacquire the playback-owner readiness of a pending channel. The stage
    /// and the readiness come from one machine snapshot. Unlike the custody
    /// projections, this read has no revoked or closed answer: a revocation or
    /// close that the snapshot holds fails it with the stage reason.
    #[cfg(feature = "live")]
    pub async fn validate_live_playback_owner_readiness(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        pending_receipt: &str,
        readiness_id: &str,
    ) -> Result<LivePlaybackOwnerReadinessAuthority, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        #[cfg(any(test, feature = "test-support"))]
        self.run_live_custody_read_test_hold().await;
        let stage =
            Self::live_pending_stage_from_state(&state, session_id, channel_id, pending_receipt)?;
        let owner_id = state
            .live_playback_owner_by_channel
            .get(channel_id.as_str())
            .filter(|owner_id| !owner_id.is_empty())
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live playback readiness has no machine-owned owner".to_string(),
            })?;
        if state
            .live_playback_readiness_by_channel
            .get(channel_id.as_str())
            .map(String::as_str)
            != Some(readiness_id)
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "opaque live playback readiness is not current".to_string(),
            });
        }
        Ok(LivePlaybackOwnerReadinessAuthority {
            binding: stage.binding().clone(),
            pending_receipt: stage.pending_receipt().to_string(),
            owner_id: owner_id.clone(),
            readiness_id: readiness_id.to_string(),
        })
    }

    #[cfg(feature = "live")]
    pub async fn validate_live_channel_activation_receipt(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        activation_receipt: &str,
    ) -> Result<LiveChannelActivationReceipt, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        Self::live_activation_from_state(&state, session_id, channel_id, activation_receipt)
    }

    /// The active execution `activation_receipt` names in one machine
    /// snapshot. Every read that answers from the activation uses this one
    /// projection over its own snapshot, so no answer combines two snapshots.
    #[cfg(feature = "live")]
    fn live_activation_from_state(
        state: &crate::meerkat_machine::dsl::MeerkatMachineState,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        activation_receipt: &str,
    ) -> Result<LiveChannelActivationReceipt, RuntimeDriverError> {
        let channel = channel_id.as_str();
        if state.live_channel_session_by_channel.get(channel) != Some(&session_id.to_string())
            || state.live_execution_phase_by_channel.get(channel)
                != Some(&crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Active)
            || state
                .live_activation_receipt_by_channel
                .get(channel)
                .map(String::as_str)
                != Some(activation_receipt)
            || state.live_revoked_execution_channels.contains(channel)
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "opaque live activation receipt is not current".to_string(),
            });
        }
        // The phase is Active and the activation receipt is bound here.
        // `live_active_pending_channel_has_its_activation` gives such a
        // channel its runtime binding, and
        // `live_execution_binding_is_complete_and_channel_scoped` its fence and
        // generation, so these three lookups cannot fail while both hold; kept
        // as typed fail-closed answers.
        let runtime_id = state
            .live_execution_runtime_id_by_channel
            .get(channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "active live channel has no runtime binding".to_string(),
            })?;
        let fence = state
            .live_execution_fence_by_channel
            .get(channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "active live channel has no fence binding".to_string(),
            })?;
        let generation = state
            .live_execution_generation_by_channel
            .get(channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "active live channel has no generation binding".to_string(),
            })?;
        Ok(LiveChannelActivationReceipt {
            binding: crate::live_execution::LiveDelegationRuntimeBinding::new(
                session_id.clone(),
                channel_id.clone(),
                crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
                fence.0,
                generation.0,
            ),
            activation_receipt: activation_receipt.to_string(),
        })
    }

    /// Reacquire the playback-owner readiness of an active channel. The
    /// activation and the readiness come from one machine snapshot. Unlike
    /// the custody projections, this read has no revoked or closed answer: a
    /// revocation or close that the snapshot holds fails it with the
    /// activation reason.
    #[cfg(feature = "live")]
    pub async fn validate_live_active_playback_owner_readiness(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        activation_receipt: &str,
        pending_receipt: &str,
        readiness_id: &str,
    ) -> Result<LivePlaybackOwnerReadinessAuthority, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        #[cfg(any(test, feature = "test-support"))]
        self.run_live_custody_read_test_hold().await;
        let activation =
            Self::live_activation_from_state(&state, session_id, channel_id, activation_receipt)?;
        let channel = channel_id.as_str();
        let owner_id = state
            .live_playback_owner_by_channel
            .get(channel)
            .filter(|owner_id| !owner_id.is_empty())
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "active playback readiness has no machine-owned owner".to_string(),
            })?;
        if state
            .live_experimental_pending_receipt_by_channel
            .get(channel)
            .map(String::as_str)
            != Some(pending_receipt)
            || state
                .live_playback_readiness_by_channel
                .get(channel)
                .map(String::as_str)
                != Some(readiness_id)
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "opaque active playback-owner readiness is not current".to_string(),
            });
        }
        Ok(LivePlaybackOwnerReadinessAuthority {
            binding: activation.binding().clone(),
            pending_receipt: pending_receipt.to_string(),
            owner_id: owner_id.clone(),
            readiness_id: readiness_id.to_string(),
        })
    }

    /// Reacquire pending, active, revoked, or closed custody from the original
    /// opaque pending receipt. The active variant contains the exact generated
    /// activation receipt, so stateless facades never mint transition truth.
    ///
    /// The answer comes from one machine snapshot, so a transition in progress
    /// (activation, revocation, close) reads as the phase that snapshot holds,
    /// never as an error. The generated invariants
    /// `live_pending_phase_has_its_stage`,
    /// `live_active_pending_channel_has_its_activation`,
    /// `live_custody_receipts_have_mode_and_phase` and
    /// `live_activation_receipt_phase_is_active_or_revoked` make every arm
    /// total for a bound receipt; the arms they rule out stay typed
    /// fail-closed answers. `ValidationFailed` therefore means the receipt
    /// names no custody here: a wrong receipt, an abandoned open, or an owner
    /// session that is gone.
    #[cfg(feature = "live")]
    pub async fn validate_live_channel_custody_by_pending_receipt(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        pending_receipt: &str,
    ) -> Result<LiveChannelCustodyProjection, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        #[cfg(any(test, feature = "test-support"))]
        self.run_live_custody_read_test_hold().await;
        let channel = channel_id.as_str();
        let preparation =
            crate::live_execution::LiveContextPreparationStatus::from_state(&state, channel)
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
        if state
            .live_experimental_pending_receipt_by_channel
            .get(channel)
            .map(String::as_str)
            != Some(pending_receipt)
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "opaque live pending receipt is not bound to this channel".to_string(),
            });
        }
        let mode = state
            .live_execution_mode_by_channel
            .get(channel)
            .copied()
            .map(crate::live_execution::live_execution_mode_from_dsl)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live channel custody has no resolved execution mode".to_string(),
            })?;
        if state.live_close_status_by_channel.get(channel)
            == Some(&crate::meerkat_machine::dsl::LiveClosePublicStatus::Closed)
        {
            return Ok(LiveChannelCustodyProjection {
                session_id: session_id.clone(),
                channel_id: channel_id.clone(),
                mode,
                state: LiveChannelCustodyState::Closed,
                preparation,
            });
        }
        if state.live_channel_session_by_channel.get(channel) != Some(&session_id.to_string()) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "opaque live pending receipt is not bound to this session".to_string(),
            });
        }
        let custody = match state.live_execution_phase_by_channel.get(channel).copied() {
            Some(crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Pending) => {
                LiveChannelCustodyState::Pending(Self::live_pending_stage_from_state(
                    &state,
                    session_id,
                    channel_id,
                    pending_receipt,
                )?)
            }
            Some(crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Active) => {
                let activation_receipt = state
                    .live_activation_receipt_by_channel
                    .get(channel)
                    .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                        reason: "active live channel has no activation receipt".to_string(),
                    })?;
                LiveChannelCustodyState::Active(Self::live_activation_from_state(
                    &state,
                    session_id,
                    channel_id,
                    activation_receipt,
                )?)
            }
            Some(crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Revoked) => {
                LiveChannelCustodyState::Revoked
            }
            None => {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "opaque live pending receipt has no channel phase".to_string(),
                });
            }
        };
        Ok(LiveChannelCustodyProjection {
            session_id: session_id.clone(),
            channel_id: channel_id.clone(),
            mode,
            state: custody,
            preparation,
        })
    }

    /// Reacquire active, revoked, or closed custody from an exact activation
    /// receipt. Revocation disables active controls but retains this opaque
    /// tombstone so an Active handle can still close or poll terminal status.
    ///
    /// The answer comes from one machine snapshot, so a revocation or close in
    /// progress reads as the phase that snapshot holds, never as an error (see
    /// [`Self::validate_live_channel_custody_by_pending_receipt`] for the
    /// invariants that make every arm total).
    #[cfg(feature = "live")]
    pub async fn validate_live_channel_custody_by_activation_receipt(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        activation_receipt: &str,
    ) -> Result<LiveChannelCustodyProjection, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        #[cfg(any(test, feature = "test-support"))]
        self.run_live_custody_read_test_hold().await;
        let channel = channel_id.as_str();
        let preparation =
            crate::live_execution::LiveContextPreparationStatus::from_state(&state, channel)
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
        if state
            .live_activation_receipt_by_channel
            .get(channel)
            .map(String::as_str)
            != Some(activation_receipt)
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "opaque live activation receipt is not bound to this channel".to_string(),
            });
        }
        let mode = state
            .live_execution_mode_by_channel
            .get(channel)
            .copied()
            .map(crate::live_execution::live_execution_mode_from_dsl)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live channel custody has no resolved execution mode".to_string(),
            })?;
        if state.live_close_status_by_channel.get(channel)
            == Some(&crate::meerkat_machine::dsl::LiveClosePublicStatus::Closed)
        {
            return Ok(LiveChannelCustodyProjection {
                session_id: session_id.clone(),
                channel_id: channel_id.clone(),
                mode,
                state: LiveChannelCustodyState::Closed,
                preparation,
            });
        }
        if state.live_channel_session_by_channel.get(channel) != Some(&session_id.to_string()) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "opaque live activation receipt is not bound to this session".to_string(),
            });
        }
        let custody = match state.live_execution_phase_by_channel.get(channel).copied() {
            Some(crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Active) => {
                LiveChannelCustodyState::Active(Self::live_activation_from_state(
                    &state,
                    session_id,
                    channel_id,
                    activation_receipt,
                )?)
            }
            Some(crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Revoked) => {
                LiveChannelCustodyState::Revoked
            }
            Some(crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Pending) | None => {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "activation receipt has no active or terminal custody".to_string(),
                });
            }
        };
        Ok(LiveChannelCustodyProjection {
            session_id: session_id.clone(),
            channel_id: channel_id.clone(),
            mode,
            state: custody,
            preparation,
        })
    }

    /// Revoke all exact channel-scoped execution custody before physical
    /// close. The generated machine derives and clears playback ownership and
    /// cancels only the current bridge operation. It never retires the member.
    #[cfg(feature = "live")]
    pub async fn revoke_live_channel_close_custody(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        receipt: &LiveChannelCloseReceipt,
    ) -> Result<LiveChannelCloseCustodyAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        self.revoke_live_channel_close_custody_under_guard(session_id, channel_id, receipt)
            .await
    }

    /// Reacquire the original machine-owned receipt for a channel-addressed
    /// host close. Ordinary channels have no experimental custody to revoke.
    #[cfg(feature = "live")]
    pub async fn revoke_bound_live_channel_close_custody(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) -> Result<Option<LiveChannelCloseCustodyAuthority>, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let Some(receipt) = state
            .live_experimental_pending_receipt_by_channel
            .get(channel_id.as_str())
            .cloned()
        else {
            return Ok(None);
        };
        self.revoke_live_channel_close_custody_under_guard(
            session_id,
            channel_id,
            &LiveChannelCloseReceipt::Pending(receipt),
        )
        .await
        .map(Some)
    }

    #[cfg(feature = "live")]
    async fn revoke_live_channel_close_custody_under_guard(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        receipt: &LiveChannelCloseReceipt,
    ) -> Result<LiveChannelCloseCustodyAuthority, RuntimeDriverError> {
        let (pending_receipt, activation_receipt) = match receipt {
            LiveChannelCloseReceipt::Pending(value) => (Some(value.clone()), None),
            LiveChannelCloseReceipt::Activation(value) => (None, Some(value.clone())),
        };
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RevokeLiveChannelCloseCustody {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                    pending_receipt,
                    activation_receipt,
                },
                "RevokeLiveChannelCloseCustody",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(session_id, "RevokeLiveChannelCloseCustody")
            .await?;
        for effect in effects.iter() {
            if let crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveChannelCloseCustodyRevoked {
                session_id: effect_session,
                channel_id: effect_channel,
                phase: crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Revoked,
                already_closed,
                context_recovery_channel_id,
                result_recovery_channel_id,
            } = effect
                && effect_session == &session_id.to_string()
                && effect_channel == channel_id.as_str()
            {
                return Ok(LiveChannelCloseCustodyAuthority {
                    session_id: session_id.clone(),
                    channel_id: channel_id.clone(),
                    already_closed: *already_closed,
                    context_recovery_channel_id: context_recovery_channel_id
                        .as_ref()
                        .map(meerkat_core::LiveChannelId::new),
                    result_recovery_channel_id: result_recovery_channel_id
                        .as_ref()
                        .map(meerkat_core::LiveChannelId::new),
                });
            }
        }
        Err(RuntimeDriverError::Internal(
            "close custody revocation emitted no exact authority".to_string(),
        ))
    }

    #[cfg(feature = "live")]
    pub async fn live_execution_channel_phase(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) -> Result<Option<meerkat_core::LiveExecutionChannelPhase>, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        Ok(state
            .live_execution_phase_by_channel
            .get(channel_id.as_str())
            .copied()
            .map(|phase| match phase {
                crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Pending => {
                    meerkat_core::LiveExecutionChannelPhase::Pending
                }
                crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Active => {
                    meerkat_core::LiveExecutionChannelPhase::Active
                }
                crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Revoked => {
                    meerkat_core::LiveExecutionChannelPhase::Revoked
                }
            }))
    }

    #[cfg(feature = "live")]
    pub async fn authorize_live_active_channel_control(
        &self,
        activation: &LiveChannelActivationReceipt,
        operation: &str,
    ) -> Result<LiveActiveChannelControlAuthority, RuntimeDriverError> {
        if operation.is_empty() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live active control operation must be present".to_string(),
            });
        }
        let binding = activation.binding();
        let control_authority_id = uuid::Uuid::new_v4().to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                binding.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveActiveChannelControl {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    activation_receipt: activation.activation_receipt().to_string(),
                    control_authority_id: control_authority_id.clone(),
                    operation: operation.to_string(),
                },
                "AuthorizeLiveActiveChannelControl",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        if effects.as_slice().iter().any(|effect| {
            matches!(effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveActiveChannelControlAuthorityIssued {
                    channel_id,
                    activation_receipt,
                    control_authority_id: effect_authority,
                    operation: effect_operation,
                } if channel_id == binding.channel_id().as_str()
                    && activation_receipt == activation.activation_receipt()
                    && effect_authority == &control_authority_id
                    && effect_operation == operation)
        }) {
            return Ok(LiveActiveChannelControlAuthority {
                activation: activation.clone(),
                control_authority_id,
                operation: operation.to_string(),
            });
        }
        Err(RuntimeDriverError::Internal(
            "AuthorizeLiveActiveChannelControl emitted no exact authority".to_string(),
        ))
    }

    #[cfg(feature = "live")]
    pub async fn consume_live_active_channel_control(
        &self,
        authority: LiveActiveChannelControlAuthority,
    ) -> Result<LiveActiveChannelControlDispatchAuthority, RuntimeDriverError> {
        let binding = authority.activation.binding();
        let (_, effects) = self
            .apply_session_dsl_input(
                binding.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::ConsumeLiveActiveChannelControl {
                    channel_id: binding.channel_id().to_string(),
                    activation_receipt: authority.activation.activation_receipt().to_string(),
                    control_authority_id: authority.control_authority_id.clone(),
                    operation: authority.operation.clone(),
                },
                "ConsumeLiveActiveChannelControl",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        if effects.as_slice().iter().any(|effect| {
            matches!(effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveActiveChannelControlDispatchAuthorized {
                    channel_id,
                    control_authority_id,
                    operation,
                } if channel_id == binding.channel_id().as_str()
                    && control_authority_id == &authority.control_authority_id
                    && operation == &authority.operation)
        }) {
            return Ok(LiveActiveChannelControlDispatchAuthority(authority));
        }
        Err(RuntimeDriverError::Internal(
            "ConsumeLiveActiveChannelControl emitted no exact dispatch authority".to_string(),
        ))
    }

    #[cfg(feature = "live")]
    pub async fn revoke_live_playback_owner(
        &self,
        readiness: &LivePlaybackOwnerReadinessAuthority,
    ) -> Result<LiveChannelRevocationReceipt, RuntimeDriverError> {
        let binding = readiness.binding();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(binding.session_id())
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                binding.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::RevokeLivePlaybackOwner {
                    session_id: binding.session_id().to_string(),
                    channel_id: binding.channel_id().to_string(),
                    owner_id: readiness.owner_id().to_string(),
                    readiness_id: readiness.readiness_id().to_string(),
                },
                "RevokeLivePlaybackOwner",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(binding.session_id(), "RevokeLivePlaybackOwner")
            .await?;
        if effects.as_slice().iter().any(|effect| {
            matches!(effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LivePlaybackOwnerRevoked {
                    session_id,
                    channel_id,
                    owner_id,
                    phase: crate::meerkat_machine::dsl::LiveExecutionChannelPhase::Revoked,
                } if session_id == &binding.session_id().to_string()
                    && channel_id == binding.channel_id().as_str()
                    && owner_id == readiness.owner_id())
        }) {
            return Ok(LiveChannelRevocationReceipt {
                session_id: binding.session_id().clone(),
                channel_id: binding.channel_id().clone(),
                owner_id: readiness.owner_id().to_string(),
            });
        }
        Err(RuntimeDriverError::Internal(
            "RevokeLivePlaybackOwner emitted no exact revocation receipt".to_string(),
        ))
    }

    /// Admit one exact Responses bridge call on the already-bound durable Mob
    /// member. Structural lineage is proven by joining the typed correlation
    /// to the generated provider-turn and interaction facts; request text is
    /// represented only by its content-safe digest.
    #[cfg(feature = "live")]
    async fn persist_live_bridge_recovery_state(
        &self,
        session_id: &SessionId,
        context: &str,
    ) -> Result<(), RuntimeDriverError> {
        let driver = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(session_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            entry.require_durability_ready().map_err(|required| {
                RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: required.to_string(),
                }
            })?;
            std::sync::Arc::clone(&entry.driver)
        };
        driver
            .lock()
            .await
            .persist_current_machine_lifecycle(context)
            .await
    }

    /// Admit one function-bridge operation dispatched inside a staged run.
    ///
    /// `original_work` is the passive retained work identity the dispatching
    /// run's tool dispatch carries (`ToolDispatchContext::retained_work`).
    /// Whether the dispatch is governed is decided from the dispatch's actual
    /// native work identity (the identity the driver minted for the current
    /// staged run), never from whether the caller supplied one: a governed
    /// dispatch requires exactly that identity, which is then recorded with the
    /// operation in the same generated commit; an ungoverned dispatch (no
    /// native work identity) requires none and records none.
    #[cfg(feature = "live")]
    pub async fn admit_live_bridge_operation(
        &self,
        session_id: &SessionId,
        correlation: meerkat_core::LiveBridgeOperationCorrelation,
        agent_identity: &str,
        canonical_context_revision: &meerkat_core::CanonicalContextRevision,
        request_digest: meerkat_core::LiveBridgeRequestDigest,
        original_work: Option<&meerkat_core::retained_work::RetainedWorkIdentity>,
    ) -> Result<crate::live_execution::LiveBridgeOperationAdmission, RuntimeDriverError> {
        if agent_identity.trim().is_empty() || canonical_context_revision.as_str().is_empty() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live bridge durable identity and context revision must be present"
                    .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let existing_operation_count = self
            .session_dsl_state(session_id)
            .await
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            .live_bridge_channel_by_operation
            .len();
        if existing_operation_count >= crate::live_execution::MAX_DURABLE_LIVE_BRIDGE_OPERATIONS {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "live bridge durable operation bound {} is exhausted; no operation was admitted",
                    crate::live_execution::MAX_DURABLE_LIVE_BRIDGE_OPERATIONS
                ),
            });
        }
        let binding = self
            .live_delegation_runtime_binding(session_id, correlation.channel_id())
            .await?;
        let actual = self.live_bridge_dispatch_original_work(session_id).await?;
        let original_work = match (actual, original_work) {
            (Some(actual), Some(supplied)) if &actual == supplied => serde_json::to_string(&actual)
                .map_err(|_| RuntimeDriverError::ValidationFailed {
                    reason: "live bridge original work could not be recorded".to_string(),
                })?,
            (None, None) => String::new(),
            _ => {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "live bridge original work does not match the actual dispatching batch"
                        .to_string(),
                });
            }
        };
        let operation = meerkat_core::exact_operation::ExactOperationIdentity::for_domain(
            meerkat_core::OperationId::new(),
            correlation,
        );
        let domain = operation.domain_correlation();
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AdmitLiveBridgeOperation {
                    session_id: session_id.to_string(),
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    interaction_id: domain.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    provider_turn_ref: domain.provider().provider_turn_ref().to_string(),
                    provider_delegation_ref: domain
                        .provider()
                        .provider_delegation_ref()
                        .to_string(),
                    provider_call_ref: domain.provider().provider_call_ref().to_string(),
                    agent_identity: crate::meerkat_machine::dsl::AgentIdentity::from(
                        agent_identity,
                    ),
                    canonical_context_revision: canonical_context_revision.as_str().to_string(),
                    request_digest: request_digest.as_str().to_string(),
                    original_work,
                    structural_lineage_proven: true,
                },
                "AdmitLiveBridgeOperation",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(session_id, "AdmitLiveBridgeOperation")
            .await?;
        for effect in effects.as_slice() {
            if let Some(admission) =
                crate::live_execution::LiveBridgeOperationAdmission::from_generated_effect(
                    session_id,
                    &binding,
                    &operation,
                    agent_identity,
                    canonical_context_revision,
                    &request_digest,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(admission);
            }
        }
        Err(RuntimeDriverError::ValidationFailed {
            reason: "live bridge call was a replay or protocol drift and acquired no execution authority"
                .to_string(),
        })
    }

    /// The actual dispatching batch's native work identity, if the dispatch is
    /// governed.
    ///
    /// It is the identity the session's driver minted for its staged work
    /// context when the generated state shows that run current, staged,
    /// running and not terminal; then every selected binding must be
    /// associated with that run with the same binding and batch key and no
    /// other input may be associated with it (the native membership rule), or
    /// the dispatch is refused. Otherwise the dispatch has no native work
    /// identity and is ungoverned (`None`). Runs under the caller's mutation
    /// gate; the driver lock is held only to read the minted identity.
    #[cfg(feature = "live")]
    async fn live_bridge_dispatch_original_work(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_core::retained_work::RetainedWorkIdentity>, RuntimeDriverError> {
        use crate::meerkat_machine::dsl;
        let refused = || RuntimeDriverError::ValidationFailed {
            reason: "live bridge dispatch does not match its staged work".to_string(),
        };
        let staged = {
            let driver = {
                let sessions = self.sessions.read().await;
                sessions
                    .get(session_id)
                    .ok_or(RuntimeDriverError::NotReady {
                        state: crate::runtime_state::RuntimeState::Destroyed,
                    })?
                    .driver
                    .clone()
            };
            let driver = driver.lock().await;
            match &*driver {
                crate::meerkat_machine::driver::DriverEntry::Ephemeral(driver) => {
                    driver.staged_retained_work()
                }
                crate::meerkat_machine::driver::DriverEntry::Persistent(driver) => {
                    driver.inner_ref().staged_retained_work()
                }
            }
        };
        let Some(staged) = staged else {
            return Ok(None);
        };
        let state = self
            .session_dsl_state(session_id)
            .await
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
        let run = dsl::RunId::from_domain(staged.run_id());
        if state.current_run_id.as_ref() != Some(&run)
            || state.authority_staged_run.as_ref() != Some(&run)
            || state.lifecycle_phase != dsl::MeerkatPhase::Running
            || state.turn_terminal_run_id.as_ref() == Some(&run)
        {
            // The minted identity names a run that is not the current staged
            // one: this dispatch has no native work identity.
            return Ok(None);
        }
        if staged.runtime_id() != Self::logical_runtime_id(session_id).to_string() {
            return Err(refused());
        }
        let selected = staged.selected_input_bindings();
        for (key, binding) in selected {
            if state.input_run_associations.get(key) != Some(&run)
                || state.input_authority_bindings.get(key) != Some(&binding.binding)
                || state.input_authority_batch_keys.get(key) != Some(&binding.batch_key)
            {
                return Err(refused());
            }
        }
        if state
            .input_run_associations
            .iter()
            .any(|(key, associated)| associated == &run && !selected.contains_key(key))
        {
            return Err(refused());
        }
        Ok(Some(staged))
    }

    /// Whether a committed bridge operation was recorded with an original work
    /// binding (a governed dispatch). The operation must be present with the
    /// same channel and interaction, or this is unavailable.
    #[cfg(feature = "live")]
    pub async fn live_bridge_operation_has_original_work(
        &self,
        session_id: &SessionId,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveBridgeOperationCorrelation,
        >,
    ) -> Result<bool, crate::live_execution::LiveBridgeOutcomeBindingError> {
        use crate::meerkat_machine::dsl;
        let state = self
            .session_dsl_state(session_id)
            .await
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
        let operation_id = dsl::OperationId::from_domain(operation.operation_id());
        let correlation = operation.domain_correlation();
        if state.live_bridge_channel_by_operation.get(&operation_id)
            != Some(&correlation.channel_id().to_string())
            || state
                .live_bridge_interaction_by_operation
                .get(&operation_id)
                != Some(&correlation.interaction_id().to_string())
        {
            return Err(crate::input_authority::unavailable().into());
        }
        Ok(state
            .live_bridge_original_work_by_operation
            .contains_key(&operation_id))
    }

    /// Resolve the original work binding of one committed bridge operation for
    /// its outcome append.
    ///
    /// Reads the identity recorded with the operation at admission, then
    /// re-resolves its contributors from this session's own rows (live ledger,
    /// then archived store) and checks they are batch compatible. A completed
    /// original run alongside a later current run is fine: admission already
    /// proved membership against the actual staged batch. An operation
    /// admitted before the identity existed, a malformed identity, an absent
    /// or mismatched operation, a different runtime, or a missing or changed
    /// row is unavailable. This never decides current permission.
    #[cfg(feature = "live")]
    pub async fn live_bridge_outcome_authority(
        &self,
        session_id: &SessionId,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveBridgeOperationCorrelation,
        >,
    ) -> Result<
        crate::live_execution::LiveBridgeOutcomeAuthority,
        crate::live_execution::LiveBridgeOutcomeBindingError,
    > {
        use crate::meerkat_machine::dsl;
        let unavailable = || {
            crate::live_execution::LiveBridgeOutcomeBindingError::Unavailable(
                crate::input_authority::unavailable(),
            )
        };
        let encoded = {
            let state = self
                .session_dsl_state(session_id)
                .await
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
            let operation_id = dsl::OperationId::from_domain(operation.operation_id());
            let correlation = operation.domain_correlation();
            if state.live_bridge_channel_by_operation.get(&operation_id)
                != Some(&correlation.channel_id().to_string())
                || state
                    .live_bridge_interaction_by_operation
                    .get(&operation_id)
                    != Some(&correlation.interaction_id().to_string())
            {
                return Err(unavailable());
            }
            state
                .live_bridge_original_work_by_operation
                .get(&operation_id)
                .cloned()
                .ok_or_else(unavailable)?
        };
        let identity: meerkat_core::retained_work::RetainedWorkIdentity =
            serde_json::from_str(&encoded).map_err(|_| unavailable())?;
        if identity.runtime_id() != Self::logical_runtime_id(session_id).to_string() {
            return Err(unavailable());
        }
        let contributors = self
            .resolve_retained_work_contributors(session_id, &identity)
            .await?;
        Ok(crate::live_execution::LiveBridgeOutcomeAuthority::new(
            identity,
            contributors,
        )?)
    }

    /// Return every durable generated bridge operation for one session.
    ///
    /// This is a read-only recovery projection. It neither reconstructs a
    /// sealed admission nor authorizes provider output, execution, retry, or
    /// effect dispatch.
    #[cfg(feature = "live")]
    pub async fn live_bridge_recovery_snapshots(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<crate::live_execution::LiveBridgeRecoverySnapshot>, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let mut snapshots = Vec::with_capacity(state.live_bridge_channel_by_operation.len());
        for (dsl_operation_id, channel_id) in &state.live_bridge_channel_by_operation {
            let required = |value: Option<String>, field: &str| {
                value.ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "durable live bridge operation is missing generated {field} correlation"
                    ),
                })
            };
            let operation_id: meerkat_core::OperationId = serde_json::from_str(&dsl_operation_id.0)
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: format!("durable live bridge operation identity is corrupt: {error}"),
                })?;
            let interaction_id = required(
                state
                    .live_bridge_interaction_by_operation
                    .get(dsl_operation_id)
                    .cloned(),
                "interaction",
            )?;
            let interaction_id = uuid::Uuid::parse_str(&interaction_id).map_err(|error| {
                RuntimeDriverError::ValidationFailed {
                    reason: format!("durable live bridge interaction identity is corrupt: {error}"),
                }
            })?;
            let provider = meerkat_core::LiveBridgeProviderCorrelation::new(
                required(
                    state
                        .live_bridge_provider_turn_by_operation
                        .get(dsl_operation_id)
                        .cloned(),
                    "provider turn",
                )?,
                required(
                    state
                        .live_bridge_provider_delegation_by_operation
                        .get(dsl_operation_id)
                        .cloned(),
                    "provider delegation",
                )?,
                required(
                    state
                        .live_bridge_provider_call_by_operation
                        .get(dsl_operation_id)
                        .cloned(),
                    "provider call",
                )?,
            )
            .map_err(|error| RuntimeDriverError::ValidationFailed {
                reason: format!("durable live bridge provider correlation is corrupt: {error}"),
            })?;
            let correlation = meerkat_core::LiveBridgeOperationCorrelation::new(
                meerkat_core::LiveChannelId::new(channel_id.clone()),
                meerkat_core::InteractionId(interaction_id),
                provider,
            )
            .map_err(|error| RuntimeDriverError::ValidationFailed {
                reason: format!("durable live bridge operation correlation is corrupt: {error}"),
            })?;
            let operation =
                meerkat_core::ExactOperationIdentity::for_domain(operation_id, correlation);
            let agent_identity = state
                .live_bridge_agent_identity_by_operation
                .get(dsl_operation_id)
                .cloned()
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "durable live bridge operation is missing generated source identity"
                        .to_string(),
                })?
                .0;
            let canonical_context_revision = required(
                state
                    .live_bridge_context_revision_by_operation
                    .get(dsl_operation_id)
                    .cloned(),
                "context revision",
            )?;
            let request_digest = required(
                state
                    .live_bridge_request_digest_by_operation
                    .get(dsl_operation_id)
                    .cloned(),
                "request digest",
            )?;
            let phase = state
                .live_bridge_phase_by_operation
                .get(dsl_operation_id)
                .copied()
                .map(crate::live_execution::bridge_phase_from_dsl)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "durable live bridge operation is missing generated phase".to_string(),
                })?;
            let terminal = state
                .live_bridge_execution_terminal_by_operation
                .get(dsl_operation_id)
                .copied()
                .map(crate::live_execution::bridge_terminal_from_dsl);
            let result_digest = state
                .live_bridge_execution_result_digest_by_operation
                .get(dsl_operation_id)
                .cloned();
            let cancellation_reason = state
                .live_bridge_cancellation_reason_by_operation
                .get(dsl_operation_id)
                .copied()
                .map(|reason| match reason {
                    crate::meerkat_machine::dsl::LiveBridgeCancellationReason::BargeIn => {
                        meerkat_core::LiveBridgeCancellationReason::BargeIn
                    }
                    crate::meerkat_machine::dsl::LiveBridgeCancellationReason::ChannelClose => {
                        meerkat_core::LiveBridgeCancellationReason::ChannelClose
                    }
                    crate::meerkat_machine::dsl::LiveBridgeCancellationReason::Restart => {
                        meerkat_core::LiveBridgeCancellationReason::Restart
                    }
                    crate::meerkat_machine::dsl::LiveBridgeCancellationReason::ProtocolDrift => {
                        meerkat_core::LiveBridgeCancellationReason::ProtocolDrift
                    }
                });
            let submission_state = state
                .live_bridge_submission_state_by_operation
                .get(dsl_operation_id)
                .copied()
                .map(crate::live_execution::bridge_submission_state_from_dsl);
            snapshots.push(crate::live_execution::LiveBridgeRecoverySnapshot::new(
                session_id.clone(),
                operation,
                agent_identity,
                canonical_context_revision,
                request_digest,
                phase,
                terminal,
                result_digest,
                cancellation_reason,
                submission_state,
            ));
        }
        Ok(snapshots)
    }

    /// Return every durable generated ClientContext worker operation for one
    /// session.
    ///
    /// This is a read-only restart projection. It intentionally omits the
    /// provider delegation reference and therefore cannot reconstruct an
    /// execution admission or provider-result send authority.
    /// Record the title of a voice delegation whose result is being merged
    /// into `session_id` after its channel closed, keyed by the delegation's
    /// interaction: the merge reply commits under it, and a reopened channel
    /// replays that reply framed as the request's result.
    #[cfg(feature = "live")]
    pub fn record_post_close_result_title(
        &self,
        session_id: &SessionId,
        interaction_id: meerkat_core::interaction::InteractionId,
        title: impl Into<String>,
    ) {
        self.shared
            .post_close_result_titles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert((session_id.clone(), interaction_id), title.into());
    }

    /// The recorded post-close result title for a row committed under
    /// `interaction_id`, if any ([`Self::record_post_close_result_title`]).
    #[cfg(feature = "live")]
    pub fn post_close_result_title(
        &self,
        session_id: &SessionId,
        interaction_id: meerkat_core::interaction::InteractionId,
    ) -> Option<String> {
        self.shared
            .post_close_result_titles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(session_id.clone(), interaction_id))
            .cloned()
    }

    #[cfg(feature = "live")]
    pub async fn live_delegation_recovery_snapshots(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<crate::live_execution::LiveDelegationRecoverySnapshot>, RuntimeDriverError>
    {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let mut snapshots =
            Vec::with_capacity(state.live_delegation_worker_identity_by_operation.len());
        for (dsl_operation_id, worker_identity) in
            &state.live_delegation_worker_identity_by_operation
        {
            let operation_id: meerkat_core::OperationId = serde_json::from_str(&dsl_operation_id.0)
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: format!("durable ClientContext operation identity is corrupt: {error}"),
                })?;
            let interaction = state
                .live_delegation_interaction_by_operation
                .get(dsl_operation_id)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "durable ClientContext operation is missing generated interaction correlation"
                        .to_string(),
                })?;
            let interaction_id = uuid::Uuid::parse_str(interaction)
                .map(meerkat_core::InteractionId)
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "durable ClientContext interaction identity is corrupt: {error}"
                    ),
                })?;
            let channel_id = state
                .live_interaction_channel_by_id
                .get(interaction)
                .cloned()
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason:
                        "durable ClientContext interaction is missing generated channel correlation"
                            .to_string(),
                })?;
            let phase = match state
                .live_delegation_worker_phase_by_operation
                .get(dsl_operation_id)
                .copied()
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "durable ClientContext worker is missing generated phase".to_string(),
                })? {
                crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::StartAuthorized => {
                    crate::live_execution::LiveDelegationRecoveryPhase::StartAuthorized
                }
                crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Running => {
                    crate::live_execution::LiveDelegationRecoveryPhase::Running
                }
                crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::CancelAuthorized => {
                    crate::live_execution::LiveDelegationRecoveryPhase::CancelAuthorized
                }
                crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Terminal => {
                    crate::live_execution::LiveDelegationRecoveryPhase::Terminal
                }
                crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::RetirementAuthorized => {
                    crate::live_execution::LiveDelegationRecoveryPhase::RetirementAuthorized
                }
                crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Retired => {
                    crate::live_execution::LiveDelegationRecoveryPhase::Retired
                }
                crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Failed => {
                    crate::live_execution::LiveDelegationRecoveryPhase::Failed
                }
            };
            let terminal = state
                .live_delegation_worker_terminal_by_operation
                .get(dsl_operation_id)
                .copied()
                .map(|terminal| match terminal {
                    crate::meerkat_machine::dsl::LiveDelegationWorkerTerminalKind::Completed => {
                        crate::live_execution::LiveDelegationWorkerTerminalKind::Completed
                    }
                    crate::meerkat_machine::dsl::LiveDelegationWorkerTerminalKind::Cancelled => {
                        crate::live_execution::LiveDelegationWorkerTerminalKind::Cancelled
                    }
                    crate::meerkat_machine::dsl::LiveDelegationWorkerTerminalKind::Failed => {
                        crate::live_execution::LiveDelegationWorkerTerminalKind::Failed
                    }
                    crate::meerkat_machine::dsl::LiveDelegationWorkerTerminalKind::Blocked => {
                        crate::live_execution::LiveDelegationWorkerTerminalKind::Blocked
                    }
                });
            let snapshot = crate::live_execution::LiveDelegationRecoverySnapshot::new(
                session_id.clone(),
                meerkat_core::LiveChannelId::new(channel_id),
                operation_id,
                interaction_id,
                worker_identity.clone(),
                if state
                    .live_delegation_existing_member_operations
                    .contains(dsl_operation_id)
                {
                    crate::live_execution::LiveDelegationWorkerOwnership::ExistingMember
                } else {
                    crate::live_execution::LiveDelegationWorkerOwnership::OwnedMember
                },
                phase,
                terminal,
                state
                    .live_delegation_late_terminal_operations
                    .contains(dsl_operation_id),
                state
                    .live_delegation_result_eligible_operations
                    .contains(dsl_operation_id),
            );
            #[cfg(any(test, feature = "test-support"))]
            let snapshot = snapshot
                .with_result_delivery(
                state
                    .live_result_delivery_observation_by_operation
                    .get(dsl_operation_id)
                    .copied()
                    .map(|observation| match observation {
                        crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::Delivered => {
                            crate::live_execution::LiveDelegationResultDeliveryObservation::Delivered
                        }
                        crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::Rejected => {
                            crate::live_execution::LiveDelegationResultDeliveryObservation::Rejected
                        }
                        crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::Ambiguous => {
                            crate::live_execution::LiveDelegationResultDeliveryObservation::Ambiguous
                        }
                        crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::InterruptedByClose => {
                            crate::live_execution::LiveDelegationResultDeliveryObservation::InterruptedByClose
                        }
                    }),);
            snapshots.push(snapshot);
        }
        snapshots.sort_by(|left, right| {
            left.operation_id()
                .to_string()
                .cmp(&right.operation_id().to_string())
        });
        Ok(snapshots)
    }

    /// Reconcile released ClientContext execution custody after its original
    /// provider channel has been revoked or replaced. An owned worker is
    /// physically retired; an existing member retains its settled input.
    ///
    /// The generated transition records the durable terminal as late and
    /// permanently result-ineligible. It cannot mint provider delivery or
    /// work admission authority, and exact repeats emit only the generated
    /// idempotent replay receipt without reapplying state.
    #[cfg(feature = "live")]
    pub async fn reconcile_revoked_live_delegation_worker_after_restart(
        &self,
        snapshot: &crate::live_execution::LiveDelegationRecoverySnapshot,
        terminal: crate::live_execution::LiveDelegationWorkerTerminalKind,
    ) -> Result<crate::live_execution::LiveDelegationRecoverySnapshot, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(snapshot.session_id())
            .await?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(snapshot.operation_id());
        let dsl_terminal = terminal.into();
        let (_, effects) = self
            .apply_session_dsl_input_typed(
                snapshot.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::ReconcileRevokedLiveDelegationWorkerAfterRestart {
                    session_id: snapshot.session_id().to_string(),
                    channel_id: snapshot.channel_id().to_string(),
                    interaction_id: snapshot.interaction_id().to_string(),
                    operation_id: operation_id.clone(),
                    worker_identity: snapshot.worker_identity().to_string(),
                    terminal: dsl_terminal,
                },
                "ReconcileRevokedLiveDelegationWorkerAfterRestart",
            )
            .await?;
        let replayed = effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationWorkerRestartReconciled {
                    operation_id: effect_operation_id,
                    worker_identity,
                    terminal: effect_terminal,
                    replay,
                    ..
                } if effect_operation_id == &operation_id
                    && worker_identity == snapshot.worker_identity()
                    && effect_terminal == &dsl_terminal => Some(*replay),
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "generated ClientContext restart reconciliation emitted no exact effect"
                        .to_string(),
                )
            })?;
        if !replayed {
            self.persist_live_bridge_recovery_state(
                snapshot.session_id(),
                "ReconcileRevokedLiveDelegationWorkerAfterRestart",
            )
            .await?;
        }
        self.live_delegation_recovery_snapshots(snapshot.session_id())
            .await?
            .into_iter()
            .find(|candidate| candidate.operation_id() == snapshot.operation_id())
            .ok_or_else(|| RuntimeDriverError::RecoveryRepairBlocked {
                evidence_digest: None,
                reason: "restart-reconciled ClientContext operation disappeared from durable generated truth"
                    .to_string(),
            })
    }

    /// Record that the operation-derived append-only source receipt was
    /// durably applied or already present. The caller supplies no receipt
    /// prose or semantic digest: generated authority binds this mechanical
    /// observation to the exact retained operation, and V5 recovery preserves
    /// it until safe retirement.
    #[cfg(feature = "live")]
    pub async fn record_live_bridge_outcome_receipt(
        &self,
        session_id: &SessionId,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveBridgeOperationCorrelation,
        >,
    ) -> Result<(), RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        let (_, effects) = self
            .apply_session_dsl_input_typed(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveBridgeOutcomeReceipt {
                    operation_id: operation_id.clone(),
                },
                "RecordLiveBridgeOutcomeReceipt",
            )
            .await?;
        self.persist_live_bridge_recovery_state(session_id, "RecordLiveBridgeOutcomeReceipt")
            .await?;
        if effects.as_slice().iter().any(|effect| {
            matches!(
                effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveBridgeOutcomeReceiptRecorded {
                    operation_id: effect_operation_id,
                    ..
                } if effect_operation_id == &operation_id
            )
        }) {
            return Ok(());
        }
        Err(RuntimeDriverError::Internal(
            "RecordLiveBridgeOutcomeReceipt emitted no exact receipt".to_string(),
        ))
    }

    /// Ask generated authority to compact one fully settled bridge operation.
    /// Runtime code neither classifies settlement nor removes fields. The
    /// generated already-absent arm makes acknowledgement-loss and cold-restart
    /// retries convergent without claiming a prior retirement occurred.
    #[cfg(feature = "live")]
    pub async fn retire_settled_live_bridge_operation(
        &self,
        session_id: &SessionId,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveBridgeOperationCorrelation,
        >,
    ) -> Result<bool, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        let (_, effects) = self
            .apply_session_dsl_input_typed(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RetireSettledLiveBridgeOperation {
                    operation_id: operation_id.clone(),
                },
                "RetireSettledLiveBridgeOperation",
            )
            .await?;
        self.persist_live_bridge_recovery_state(session_id, "RetireSettledLiveBridgeOperation")
            .await?;
        effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveBridgeOperationRetirementResolved {
                    operation_id: effect_operation_id,
                    retired_now,
                } if effect_operation_id == &operation_id => Some(*retired_now),
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "RetireSettledLiveBridgeOperation emitted no exact resolution".to_string(),
                )
            })
    }

    /// Fence one exact nonterminal bridge operation restored without live
    /// runtime binding atoms after a host restart.
    ///
    /// This records only restart cancellation provenance and channel
    /// revocation. It returns a read-only snapshot and cannot mint execution,
    /// cancellation, terminal, or provider submission authority.
    #[cfg(feature = "live")]
    pub async fn fence_restored_live_bridge_operation_for_restart(
        &self,
        snapshot: &crate::live_execution::LiveBridgeRecoverySnapshot,
    ) -> Result<crate::live_execution::LiveBridgeRecoverySnapshot, RuntimeDriverError> {
        let domain = snapshot.operation().domain_correlation();
        self.apply_session_dsl_input_typed(
            snapshot.session_id(),
            crate::meerkat_machine::dsl::MeerkatMachineInput::FenceRestoredLiveBridgeOperationForRestart {
                channel_id: domain.channel_id().to_string(),
                interaction_id: domain.interaction_id().to_string(),
                operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                    snapshot.operation().operation_id(),
                ),
                request_digest: snapshot.request_digest().to_string(),
            },
            "FenceRestoredLiveBridgeOperationForRestart",
        )
        .await?;
        self.persist_live_bridge_recovery_state(
            snapshot.session_id(),
            "FenceRestoredLiveBridgeOperationForRestart",
        )
        .await?;
        self.live_bridge_recovery_snapshots(snapshot.session_id())
            .await?
            .into_iter()
            .find(|candidate| candidate.operation() == snapshot.operation())
            .ok_or_else(|| RuntimeDriverError::RecoveryRepairBlocked {
                evidence_digest: None,
                reason:
                    "restart-fenced live bridge operation disappeared from durable recovery truth"
                        .to_string(),
            })
    }

    /// Reconcile one exact physical executor terminal after its provider
    /// channel has already been revoked. This updates generated bridge truth
    /// idempotently and cannot authorize or dispatch provider output.
    #[cfg(feature = "live")]
    pub async fn reconcile_revoked_live_bridge_execution_terminal(
        &self,
        snapshot: &crate::live_execution::LiveBridgeRecoverySnapshot,
        terminal: meerkat_core::MeerkatExecutionTerminal,
        result_digest: Option<&str>,
    ) -> Result<crate::live_execution::LiveBridgeRecoveredTerminalReceipt, RuntimeDriverError> {
        let domain = snapshot.operation().domain_correlation();
        let (_, effects) = self
            .apply_session_dsl_input_typed(
                snapshot.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::ReconcileRevokedLiveBridgeExecutionTerminal {
                    channel_id: domain.channel_id().to_string(),
                    interaction_id: domain.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        snapshot.operation().operation_id(),
                    ),
                    request_digest: snapshot.request_digest().to_string(),
                    terminal: crate::live_execution::bridge_terminal_to_dsl(terminal),
                    result_digest: result_digest.map(str::to_string),
                },
                "ReconcileRevokedLiveBridgeExecutionTerminal",
            )
            .await?;
        self.persist_live_bridge_recovery_state(
            snapshot.session_id(),
            "ReconcileRevokedLiveBridgeExecutionTerminal",
        )
        .await?;
        for effect in effects.as_slice() {
            if let Some(receipt) =
                crate::live_execution::LiveBridgeRecoveredTerminalReceipt::from_generated_effect(
                    snapshot,
                    terminal,
                    result_digest,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(receipt);
            }
        }
        Err(RuntimeDriverError::Internal(
            "ReconcileRevokedLiveBridgeExecutionTerminal emitted no exact receipt".to_string(),
        ))
    }

    /// Build one process-local tool gate bound to this exact generated bridge
    /// admission. The gate performs generated authorize-and-consume at the
    /// final dispatch boundary.
    #[cfg(feature = "live")]
    pub fn live_bridge_tool_execution_gate(
        &self,
        admission: &crate::live_execution::LiveBridgeOperationAdmission,
    ) -> std::sync::Arc<crate::live_execution::LiveBridgeToolExecutionAdmissionGate> {
        std::sync::Arc::new(
            crate::live_execution::LiveBridgeToolExecutionAdmissionGate::new(
                self.clone(),
                admission.clone(),
            ),
        )
    }

    /// Consume the one permitted pre-final model-computation authority before
    /// starting durable-member inference.
    #[cfg(feature = "live")]
    pub async fn consume_live_bridge_model_computation(
        &self,
        admission: &crate::live_execution::LiveBridgeOperationAdmission,
    ) -> Result<crate::live_execution::LiveBridgeEffectDispatchAuthority, RuntimeDriverError> {
        let authority = self
            .authorize_live_bridge_effect(
                admission,
                meerkat_core::LiveBridgeEffectKind::ModelComputation,
            )
            .await?;
        self.consume_live_bridge_effect_authority(&authority).await
    }

    /// Unlock post-final effect classes using canonical SessionDocument
    /// evidence. No transcript text or digest equivalence is consulted.
    #[cfg(feature = "live")]
    pub async fn confirm_live_bridge_final_input(
        &self,
        admission: &crate::live_execution::LiveBridgeOperationAdmission,
        evidence: &meerkat_core::FinalLiveUserTranscriptCommitEvidence,
    ) -> Result<crate::live_execution::LiveBridgeFinalInputAuthority, RuntimeDriverError> {
        let domain = admission.operation().domain_correlation();
        if evidence.session_id() != admission.session_id()
            || evidence.channel_id() != domain.channel_id()
            || evidence.interaction_id() != domain.interaction_id()
            || evidence.disposition() != meerkat_core::FinalLiveUserTranscriptDisposition::Committed
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "canonical final-input evidence does not match the exact bridge lineage"
                    .to_string(),
            });
        }
        let binding = admission.binding();
        let (_, effects) = self
            .apply_session_dsl_input(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::ConfirmLiveBridgeFinalInput {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    interaction_id: domain.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    provider_turn_ref: domain.provider().provider_turn_ref().to_string(),
                },
                "ConfirmLiveBridgeFinalInput",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(
            admission.session_id(),
            "ConfirmLiveBridgeFinalInput",
        )
        .await?;
        effects
            .as_slice()
            .iter()
            .find_map(|effect| {
                crate::live_execution::LiveBridgeFinalInputAuthority::from_generated_effect(
                    admission, effect,
                )
                .transpose()
            })
            .transpose()
            .map_err(|error| RuntimeDriverError::ValidationFailed {
                reason: error.to_string(),
            })?
            .ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "ConfirmLiveBridgeFinalInput emitted no exact authority".to_string(),
                )
            })
    }

    /// Mark the exact bridge operation as having crossed into durable executor
    /// start custody. The returned authority carries no retry or provider-send
    /// capability; failure after this point is reconciled by stable delivery
    /// identity and never replayed.
    #[cfg(feature = "live")]
    pub async fn authorize_live_bridge_execution_start(
        &self,
        admission: &crate::live_execution::LiveBridgeOperationAdmission,
    ) -> Result<crate::live_execution::LiveBridgeExecutionStartAuthority, RuntimeDriverError> {
        let binding = admission.binding();
        let domain = admission.operation().domain_correlation();
        let (_, effects) = self
            .apply_session_dsl_input_typed(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveBridgeExecutionStart {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    interaction_id: domain.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    request_digest: admission.request_digest().as_str().to_string(),
                },
                "AuthorizeLiveBridgeExecutionStart",
            )
            .await?;
        self.persist_live_bridge_recovery_state(
            admission.session_id(),
            "AuthorizeLiveBridgeExecutionStart",
        )
        .await?;
        for effect in effects.as_slice() {
            if let Some(authority) =
                crate::live_execution::LiveBridgeExecutionStartAuthority::from_generated_effect(
                    admission, effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "AuthorizeLiveBridgeExecutionStart emitted no exact authority".to_string(),
        ))
    }

    #[cfg(feature = "live")]
    pub async fn authorize_live_bridge_effect(
        &self,
        admission: &crate::live_execution::LiveBridgeOperationAdmission,
        kind: meerkat_core::LiveBridgeEffectKind,
    ) -> Result<crate::live_execution::LiveBridgeEffectAuthority, RuntimeDriverError> {
        let binding = admission.binding();
        let domain = admission.operation().domain_correlation();
        let authority_id = uuid::Uuid::new_v4().to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveBridgeEffect {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    interaction_id: domain.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    authority_id: authority_id.clone(),
                    kind: crate::live_execution::bridge_effect_to_dsl(kind),
                },
                "AuthorizeLiveBridgeEffect",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(authority) =
                crate::live_execution::LiveBridgeEffectAuthority::from_generated_effect(
                    admission,
                    &authority_id,
                    kind,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "AuthorizeLiveBridgeEffect emitted no exact authority".to_string(),
        ))
    }

    #[cfg(feature = "live")]
    pub async fn consume_live_bridge_effect_authority(
        &self,
        authority: &crate::live_execution::LiveBridgeEffectAuthority,
    ) -> Result<crate::live_execution::LiveBridgeEffectDispatchAuthority, RuntimeDriverError> {
        let admission = authority.admission();
        let binding = admission.binding();
        let (_, effects) = self
            .apply_session_dsl_input(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::ConsumeLiveBridgeEffectAuthority {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    authority_id: authority.authority_id().to_string(),
                    kind: crate::live_execution::bridge_effect_to_dsl(authority.kind()),
                },
                "ConsumeLiveBridgeEffectAuthority",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(dispatch) =
                crate::live_execution::LiveBridgeEffectDispatchAuthority::from_generated_effect(
                    authority, effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(dispatch);
            }
        }
        Err(RuntimeDriverError::Internal(
            "ConsumeLiveBridgeEffectAuthority emitted no exact dispatch authority".to_string(),
        ))
    }

    /// Record the terminal physical outcome of one consumed bridge effect.
    /// Exact same-outcome replay is idempotent; mismatch is rejected by the
    /// generated machine. Cancellation never rewrites the recorded outcome.
    #[cfg(feature = "live")]
    pub async fn record_live_bridge_effect_outcome(
        &self,
        dispatch: &crate::live_execution::LiveBridgeEffectDispatchAuthority,
        outcome: meerkat_core::LiveBridgeEffectOutcome,
    ) -> Result<crate::live_execution::LiveBridgeEffectOutcomeReceipt, RuntimeDriverError> {
        let authority = dispatch.effect();
        let admission = authority.admission();
        let (_, effects) = self
            .apply_session_dsl_input_typed(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveBridgeEffectOutcome {
                    channel_id: admission.binding().channel_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    authority_id: authority.authority_id().to_string(),
                    kind: crate::live_execution::bridge_effect_to_dsl(authority.kind()),
                    outcome: crate::live_execution::bridge_effect_outcome_to_dsl(outcome),
                },
                "RecordLiveBridgeEffectOutcome",
            )
            .await?;
        for effect in effects.as_slice() {
            if let Some(receipt) =
                crate::live_execution::LiveBridgeEffectOutcomeReceipt::from_generated_effect(
                    dispatch, outcome, effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(receipt);
            }
        }
        Err(RuntimeDriverError::Internal(
            "RecordLiveBridgeEffectOutcome emitted no exact receipt".to_string(),
        ))
    }

    #[cfg(feature = "live")]
    pub async fn cancel_live_bridge_operation(
        &self,
        admission: &crate::live_execution::LiveBridgeOperationAdmission,
        reason: meerkat_core::LiveBridgeCancellationReason,
    ) -> Result<crate::live_execution::LiveBridgeOperationCancellationAuthority, RuntimeDriverError>
    {
        let binding = admission.binding();
        let domain = admission.operation().domain_correlation();
        let dsl_reason = match reason {
            meerkat_core::LiveBridgeCancellationReason::BargeIn => {
                crate::meerkat_machine::dsl::LiveBridgeCancellationReason::BargeIn
            }
            meerkat_core::LiveBridgeCancellationReason::ChannelClose => {
                crate::meerkat_machine::dsl::LiveBridgeCancellationReason::ChannelClose
            }
            meerkat_core::LiveBridgeCancellationReason::Restart => {
                crate::meerkat_machine::dsl::LiveBridgeCancellationReason::Restart
            }
            meerkat_core::LiveBridgeCancellationReason::ProtocolDrift => {
                crate::meerkat_machine::dsl::LiveBridgeCancellationReason::ProtocolDrift
            }
        };
        let (_, effects) = self
            .apply_session_dsl_input(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::CancelLiveBridgeOperation {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    interaction_id: domain.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    reason: dsl_reason,
                },
                "CancelLiveBridgeOperation",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(
            admission.session_id(),
            "CancelLiveBridgeOperation",
        )
        .await?;
        for effect in effects.as_slice() {
            if let Some(authority) = crate::live_execution::LiveBridgeOperationCancellationAuthority::from_generated_effect(admission, reason, effect)
                .map_err(|error| RuntimeDriverError::ValidationFailed { reason: error.to_string() })?
            {
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "CancelLiveBridgeOperation emitted no exact cancellation authority".to_string(),
        ))
    }

    #[cfg(feature = "live")]
    pub async fn record_live_bridge_execution_terminal(
        &self,
        admission: &crate::live_execution::LiveBridgeOperationAdmission,
        terminal: meerkat_core::MeerkatExecutionTerminal,
        result_digest: Option<&str>,
    ) -> Result<crate::live_execution::LiveBridgeExecutionTerminalReceipt, RuntimeDriverError> {
        let binding = admission.binding();
        let domain = admission.operation().domain_correlation();
        let (_, effects) = self
            .apply_session_dsl_input_typed(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveBridgeExecutionTerminal {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    interaction_id: domain.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    terminal: crate::live_execution::bridge_terminal_to_dsl(terminal),
                    result_digest: result_digest.map(str::to_string),
                },
                "RecordLiveBridgeExecutionTerminal",
            )
            .await?;
        self.persist_live_bridge_recovery_state(
            admission.session_id(),
            "RecordLiveBridgeExecutionTerminal",
        )
        .await?;
        for effect in effects.as_slice() {
            if let Some(receipt) =
                crate::live_execution::LiveBridgeExecutionTerminalReceipt::from_generated_effect(
                    admission,
                    terminal,
                    result_digest,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(receipt);
            }
        }
        Err(RuntimeDriverError::Internal(
            "RecordLiveBridgeExecutionTerminal emitted no exact receipt".to_string(),
        ))
    }

    #[cfg(feature = "live")]
    pub async fn authorize_live_bridge_submission(
        &self,
        terminal: &crate::live_execution::LiveBridgeExecutionTerminalReceipt,
        output_kind: meerkat_core::LiveBridgeOutputKind,
        output_digest: &str,
    ) -> Result<crate::live_execution::LiveBridgeSubmissionAuthority, RuntimeDriverError> {
        if output_digest.is_empty() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live bridge output digest must be present".to_string(),
            });
        }
        let admission = terminal.admission();
        let binding = admission.binding();
        let domain = admission.operation().domain_correlation();
        #[cfg(feature = "live")]
        self.wait_live_context_ready_for_results(admission.session_id(), binding.channel_id())
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveBridgeSubmission {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    interaction_id: domain.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    provider_call_ref: domain.provider().provider_call_ref().to_string(),
                    output_kind: crate::live_execution::bridge_output_kind_to_dsl(output_kind),
                    output_digest: output_digest.to_string(),
                },
                "AuthorizeLiveBridgeSubmission",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(
            admission.session_id(),
            "AuthorizeLiveBridgeSubmission",
        )
        .await?;
        for effect in effects.as_slice() {
            if let Some(authority) =
                crate::live_execution::LiveBridgeSubmissionAuthority::from_generated_effect(
                    terminal,
                    output_kind,
                    output_digest,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "AuthorizeLiveBridgeSubmission emitted no exact authority".to_string(),
        ))
    }

    /// Durably consumes the sole send claim before transport IO is permitted.
    #[cfg(feature = "live")]
    pub async fn claim_live_bridge_submission_attempt(
        &self,
        submission: &crate::live_execution::LiveBridgeSubmissionAuthority,
    ) -> Result<crate::live_execution::LiveBridgeSubmissionAttemptAuthority, RuntimeDriverError>
    {
        let admission = submission.terminal().admission();
        let binding = admission.binding();
        let domain = admission.operation().domain_correlation();
        let (_, effects) = self
            .apply_session_dsl_input(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::ClaimLiveBridgeSubmissionAttempt {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    provider_call_ref: domain.provider().provider_call_ref().to_string(),
                    output_digest: submission.output_digest().to_string(),
                },
                "ClaimLiveBridgeSubmissionAttempt",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(
            admission.session_id(),
            "ClaimLiveBridgeSubmissionAttempt",
        )
        .await?;
        for effect in effects.as_slice() {
            if let Some(authority) =
                crate::live_execution::LiveBridgeSubmissionAttemptAuthority::from_generated_effect(
                    submission, effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "ClaimLiveBridgeSubmissionAttempt emitted no exact authority".to_string(),
        ))
    }

    #[cfg(feature = "live")]
    pub async fn record_live_bridge_submission_local_write(
        &self,
        attempt: crate::live_execution::LiveBridgeSubmissionAttemptAuthority,
    ) -> Result<crate::live_execution::LiveBridgeSubmissionReceipt, RuntimeDriverError> {
        let submission = attempt.submission().clone();
        let admission = submission.terminal().admission();
        let binding = admission.binding();
        let domain = admission.operation().domain_correlation();
        let (_, effects) = self
            .apply_session_dsl_input(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveBridgeSubmissionLocalWrite {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    provider_call_ref: domain.provider().provider_call_ref().to_string(),
                    output_digest: submission.output_digest().to_string(),
                },
                "RecordLiveBridgeSubmissionLocalWrite",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(
            admission.session_id(),
            "RecordLiveBridgeSubmissionLocalWrite",
        )
        .await?;
        for effect in effects.as_slice() {
            if let Some(receipt) =
                crate::live_execution::LiveBridgeSubmissionReceipt::from_generated_effect(
                    &submission,
                    meerkat_core::LiveBridgeSubmissionState::LocalWriteCompletedAwaitingProof,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(receipt);
            }
        }
        Err(RuntimeDriverError::Internal(
            "RecordLiveBridgeSubmissionLocalWrite emitted no exact receipt".to_string(),
        ))
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_bridge_submission(
        &self,
        submission: &crate::live_execution::LiveBridgeSubmissionAuthority,
        observation: meerkat_core::LiveBridgeSubmissionObservation,
    ) -> Result<crate::live_execution::LiveBridgeSubmissionReceipt, RuntimeDriverError> {
        let admission = submission.terminal().admission();
        let binding = admission.binding();
        let domain = admission.operation().domain_correlation();
        let state = crate::live_execution::bridge_submission_state_for_observation(observation);
        let (_, effects) = self
            .apply_session_dsl_input(
                admission.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveBridgeSubmission {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                    generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        admission.operation().operation_id(),
                    ),
                    provider_call_ref: domain.provider().provider_call_ref().to_string(),
                    output_digest: submission.output_digest().to_string(),
                    observation: crate::live_execution::bridge_submission_observation_to_dsl(
                        observation,
                    ),
                },
                "ResolveLiveBridgeSubmission",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(
            admission.session_id(),
            "ResolveLiveBridgeSubmission",
        )
        .await?;
        for effect in effects.as_slice() {
            if let Some(receipt) =
                crate::live_execution::LiveBridgeSubmissionReceipt::from_generated_effect(
                    submission, state, effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(receipt);
            }
        }
        Err(RuntimeDriverError::Internal(
            "ResolveLiveBridgeSubmission emitted no exact receipt".to_string(),
        ))
    }

    /// Recover a durable claimed submission as terminally ambiguous. This API
    /// returns no transport authority and therefore cannot resend.
    #[cfg(feature = "live")]
    pub async fn recover_live_bridge_submission(
        &self,
        session_id: &SessionId,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveBridgeOperationCorrelation,
        >,
    ) -> Result<crate::live_execution::LiveBridgeRecoveredSubmissionReceipt, RuntimeDriverError>
    {
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecoverLiveBridgeSubmission {
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                },
                "RecoverLiveBridgeSubmission",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(session_id, "RecoverLiveBridgeSubmission")
            .await?;
        for effect in effects.as_slice() {
            if let Some(receipt) =
                crate::live_execution::LiveBridgeRecoveredSubmissionReceipt::from_generated_effect(
                    session_id, operation, effect,
                )
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?
            {
                return Ok(receipt);
            }
        }
        Err(RuntimeDriverError::Internal(
            "RecoverLiveBridgeSubmission emitted no ambiguity receipt".to_string(),
        ))
    }

    /// Admit one exact typed provider TurnStarted observation and mint the
    /// sole Meerkat InteractionId for that foreground voice turn.
    #[cfg(feature = "live")]
    pub async fn observe_live_provider_turn_started(
        &self,
        observation: &meerkat_live::LiveSidebandObservation,
    ) -> Result<LiveProviderTurnStartedAuthority, RuntimeDriverError> {
        let meerkat_live::LiveSidebandObservationKind::TurnStarted {
            turn,
            role: meerkat_live::LiveSidebandTurnRole::User,
        } = observation.kind()
        else {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "provider turn-start bridge requires typed TurnStarted evidence"
                    .to_string(),
            });
        };
        let provider_binding = observation.binding();
        let session_id = provider_binding.session_id();
        let channel_id = provider_binding.channel_id();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let channel = channel_id.to_string();
        let runtime_id = state
            .live_execution_runtime_id_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "provider turn started before generated execution binding".to_string(),
            })?;
        let fence = state
            .live_execution_fence_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "provider turn has no generated fence binding".to_string(),
            })?;
        let generation = state
            .live_execution_generation_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "provider turn has no generated generation binding".to_string(),
            })?;
        if fence.0 != provider_binding.runtime_fence().get()
            || generation.0 != provider_binding.runtime_generation().get()
            || state.live_channel_session_by_channel.get(&channel) != Some(&session_id.to_string())
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "provider turn-start evidence is stale for the active execution binding"
                    .to_string(),
            });
        }
        let interaction_id = meerkat_core::InteractionId::new();
        let provider_turn_ref = turn.adapter_key().to_string();
        let runtime_binding = crate::live_execution::LiveDelegationRuntimeBinding::new(
            session_id.clone(),
            channel_id.clone(),
            crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
            fence.0,
            generation.0,
        );
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
                    channel_id: channel.clone(),
                    runtime_id: runtime_id.clone(),
                    fence_token: *fence,
                    generation: *generation,
                    interaction_id: interaction_id.to_string(),
                    provider_turn_ref: provider_turn_ref.clone(),
                },
                "ObserveLiveProviderTurnStarted",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        if effects.as_slice().iter().any(|effect| {
            matches!(
                effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveProviderTurnStarted {
                    channel_id: effect_channel,
                    interaction_id: effect_interaction,
                    provider_turn_ref: effect_turn,
                    ..
                } if effect_channel == &channel
                    && effect_interaction == &interaction_id.to_string()
                    && effect_turn == &provider_turn_ref
            )
        }) {
            // The start took the place of a turn the channel still recorded
            // as open: the machine abandoned that turn's interaction in the
            // same transition and says so with an effect of its own.
            let superseded_held_turn = effects.as_slice().iter().any(|effect| {
                matches!(
                    effect,
                    crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveHeldProviderTurnAbandoned {
                        channel_id: effect_channel,
                        superseding_interaction_id: effect_interaction,
                        superseding_provider_turn_ref: effect_turn,
                    } if effect_channel == &channel
                        && effect_interaction == &interaction_id.to_string()
                        && effect_turn == &provider_turn_ref
                )
            });
            // A started user turn starts the conversation: quiet history held
            // for it (guard `quiet_history_waits_for_the_conversation`) may
            // now be replayed, during this turn.
            self.request_live_context_drain(session_id, channel_id);
            Ok(LiveProviderTurnStartedAuthority {
                binding: runtime_binding,
                interaction_id,
                provider_turn_ref,
                superseded_held_turn,
            })
        } else {
            Err(RuntimeDriverError::Internal(
                "generated provider turn start emitted no matching authority".to_string(),
            ))
        }
    }

    /// Freeze one typed provider Assistant TurnStarted observation to the
    /// generated foreground correlation or a fresh provider-initiated
    /// interaction. Later user turns cannot rewrite the opaque output handle.
    #[cfg(feature = "live")]
    pub async fn observe_live_assistant_turn_started(
        &self,
        observation: &meerkat_live::LiveSidebandObservation,
    ) -> Result<LiveAssistantOutputHandle, RuntimeDriverError> {
        let meerkat_live::LiveSidebandObservationKind::TurnStarted {
            turn,
            role: meerkat_live::LiveSidebandTurnRole::Assistant,
        } = observation.kind()
        else {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "assistant turn-start bridge requires typed Assistant TurnStarted evidence"
                    .to_string(),
            });
        };
        let provider_binding = observation.binding();
        let session_id = provider_binding.session_id();
        let channel_id = provider_binding.channel_id();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let channel = channel_id.to_string();
        let runtime_id = state
            .live_execution_runtime_id_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "assistant turn started before generated execution binding".to_string(),
            })?;
        let fence = state
            .live_execution_fence_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "assistant turn has no generated fence binding".to_string(),
            })?;
        let generation = state
            .live_execution_generation_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "assistant turn has no generated generation binding".to_string(),
            })?;
        if fence.0 != provider_binding.runtime_fence().get()
            || generation.0 != provider_binding.runtime_generation().get()
            || state.live_channel_session_by_channel.get(&channel) != Some(&session_id.to_string())
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "assistant turn-start evidence is stale for the active execution binding"
                    .to_string(),
            });
        }
        let assistant_turn_ref = turn.adapter_key().to_string();
        tracing::debug!(
            runtime_binding_matches =
                state.live_execution_runtime_id_by_channel.get(&channel) == Some(runtime_id),
            fence_binding_matches = state
                .live_execution_fence_by_channel
                .get(&channel)
                .is_some_and(|value| value.0 == provider_binding.runtime_fence().get()),
            generation_binding_matches = state
                .live_execution_generation_by_channel
                .get(&channel)
                .is_some_and(|value| value.0 == provider_binding.runtime_generation().get()),
            foreground_interaction_exists = state
                .live_awaiting_assistant_interaction_by_channel
                .contains_key(&channel),
            assistant_turn_is_new = !state
                .live_assistant_interaction_by_turn
                .contains_key(&assistant_turn_ref)
                && !state
                    .live_assistant_turn_channel_by_ref
                    .contains_key(&assistant_turn_ref),
            "evaluating redacted live assistant-turn start guards"
        );
        let runtime_binding = crate::live_execution::LiveDelegationRuntimeBinding::new(
            session_id.clone(),
            channel_id.clone(),
            crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
            fence.0,
            generation.0,
        );
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ObserveLiveAssistantTurnStarted {
                    channel_id: channel.clone(),
                    runtime_id: runtime_id.clone(),
                    fence_token: *fence,
                    generation: *generation,
                    assistant_turn_ref: assistant_turn_ref.clone(),
                    candidate_interaction_id: meerkat_core::InteractionId::new().to_string(),
                },
                "ObserveLiveAssistantTurnStarted",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        let attribution = effects.as_slice().iter().find_map(|effect| {
            let crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveAssistantTurnStarted {
                channel_id: effect_channel,
                interaction_id,
                assistant_turn_ref: effect_turn,
                origin,
            } = effect
            else {
                return None;
            };
            (effect_channel == &channel && effect_turn == &assistant_turn_ref)
                .then_some((interaction_id.as_str(), *origin))
        });
        let (interaction_id, origin) = attribution
            .and_then(|(value, origin)| {
                value
                    .parse::<uuid::Uuid>()
                    .ok()
                    .map(|id| (meerkat_core::InteractionId(id), origin))
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "generated assistant turn start emitted no matching interaction authority"
                        .to_string(),
                )
            })?;
        let handle = LiveAssistantOutputHandle {
            binding: runtime_binding,
            interaction_id,
            origin,
            assistant_turn_ref,
            playback_segment: 0,
            output_id: uuid::Uuid::new_v4().to_string(),
            target: Arc::new(std::sync::Mutex::new(None)),
            terminal_reserved: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            terminal_consumed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        self.live_assistant_output_by_turn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                (
                    session_id.clone(),
                    channel_id.clone(),
                    handle.__assistant_turn_ref().to_string(),
                ),
                handle.clone(),
            );
        self.live_assistant_output_by_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(handle.output_id().to_string(), handle.clone());
        Ok(handle)
    }

    /// Resolve the generated assistant handle captured at the exact typed
    /// Assistant TurnStarted boundary.
    #[cfg(feature = "live")]
    pub fn live_assistant_output_handle_for_turn(
        &self,
        session_id: &meerkat_core::SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        assistant_turn_ref: &str,
    ) -> Option<LiveAssistantOutputHandle> {
        self.live_assistant_output_by_turn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(
                session_id.clone(),
                channel_id.clone(),
                assistant_turn_ref.to_string(),
            ))
            .cloned()
    }

    /// Read exact retained output identity for internal projection retry. This
    /// never reserves or restores the spent public output permission.
    #[cfg(feature = "live")]
    pub fn live_assistant_output_handle_for_target(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        response_id: &str,
        item_id: &str,
        content_index: u32,
    ) -> Option<LiveAssistantOutputHandle> {
        self.live_assistant_output_by_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .find(|handle| {
                handle.binding().session_id() == session_id
                    && handle.binding().channel_id() == channel_id
                    && handle.__target().is_some_and(|(response, item, index)| {
                        response == response_id && item == item_id && index == content_index
                    })
            })
            .cloned()
    }

    /// Advance only a session-sealed continuation (a snapshot cut or an
    /// observation-only unmeasured release). Provider grouping and the
    /// original foreground interaction remain unchanged.
    #[cfg(feature = "live")]
    pub async fn advance_live_assistant_playback_segment(
        &self,
        receipt: &meerkat_core::LiveAssistantPlaybackTruncationEvidence,
    ) -> Result<LiveAssistantOutputHandle, RuntimeDriverError> {
        if !receipt.continues_provider_group() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "playback continuation requires a session-sealed segment release"
                    .to_string(),
            });
        }
        let previous = self
            .live_assistant_output_handle_for_target(
                receipt.session_id(),
                receipt.channel_id(),
                receipt.response_id(),
                receipt.item_id(),
                receipt.content_index(),
            )
            .filter(|handle| handle.interaction_id() == receipt.interaction_id())
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "snapshot cut has no exact output custody".to_string(),
            })?;
        let binding = previous.binding();
        let (_, effects) = self.apply_session_dsl_input(
            receipt.session_id(),
            crate::meerkat_machine::dsl::MeerkatMachineInput::AdvanceLiveAssistantPlaybackSegment {
                channel_id: receipt.channel_id().to_string(),
                runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(binding.runtime_id()),
                fence_token: crate::meerkat_machine::dsl::FenceToken(binding.fence_token()),
                generation: crate::meerkat_machine::dsl::Generation(binding.generation()),
                assistant_turn_ref: previous.__assistant_turn_ref().to_string(),
                interaction_id: receipt.interaction_id().to_string(),
                previous_segment: previous.__playback_segment(),
            },
            "AdvanceLiveAssistantPlaybackSegment",
        ).await.map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        let segment = effects.as_slice().iter().find_map(|effect| {
            if let crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveAssistantPlaybackSegmentAdvanced {
                channel_id, interaction_id, assistant_turn_ref, segment,
            } = effect
                && channel_id == receipt.channel_id().as_str()
                && interaction_id == &receipt.interaction_id().to_string()
                && assistant_turn_ref == previous.__assistant_turn_ref()
            {
                Some(*segment)
            } else { None }
        }).ok_or_else(|| RuntimeDriverError::Internal(
            "playback segment advance emitted no exact authority".to_string(),
        ))?;
        if let Some(current) = self.live_assistant_output_handle_for_turn(
            receipt.session_id(),
            receipt.channel_id(),
            previous.__assistant_turn_ref(),
        ) && current.__playback_segment() == segment
        {
            return Ok(current);
        }
        let next = LiveAssistantOutputHandle {
            binding: previous.binding().clone(),
            interaction_id: previous.interaction_id(),
            origin: previous.origin(),
            assistant_turn_ref: previous.__assistant_turn_ref().to_string(),
            playback_segment: segment,
            output_id: uuid::Uuid::new_v4().to_string(),
            target: Arc::new(std::sync::Mutex::new(None)),
            terminal_reserved: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            terminal_consumed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        self.live_assistant_output_by_turn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                (
                    receipt.session_id().clone(),
                    receipt.channel_id().clone(),
                    next.__assistant_turn_ref().to_string(),
                ),
                next.clone(),
            );
        self.live_assistant_output_by_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(next.output_id().to_string(), next.clone());
        Ok(next)
    }

    #[cfg(feature = "live")]
    pub fn live_assistant_output_handle(
        &self,
        output_id: &str,
    ) -> Option<LiveAssistantOutputHandle> {
        self.live_assistant_output_by_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(output_id)
            .cloned()
    }

    /// Reserve one exact public output address for terminal dispatch.
    ///
    /// The reservation auto-releases on pre-acceptance failure. Only
    /// `commit_live_assistant_output_terminal` permanently consumes and
    /// removes the address after the terminal operation succeeds.
    #[cfg(feature = "live")]
    pub async fn reserve_live_assistant_output_handle(
        &self,
        session_id: &meerkat_core::SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        output_id: &str,
    ) -> Result<LiveAssistantOutputTerminalReservation, RuntimeDriverError> {
        let lifecycle_lease = self.acquire_live_open_lifecycle_lease(session_id).await?;
        let handle = self
            .live_assistant_output_by_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(output_id)
            .cloned()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "assistant output handle is stale or already consumed".to_string(),
            })?;
        if handle.binding().session_id() != session_id
            || handle.binding().channel_id() != channel_id
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "assistant output handle does not belong to this channel".to_string(),
            });
        }
        let current = self
            .live_delegation_runtime_binding(session_id, channel_id)
            .await
            .map_err(|_| RuntimeDriverError::ValidationFailed {
                reason: "assistant output handle has no current generated channel binding"
                    .to_string(),
            })?;
        if &current != handle.binding() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "assistant output handle belongs to a stale channel incarnation"
                    .to_string(),
            });
        }
        handle
            .__reserve_for_playback_terminal(
                handle.binding(),
                handle.interaction_id(),
                handle.__assistant_turn_ref(),
            )
            .map_err(|error| RuntimeDriverError::ValidationFailed {
                reason: error.to_string(),
            })?;
        Ok(LiveAssistantOutputTerminalReservation {
            handle,
            finalized: false,
            _lifecycle_lease: lifecycle_lease,
        })
    }

    /// Permanently consume a reserved output only after its exact terminal
    /// operation has succeeded.
    #[cfg(feature = "live")]
    pub fn commit_live_assistant_output_terminal(
        &self,
        reservation: LiveAssistantOutputTerminalReservation,
    ) -> Result<LiveAssistantOutputHandle, RuntimeDriverError> {
        let handle =
            reservation
                .commit()
                .map_err(|error| RuntimeDriverError::ValidationFailed {
                    reason: error.to_string(),
                })?;
        let output_id = handle.output_id().to_string();
        let session_id = handle.binding().session_id().clone();
        let channel_id = handle.binding().channel_id().clone();
        self.live_assistant_output_by_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&output_id);
        let mut by_turn = self
            .live_assistant_output_by_turn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = (
            session_id,
            channel_id,
            handle.__assistant_turn_ref().to_string(),
        );
        if by_turn
            .get(&key)
            .is_some_and(|current| current.output_id() == output_id)
        {
            by_turn.remove(&key);
        }
        Ok(handle)
    }

    /// Accepted but unsettled reports cannot be issued again by the caller.
    /// Retain their exact target so the projection owner can retry its receipt.
    #[cfg(feature = "live")]
    pub fn retain_live_assistant_output_terminal(
        &self,
        reservation: LiveAssistantOutputTerminalReservation,
    ) -> Result<(), RuntimeDriverError> {
        reservation
            .commit()
            .map(|_| ())
            .map_err(|error| RuntimeDriverError::ValidationFailed {
                reason: error.to_string(),
            })
    }

    /// Retire every generated assistant-output handle of `channel_id`. While
    /// a [`LiveAssistantOutputRetirementHold`] exists for the channel the
    /// retirement waits, and runs when the last hold ends.
    #[cfg(feature = "live")]
    pub fn retire_live_assistant_output_handles(
        &self,
        session_id: &meerkat_core::SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) {
        let held = {
            let mut holds = self
                .live_assistant_output_retirement_holds
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match holds.get_mut(&(session_id.clone(), channel_id.clone())) {
                Some(entry) => {
                    entry.retirement_requested = true;
                    true
                }
                None => false,
            }
        };
        if !held {
            self.retire_live_assistant_output_handles_now(session_id, channel_id);
        }
    }

    /// Keep `channel_id`'s generated assistant-output handles addressable
    /// until the returned hold ends (see [`LiveAssistantOutputRetirementHold`]).
    #[cfg(feature = "live")]
    pub fn hold_live_assistant_output_handles(
        &self,
        session_id: &meerkat_core::SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) -> LiveAssistantOutputRetirementHold {
        self.live_assistant_output_retirement_holds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry((session_id.clone(), channel_id.clone()))
            .or_default()
            .holds += 1;
        LiveAssistantOutputRetirementHold {
            machine: self.clone(),
            session_id: session_id.clone(),
            channel_id: channel_id.clone(),
        }
    }

    /// One hold ended; the last one runs a retirement requested meanwhile.
    #[cfg(feature = "live")]
    pub(super) fn end_live_assistant_output_retirement_hold(
        &self,
        session_id: &meerkat_core::SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) {
        let retire = {
            let mut holds = self
                .live_assistant_output_retirement_holds
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let key = (session_id.clone(), channel_id.clone());
            match holds.get_mut(&key) {
                Some(entry) if entry.holds > 1 => {
                    entry.holds -= 1;
                    false
                }
                Some(_) => holds
                    .remove(&key)
                    .is_some_and(|entry| entry.retirement_requested),
                None => false,
            }
        };
        if retire {
            self.retire_live_assistant_output_handles_now(session_id, channel_id);
        }
    }

    #[cfg(feature = "live")]
    fn retire_live_assistant_output_handles_now(
        &self,
        session_id: &meerkat_core::SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) {
        let retired_ids = {
            let mut by_turn = self
                .live_assistant_output_by_turn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let keys = by_turn
                .keys()
                .filter(|(session, channel, _)| session == session_id && channel == channel_id)
                .cloned()
                .collect::<Vec<_>>();
            keys.into_iter()
                .filter_map(|key| {
                    by_turn
                        .remove(&key)
                        .map(|handle| handle.output_id().to_string())
                })
                .collect::<Vec<_>>()
        };
        let mut by_id = self
            .live_assistant_output_by_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for output_id in retired_ids {
            by_id.remove(&output_id);
        }
        by_id.retain(|_, handle| {
            handle.binding().session_id() != session_id
                || handle.binding().channel_id() != channel_id
        });
    }

    /// Complete only the exact typed provider turn previously joined to its
    /// machine-minted InteractionId.
    #[cfg(feature = "live")]
    pub async fn observe_live_provider_turn_finished(
        &self,
        observation: &meerkat_live::LiveSidebandObservation,
    ) -> Result<LiveProviderTurnFinishedAuthority, RuntimeDriverError> {
        let meerkat_live::LiveSidebandObservationKind::TurnFinished {
            turn,
            role: meerkat_live::LiveSidebandTurnRole::User,
            ..
        } = observation.kind()
        else {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "provider turn-finish bridge requires typed TurnFinished evidence"
                    .to_string(),
            });
        };
        let provider_binding = observation.binding();
        let session_id = provider_binding.session_id();
        let channel_id = provider_binding.channel_id();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let channel = channel_id.to_string();
        let runtime_id = state
            .live_execution_runtime_id_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "provider turn finished without generated execution binding".to_string(),
            })?;
        let fence = state
            .live_execution_fence_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "provider turn finish has no generated fence binding".to_string(),
            })?;
        let generation = state
            .live_execution_generation_by_channel
            .get(&channel)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "provider turn finish has no generated generation binding".to_string(),
            })?;
        if fence.0 != provider_binding.runtime_fence().get()
            || generation.0 != provider_binding.runtime_generation().get()
            || state.live_channel_session_by_channel.get(&channel) != Some(&session_id.to_string())
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "provider turn-finish evidence is stale for the active execution binding"
                    .to_string(),
            });
        }
        let provider_turn_ref = turn.adapter_key().to_string();
        let runtime_binding = crate::live_execution::LiveDelegationRuntimeBinding::new(
            session_id.clone(),
            channel_id.clone(),
            crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
            fence.0,
            generation.0,
        );
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::CompleteLiveInteraction {
                    channel_id: channel.clone(),
                    runtime_id: runtime_id.clone(),
                    fence_token: *fence,
                    generation: *generation,
                    provider_turn_ref: provider_turn_ref.clone(),
                },
                "CompleteLiveInteraction",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            let crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveProviderTurnFinished {
                channel_id: effect_channel,
                interaction_id,
                provider_turn_ref: effect_turn,
                ..
            } = effect
            else {
                continue;
            };
            if effect_channel != &channel || effect_turn != &provider_turn_ref {
                return Err(RuntimeDriverError::Internal(
                    "generated provider turn finish effect did not match exact evidence"
                        .to_string(),
                ));
            }
            let interaction_id = uuid::Uuid::parse_str(interaction_id)
                .map(meerkat_core::InteractionId)
                .map_err(|_| {
                    RuntimeDriverError::Internal(
                        "generated provider turn finish carried an invalid InteractionId"
                            .to_string(),
                    )
                })?;
            // A finished user turn is the boundary rows held behind it wait
            // for (guard `safe_provider_turn_boundary`), including runtime
            // work output committed after a seeded channel's seed: this
            // transition, never an input delta, releases them.
            self.request_live_context_drain(session_id, channel_id);
            return Ok(LiveProviderTurnFinishedAuthority {
                binding: runtime_binding,
                interaction_id,
                provider_turn_ref,
            });
        }
        Err(RuntimeDriverError::Internal(
            "generated provider turn finish emitted no matching authority".to_string(),
        ))
    }

    /// Test observation of live-context outbox custody for `session_id`:
    /// the generated queued cursors, the runtime-held queued cursors, and the
    /// channel's bound context cursor.
    #[cfg(all(feature = "test-support", feature = "live"))]
    #[doc(hidden)]
    pub async fn __test_live_context_outbox_custody(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) -> Option<(Vec<u64>, Vec<u64>, Option<u64>)> {
        let state = self.session_dsl_state(session_id).await.ok()?;
        let mut generated: Vec<u64> = state
            .live_context_queued_append_by_cursor
            .keys()
            .copied()
            .collect();
        generated.sort_unstable();
        let mut runtime: Vec<u64> = self
            .shared
            .live_context_queued_rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .filter(|(row_session, _)| row_session == session_id)
            .map(|(_, cursor)| *cursor)
            .collect();
        runtime.sort_unstable();
        let cursor = state
            .live_context_cursor_by_channel
            .get(&channel_id.to_string())
            .copied();
        Some((generated, runtime, cursor))
    }

    /// Admit the interaction and its exact actionable delegation join.
    pub async fn admit_live_delegation(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveUserTurnCorrelation,
        >,
        provisional: &meerkat_core::ProvisionalLiveHandoff,
    ) -> Result<(), RuntimeDriverError> {
        let session_id = binding.session_id();
        let correlation = operation.domain_correlation();
        if correlation.channel_id() != binding.channel_id()
            || provisional.correlation() != correlation
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation admission does not match the exact runtime binding"
                    .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AdmitLiveDelegation {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    provider_turn_correlation: correlation.provider().user_turn_id().to_string(),
                    delegation_identity_present: true,
                    actionable_input_present: !provisional.executor_input().trim().is_empty(),
                    exact_join: true,
                },
                "AdmitLiveDelegationForProviderTurn",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        let admitted = effects.as_slice().iter().any(|effect| matches!(
            effect,
            crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationAdmitted {
                operation_id,
                interaction_id,
                ..
            } if operation_id == &crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id())
                && interaction_id == &correlation.interaction_id().to_string()
        ));
        if admitted {
            Ok(())
        } else {
            Err(RuntimeDriverError::Internal(
                "generated live delegation admission emitted no matching effect".to_string(),
            ))
        }
    }

    /// Admit only the delegation join when a generated supersession transition
    /// already admitted the replacement interaction atomically.
    pub async fn admit_live_delegation_for_active_interaction(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveUserTurnCorrelation,
        >,
        provisional: &meerkat_core::ProvisionalLiveHandoff,
    ) -> Result<(), RuntimeDriverError> {
        let session_id = binding.session_id();
        let correlation = operation.domain_correlation();
        if correlation.channel_id() != binding.channel_id()
            || provisional.correlation() != correlation
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation replacement does not match the exact runtime binding"
                    .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AdmitLiveDelegation {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    provider_turn_correlation: correlation.provider().user_turn_id().to_string(),
                    delegation_identity_present: true,
                    actionable_input_present: !provisional.executor_input().trim().is_empty(),
                    exact_join: true,
                },
                "AdmitLiveDelegationAfterSupersession",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        if effects.as_slice().iter().any(|effect| matches!(
            effect,
            crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationAdmitted {
                operation_id,
                ..
            } if operation_id == &crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id())
        )) {
            Ok(())
        } else {
            Err(RuntimeDriverError::Internal(
                "generated replacement delegation admission emitted no matching effect".to_string(),
            ))
        }
    }

    /// Test fixture: bind a channel without pre-admitting any provider turn.
    #[cfg(all(feature = "test-support", feature = "live"))]
    #[doc(hidden)]
    pub async fn __test_open_live_delegation_channel(
        &self,
        session_id: &SessionId,
    ) -> Result<crate::live_execution::LiveDelegationRuntimeBinding, RuntimeDriverError> {
        use crate::meerkat_machine::dsl as mm;

        let invalid = |reason| RuntimeDriverError::ValidationFailed { reason };
        let state = self
            .session_dsl_state(session_id)
            .await
            .map_err(|error| invalid(error.to_string()))?;
        let runtime_id = state
            .active_runtime_id
            .ok_or_else(|| invalid("fixture requires a real member runtime".to_string()))?;
        let fence_token = state
            .active_fence_token
            .ok_or_else(|| invalid("fixture requires a member fence".to_string()))?;
        let generation = state
            .active_runtime_generation
            .ok_or_else(|| invalid("fixture requires a member generation".to_string()))?;
        let channel_id = if let Some(channel_id) = state
            .live_active_channel_by_session
            .get(&session_id.to_string())
        {
            meerkat_core::LiveChannelId::new(channel_id.clone())
        } else {
            let channel_id = meerkat_core::LiveChannelId::new(uuid::Uuid::new_v4().to_string());
            self.resolve_live_open_admission(
                session_id,
                &channel_id,
                &meerkat_core::SessionLlmIdentity {
                    model: "gpt-live-1".to_string(),
                    provider: meerkat_core::Provider::OpenAI,
                    self_hosted_server_id: None,
                    provider_params: None,
                    auth_binding: None,
                },
            )
            .await?;
            self.apply_session_dsl_input(
                session_id,
                mm::MeerkatMachineInput::BindLiveExecutionChannel {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                    runtime_id: runtime_id.clone(),
                    fence_token,
                    generation,
                    canonical_seed_cursor: 0,
                },
                "test:BindLiveExecutionChannel",
            )
            .await
            .map_err(invalid)?;
            channel_id
        };
        self.live_delegation_runtime_binding(session_id, &channel_id)
            .await
    }

    /// Bind the actual generated experimental context path for owner tests.
    #[cfg(all(feature = "test-support", feature = "live"))]
    #[doc(hidden)]
    pub async fn __test_open_live_context_channel(
        &self,
        session_id: &SessionId,
        canonical_seed_cursor: u64,
    ) -> Result<crate::live_execution::LiveDelegationRuntimeBinding, RuntimeDriverError> {
        self.__test_open_live_context_channel_with_member_turn_reasoning(
            session_id,
            canonical_seed_cursor,
            None,
        )
        .await
    }

    /// [`Self::__test_open_live_context_channel`] with the open sealing a
    /// member-turn reasoning preference.
    #[cfg(all(feature = "test-support", feature = "live"))]
    #[doc(hidden)]
    pub async fn __test_open_live_context_channel_with_member_turn_reasoning(
        &self,
        session_id: &SessionId,
        canonical_seed_cursor: u64,
        member_turn_reasoning: Option<
            meerkat_core::lifecycle::run_primitive::RequestReasoningPreference,
        >,
    ) -> Result<crate::live_execution::LiveDelegationRuntimeBinding, RuntimeDriverError> {
        use crate::meerkat_machine::dsl as mm;
        let channel_id = meerkat_core::LiveChannelId::new(uuid::Uuid::new_v4().to_string());
        self.resolve_live_open_admission_with_member_turn_reasoning(
            session_id,
            &channel_id,
            &meerkat_core::SessionLlmIdentity {
                model: "gpt-live-1".to_string(),
                provider: meerkat_core::Provider::OpenAI,
                self_hosted_server_id: None,
                provider_params: None,
                auth_binding: None,
            },
            member_turn_reasoning,
        )
        .await?;
        self.resolve_live_execution_mode_admission(
            session_id,
            &channel_id,
            "test-client-context",
            meerkat_core::LiveExecutionMode::ClientContext,
            meerkat_core::LiveExecutionCapabilities {
                function_bridge: false,
                client_context: true,
            },
        )
        .await?;
        let staged = self
            .stage_experimental_live_execution(session_id, &channel_id, canonical_seed_cursor)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let invalid = || RuntimeDriverError::ValidationFailed {
            reason: "context fixture requires real runtime binding".to_string(),
        };
        let runtime_id = state.active_runtime_id.ok_or_else(invalid)?;
        let fence_token = state.active_fence_token.ok_or_else(invalid)?;
        let generation = state.active_runtime_generation.ok_or_else(invalid)?;
        self.apply_session_dsl_input(
            session_id,
            mm::MeerkatMachineInput::RegisterLivePlaybackOwner {
                session_id: session_id.to_string(),
                channel_id: channel_id.to_string(),
                runtime_id: runtime_id.clone(),
                fence_token,
                generation,
                owner_id: "test-context-owner".to_string(),
                readiness_id: "test-context-ready".to_string(),
                pending_receipt: staged.pending_receipt().to_string(),
            },
            "test:RegisterLivePlaybackOwner",
        )
        .await
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.apply_session_dsl_input(
            session_id,
            mm::MeerkatMachineInput::RecordLiveWebrtcAnswerAcceptedAndBindExecution {
                session_id: session_id.to_string(),
                channel_id: channel_id.to_string(),
                answer_observation_sequence: 1,
                runtime_id,
                fence_token,
                generation,
                canonical_seed_cursor,
                activation_receipt: "test-context-activation".to_string(),
            },
            "test:RecordLiveWebrtcAnswerAcceptedAndBindExecution",
        )
        .await
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.live_delegation_runtime_binding(session_id, &channel_id)
            .await
    }

    /// Test fixture: admit one function-bridge operation on an already bound
    /// live channel, confirm its final input and authorize its execution
    /// start, so the caller can commit and recover its terminal.
    #[cfg(all(feature = "test-support", feature = "live"))]
    #[doc(hidden)]
    pub async fn __test_admit_started_live_bridge_operation(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
        provider_turn_ref: &str,
        request: &str,
    ) -> Result<crate::live_execution::LiveBridgeOperationAdmission, RuntimeDriverError> {
        use crate::meerkat_machine::dsl as mm;
        let invalid = |reason: String| RuntimeDriverError::ValidationFailed { reason };
        let session_id = binding.session_id();
        let channel_id = binding.channel_id().clone();
        let runtime_id = mm::AgentRuntimeId::from_domain(binding.runtime_id());
        let fence_token = mm::FenceToken(binding.fence_token());
        let generation = mm::Generation(binding.generation());
        let interaction_id = meerkat_core::InteractionId::new();
        self.apply_session_dsl_input(
            session_id,
            mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
                channel_id: channel_id.to_string(),
                runtime_id: runtime_id.clone(),
                fence_token,
                generation,
                interaction_id: interaction_id.to_string(),
                provider_turn_ref: provider_turn_ref.to_string(),
            },
            "test:ObserveLiveProviderTurnStarted",
        )
        .await
        .map_err(invalid)?;
        let provider = meerkat_core::LiveBridgeProviderCorrelation::new(
            provider_turn_ref,
            format!("{provider_turn_ref}:delegation"),
            format!("{provider_turn_ref}:call"),
        )
        .map_err(|error| invalid(error.to_string()))?;
        let correlation =
            meerkat_core::LiveBridgeOperationCorrelation::new(channel_id, interaction_id, provider)
                .map_err(|error| invalid(error.to_string()))?;
        let canonical_context_revision = meerkat_core::Session::with_id(session_id.clone())
            .canonical_context_revision()
            .map_err(|error| invalid(error.to_string()))?;
        let request_digest = meerkat_core::LiveBridgeRequestDigest::derive(request)
            .map_err(|error| invalid(error.to_string()))?;
        let admission = self
            .admit_live_bridge_operation(
                session_id,
                correlation,
                "test-durable-member",
                &canonical_context_revision,
                request_digest,
                None,
            )
            .await?;
        let correlation = admission.operation().domain_correlation();
        self.apply_session_dsl_input(
            session_id,
            mm::MeerkatMachineInput::ConfirmLiveBridgeFinalInput {
                channel_id: correlation.channel_id().to_string(),
                runtime_id,
                fence_token,
                generation,
                interaction_id: correlation.interaction_id().to_string(),
                operation_id: mm::OperationId::from_domain(admission.operation().operation_id()),
                provider_turn_ref: correlation.provider().provider_turn_ref().to_string(),
            },
            "test:ConfirmLiveBridgeFinalInput",
        )
        .await
        .map_err(invalid)?;
        self.persist_live_bridge_recovery_state(session_id, "test:ConfirmLiveBridgeFinalInput")
            .await?;
        self.authorize_live_bridge_execution_start(&admission)
            .await?;
        Ok(admission)
    }

    /// Retire a transport-free context fixture through generated close.
    #[cfg(all(any(test, feature = "test-support"), feature = "live"))]
    #[doc(hidden)]
    pub async fn __test_close_live_context_channel(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
    ) -> Result<(), RuntimeDriverError> {
        self.commit_live_close_closed(binding.session_id(), &binding.channel_id().to_string(), 1)
            .await?;
        Ok(())
    }

    /// Admit a provisional user delegation without assuming that the separate
    /// session transcript owner has committed its final input.
    #[cfg(all(feature = "test-support", feature = "live"))]
    #[doc(hidden)]
    pub async fn __test_begin_live_delegation(
        &self,
        session_id: &SessionId,
        task: &str,
    ) -> Result<
        (
            meerkat_core::ExactOperationIdentity<meerkat_core::LiveUserTurnCorrelation>,
            meerkat_core::ProvisionalLiveHandoff,
        ),
        RuntimeDriverError,
    > {
        use crate::meerkat_machine::dsl as mm;
        let invalid = |reason| RuntimeDriverError::ValidationFailed { reason };
        let binding = self.__test_open_live_delegation_channel(session_id).await?;
        let channel_id = binding.channel_id();
        let runtime_id = mm::AgentRuntimeId::from_domain(binding.runtime_id());
        let fence_token = mm::FenceToken::from_domain(binding.fence_token());
        let generation = mm::Generation::from_domain(binding.generation());
        let interaction_id = meerkat_core::InteractionId::new();
        let provider_turn = uuid::Uuid::new_v4().to_string();
        let correlation = meerkat_core::LiveUserTurnCorrelation::new(
            channel_id.clone(),
            interaction_id,
            meerkat_core::OpaqueProviderCorrelation::new("test-delegation", provider_turn.clone())
                .map_err(|error| invalid(error.to_string()))?,
        )
        .map_err(|error| invalid(error.to_string()))?;
        let operation = meerkat_core::ExactOperationIdentity::for_domain(
            meerkat_core::OperationId::new(),
            correlation.clone(),
        );
        let provisional = meerkat_core::ProvisionalLiveHandoff::new(
            correlation,
            task,
            meerkat_core::LiveHandoffInputProvenance::ProvisionalTranscriptSnapshot,
        )
        .map_err(|error| invalid(error.to_string()))?;
        self.apply_session_dsl_input(
            session_id,
            mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
                channel_id: channel_id.to_string(),
                runtime_id: runtime_id.clone(),
                fence_token,
                generation,
                interaction_id: interaction_id.to_string(),
                provider_turn_ref: provider_turn.clone(),
            },
            "test:ObserveLiveProviderTurnStarted",
        )
        .await
        .map_err(invalid)?;
        self.admit_live_delegation(&binding, &operation, &provisional)
            .await?;
        Ok((operation, provisional))
    }

    /// Fixture for tests that do not exercise the separate transcript owner.
    #[cfg(all(feature = "test-support", feature = "live"))]
    #[doc(hidden)]
    pub async fn __test_admit_confirmed_live_delegation(
        &self,
        session_id: &SessionId,
        worker_identity: &str,
        worker_ownership: crate::live_execution::LiveDelegationWorkerOwnership,
        task: &str,
    ) -> Result<crate::live_execution::LiveDelegationExecutionAdmission, RuntimeDriverError> {
        use crate::live_execution::LiveHandoffReconciliationReceipt;
        use crate::meerkat_machine::dsl as mm;
        let invalid = |reason| RuntimeDriverError::ValidationFailed { reason };
        let (operation, provisional) = self.__test_begin_live_delegation(session_id, task).await?;
        let correlation = operation.domain_correlation();
        let channel_id = correlation.channel_id();
        let interaction_id = correlation.interaction_id();
        let provider_turn = correlation.provider().user_turn_id().to_string();
        let binding = self
            .live_delegation_runtime_binding(session_id, channel_id)
            .await?;
        let runtime_id = mm::AgentRuntimeId::from_domain(binding.runtime_id());
        let fence_token = mm::FenceToken::from_domain(binding.fence_token());
        let generation = mm::Generation::from_domain(binding.generation());
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                mm::MeerkatMachineInput::ReconcileLiveDelegationTranscript {
                    channel_id: channel_id.to_string(),
                    runtime_id,
                    fence_token,
                    generation,
                    interaction_id: interaction_id.to_string(),
                    operation_id: mm::OperationId::from_domain(operation.operation_id()),
                    provider_turn_correlation: provider_turn,
                    final_transcript_committed: true,
                    normalized_digest_matches: true,
                },
                "test:ReconcileLiveDelegationTranscript",
            )
            .await
            .map_err(invalid)?;
        let mut reconciliation = None;
        for effect in effects.as_slice() {
            if let Some(receipt) = LiveHandoffReconciliationReceipt::from_generated_effect(
                session_id,
                &operation,
                &provisional,
                meerkat_core::LiveHandoffReconciliation::Confirmed,
                effect,
            )
            .map_err(|error| invalid(error.to_string()))?
            {
                reconciliation = Some(receipt);
            }
        }
        let reconciliation = reconciliation
            .ok_or_else(|| invalid("fixture reconciliation effect missing".to_string()))?;
        let admission = self
            .authorize_live_delegation_worker_start_with_ownership(
                session_id,
                binding.runtime_id(),
                binding.fence_token(),
                binding.generation(),
                &operation,
                &provisional,
                worker_identity,
                worker_ownership,
            )
            .await?;
        let consequential = self
            .authorize_live_consequential_effect(
                session_id,
                binding.runtime_id(),
                binding.fence_token(),
                binding.generation(),
                &operation,
                &reconciliation,
            )
            .await?;
        admission
            .release_tool_execution(&consequential)
            .map_err(|error| invalid(error.to_string()))?;
        Ok(admission)
    }

    /// End only the fixture's user provider turn; this never settles assistant
    /// playback or invents an assistant final.
    #[cfg(all(feature = "test-support", feature = "live"))]
    #[doc(hidden)]
    pub async fn __test_finish_live_delegation_provider_turn(
        &self,
        admission: &crate::live_execution::LiveDelegationExecutionAdmission,
    ) -> Result<(), RuntimeDriverError> {
        use crate::meerkat_machine::dsl as mm;
        let correlation = admission.operation().domain_correlation();
        let binding = self
            .live_delegation_runtime_binding(admission.session_id(), correlation.channel_id())
            .await?;
        self.apply_session_dsl_input(
            admission.session_id(),
            mm::MeerkatMachineInput::CompleteLiveInteraction {
                channel_id: correlation.channel_id().to_string(),
                runtime_id: mm::AgentRuntimeId::from_domain(binding.runtime_id()),
                fence_token: mm::FenceToken::from_domain(binding.fence_token()),
                generation: mm::Generation::from_domain(binding.generation()),
                provider_turn_ref: correlation.provider().user_turn_id().to_string(),
            },
            "test:CompleteLiveInteraction",
        )
        .await
        .map(|_| ())
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })
    }

    /// Bind and authorize the durable worker for one exact admitted delegation.
    #[allow(clippy::too_many_arguments)]
    pub async fn authorize_live_delegation_worker_start(
        &self,
        session_id: &SessionId,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveUserTurnCorrelation,
        >,
        provisional: &meerkat_core::ProvisionalLiveHandoff,
        worker_identity: &str,
    ) -> Result<crate::live_execution::LiveDelegationExecutionAdmission, RuntimeDriverError> {
        self.authorize_live_delegation_worker_start_with_ownership(
            session_id,
            runtime_id,
            fence_token,
            generation,
            operation,
            provisional,
            worker_identity,
            crate::live_execution::LiveDelegationWorkerOwnership::OwnedMember,
        )
        .await
    }

    /// Authorize a worker while retaining its member-lifecycle custody in the
    /// generated durable operation. Existing members are never retired by the
    /// delegation executor, including after restart under a different policy.
    #[allow(clippy::too_many_arguments)]
    pub async fn authorize_live_delegation_worker_start_with_ownership(
        &self,
        session_id: &SessionId,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveUserTurnCorrelation,
        >,
        provisional: &meerkat_core::ProvisionalLiveHandoff,
        worker_identity: &str,
        worker_ownership: crate::live_execution::LiveDelegationWorkerOwnership,
    ) -> Result<crate::live_execution::LiveDelegationExecutionAdmission, RuntimeDriverError> {
        let correlation = operation.domain_correlation();
        if provisional.correlation() != correlation || worker_identity.is_empty() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live worker start does not match the exact admitted operation".to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveDelegationWorkerStart {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(runtime_id),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id()),
                    provider_turn_correlation: correlation.provider().user_turn_id().to_string(),
                    worker_identity: worker_identity.to_string(),
                    worker_ownership,
                },
                "AuthorizeLiveDelegationWorkerStart",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(admission) =
                crate::live_execution::LiveDelegationExecutionAdmission::from_generated_effect(
                    session_id,
                    operation,
                    provisional,
                    worker_identity,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                #[cfg(feature = "live")]
                self.persist_live_bridge_recovery_state(
                    session_id,
                    "AuthorizeLiveDelegationWorkerStart",
                )
                .await?;
                return Ok(admission);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated worker start authorization emitted no matching effect".to_string(),
        ))
    }

    /// Resolve the shell's mechanical worker-start attempt.
    pub async fn resolve_live_delegation_worker_start(
        &self,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        admission: &crate::live_execution::LiveDelegationExecutionAdmission,
        started: bool,
    ) -> Result<(), RuntimeDriverError> {
        let session_id = admission.session_id();
        let operation = admission.operation();
        let correlation = operation.domain_correlation();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        if !live_delegation_worker_start_binding_admits(
            &state,
            runtime_id,
            fence_token,
            generation,
            operation,
            admission.worker_identity(),
        ) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "worker start resolution has a stale exact binding".to_string(),
            });
        }
        let phase = state
            .live_delegation_worker_phase_by_operation
            .get(&operation_id)
            .copied()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live delegation worker start has no generated phase".to_string(),
            })?;
        let already_committed = if started {
            matches!(
                phase,
                crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Running
                    | crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::CancelAuthorized
                    | crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Terminal
                    | crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::RetirementAuthorized
                    | crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Retired
            )
        } else {
            matches!(
                phase,
                crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Failed
                    | crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::RetirementAuthorized
                    | crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Retired
            ) && !state
                .live_delegation_worker_terminal_by_operation
                .contains_key(&operation_id)
        };
        if already_committed {
            #[cfg(feature = "live")]
            self.persist_live_bridge_recovery_state(
                session_id,
                "ResolveLiveDelegationWorkerStart:replay",
            )
            .await?;
            if !started {
                admission.close_tool_execution_after_generated_terminal();
            }
            return Ok(());
        }
        if phase != crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::StartAuthorized {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation worker start resolution conflicts with committed generated state"
                    .to_string(),
            });
        }
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(runtime_id),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id()),
                    worker_identity: admission.worker_identity().to_string(),
                    started,
                },
                "ResolveLiveDelegationWorkerStart",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        let matched = effects.as_slice().iter().any(|effect| matches!(
            effect,
            crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationWorkerStartResolved {
                operation_id,
                worker_identity,
                started: observed,
                ..
            } if operation_id == &crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id())
                && worker_identity == admission.worker_identity()
                && observed == &started
        ));
        if matched {
            if !started {
                admission.close_tool_execution_after_generated_terminal();
            }
            #[cfg(feature = "live")]
            self.persist_live_bridge_recovery_state(session_id, "ResolveLiveDelegationWorkerStart")
                .await?;
            Ok(())
        } else {
            Err(RuntimeDriverError::Internal(
                "generated worker start resolution emitted no matching effect".to_string(),
            ))
        }
    }

    /// Read the generated phase for one exact worker and runtime incarnation.
    /// Cleanup coordinators use this after a fallible publication attempt to
    /// distinguish retryable pre-commit state from an already committed edge.
    pub async fn live_delegation_worker_phase_for_exact_binding(
        &self,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        admission: &crate::live_execution::LiveDelegationExecutionAdmission,
    ) -> Result<crate::meerkat_machine::dsl::LiveDelegationWorkerPhase, RuntimeDriverError> {
        let operation = admission.operation();
        let channel = operation.domain_correlation().channel_id().to_string();
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        let state = self
            .session_dsl_state(admission.session_id())
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            })?;
        if state.live_execution_runtime_id_by_channel.get(&channel)
            != Some(&crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                runtime_id,
            ))
            || state
                .live_execution_fence_by_channel
                .get(&channel)
                .map(|value| value.0)
                != Some(fence_token)
            || state
                .live_execution_generation_by_channel
                .get(&channel)
                .map(|value| value.0)
                != Some(generation)
            || state
                .live_delegation_worker_identity_by_operation
                .get(&operation_id)
                .map(String::as_str)
                != Some(admission.worker_identity())
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation worker phase has a stale exact binding".to_string(),
            });
        }
        state
            .live_delegation_worker_phase_by_operation
            .get(&operation_id)
            .copied()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live delegation worker phase is absent".to_string(),
            })
    }

    /// Authorize cancellation after transcript reconciliation reached a
    /// machine-derived negative terminal classification.
    pub async fn authorize_live_delegation_transcript_cancellation(
        &self,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        admission: &crate::live_execution::LiveDelegationExecutionAdmission,
    ) -> Result<crate::live_execution::LiveDelegationCancellationAuthority, RuntimeDriverError>
    {
        let session_id = admission.session_id();
        let operation = admission.operation();
        let correlation = operation.domain_correlation();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveDelegationTranscriptTerminalCancellation {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(runtime_id),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id()),
                    worker_identity: admission.worker_identity().to_string(),
                },
                "AuthorizeLiveDelegationTranscriptTerminalCancellation",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        #[cfg(feature = "live")]
        self.persist_live_bridge_recovery_state(
            session_id,
            "AuthorizeLiveDelegationTranscriptTerminalCancellation",
        )
        .await?;
        self.live_delegation_cancellation_authority_from_effects(admission, &effects)
    }

    /// Abandon one active live delegation and return the generated total
    /// cancellation classification. The tool gate closes only after the exact
    /// generated lifecycle effect.
    pub async fn abandon_live_delegation(
        &self,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        admission: &crate::live_execution::LiveDelegationExecutionAdmission,
    ) -> Result<crate::live_execution::LiveDelegationCancellationDirective, RuntimeDriverError>
    {
        let session_id = admission.session_id();
        let operation = admission.operation();
        let correlation = operation.domain_correlation();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        if !live_delegation_worker_binding_matches(
            &state,
            runtime_id,
            fence_token,
            generation,
            operation,
            admission.worker_identity(),
        ) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "worker abandonment has a stale exact binding".to_string(),
            });
        }
        if state
            .live_delegation_worker_phase_by_operation
            .get(&operation_id)
            == Some(&crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::CancelAuthorized)
            && state
                .live_delegation_cancellation_reason_by_operation
                .get(&operation_id)
                == Some(&crate::meerkat_machine::dsl::LiveDelegationCancellationReason::Abandoned)
        {
            admission.close_tool_execution_after_generated_terminal();
            #[cfg(feature = "live")]
            self.persist_live_bridge_recovery_state(
                session_id,
                "AbandonLiveInteractionWithDelegationCancellation:replay",
            )
            .await?;
            return Ok(
                crate::live_execution::LiveDelegationCancellationDirective::CancellationAuthorized(
                    crate::live_execution::LiveDelegationCancellationAuthority::from_recovered_generated_state(
                        session_id,
                        operation,
                        admission.worker_identity(),
                        crate::live_execution::LiveDelegationCancellationReason::Abandoned,
                    ),
                ),
            );
        }
        if matches!(
            state
                .live_delegation_worker_phase_by_operation
                .get(&operation_id),
            Some(
                crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Terminal
                    | crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::RetirementAuthorized
                    | crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Retired
                    | crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Failed
            )
        ) {
            admission.close_tool_execution_after_generated_terminal();
            return Ok(
                crate::live_execution::LiveDelegationCancellationDirective::NoCancellationRequired(
                    crate::live_execution::LiveDelegationNoCancellationReceipt::from_recovered_generated_state(operation),
                ),
            );
        }
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AbandonLiveInteraction {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        runtime_id,
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                },
                "AbandonLiveInteractionWithDelegationCancellation",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        #[cfg(feature = "live")]
        self.persist_live_bridge_recovery_state(
            session_id,
            "AbandonLiveInteractionWithDelegationCancellation",
        )
        .await?;
        for effect in effects.as_slice() {
            if let Some(authority) =
                crate::live_execution::LiveDelegationCancellationAuthority::from_generated_effect(
                    admission.session_id(),
                    admission.operation(),
                    admission.worker_identity(),
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                if authority.reason()
                    != crate::live_execution::LiveDelegationCancellationReason::Abandoned
                {
                    return Err(RuntimeDriverError::Internal(
                        "generated abandon edge emitted the wrong cancellation reason".to_string(),
                    ));
                }
                admission.close_tool_execution_after_generated_terminal();
                return Ok(crate::live_execution::LiveDelegationCancellationDirective::CancellationAuthorized(authority));
            }
            if let Some(receipt) = crate::live_execution::LiveDelegationNoCancellationReceipt::from_generated_abandonment_effect(
                admission.operation(),
                effect,
            )
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                admission.close_tool_execution_after_generated_terminal();
                return Ok(crate::live_execution::LiveDelegationCancellationDirective::NoCancellationRequired(receipt));
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated abandon edge emitted no exact cancellation classification".to_string(),
        ))
    }

    /// Atomically supersede one live interaction and return the generated total
    /// cancellation classification for its exact worker binding.
    pub async fn supersede_live_delegation(
        &self,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        admission: &crate::live_execution::LiveDelegationExecutionAdmission,
        superseding_interaction_id: meerkat_core::InteractionId,
    ) -> Result<crate::live_execution::LiveDelegationCancellationDirective, RuntimeDriverError>
    {
        let session_id = admission.session_id();
        let operation = admission.operation();
        let correlation = operation.domain_correlation();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::SupersedeLiveInteraction {
                    session_id: session_id.to_string(),
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        runtime_id,
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                    superseding_interaction_id: superseding_interaction_id.to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    worker_identity: admission.worker_identity().to_string(),
                },
                "SupersedeLiveInteractionWithDelegationCancellation",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        #[cfg(feature = "live")]
        self.persist_live_bridge_recovery_state(
            session_id,
            "SupersedeLiveInteractionWithDelegationCancellation",
        )
        .await?;
        for effect in effects.as_slice() {
            if let Some(authority) = crate::live_execution::LiveDelegationCancellationAuthority::from_generated_supersession_effect(
                admission.session_id(),
                admission.operation(),
                admission.worker_identity(),
                superseding_interaction_id,
                effect,
            )
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                admission.close_tool_execution_after_generated_terminal();
                return Ok(crate::live_execution::LiveDelegationCancellationDirective::CancellationAuthorized(authority));
            }
            if let Some(receipt) = crate::live_execution::LiveDelegationNoCancellationReceipt::from_generated_supersession_effect(
                admission.operation(),
                superseding_interaction_id,
                effect,
            )
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                admission.close_tool_execution_after_generated_terminal();
                return Ok(crate::live_execution::LiveDelegationCancellationDirective::NoCancellationRequired(receipt));
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated supersede edge emitted no exact cancellation classification".to_string(),
        ))
    }

    /// Read the generated schedule state of one exact live delegation.
    pub async fn live_delegation_schedule_state(
        &self,
        session_id: &SessionId,
        operation_id: &meerkat_core::OperationId,
    ) -> Result<Option<crate::live_execution::LiveDelegationScheduleState>, RuntimeDriverError>
    {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        Ok(state
            .live_delegation_schedule_state_by_operation
            .get(&crate::meerkat_machine::dsl::OperationId::from_domain(
                operation_id,
            ))
            .copied())
    }

    /// Every live delegation the session's machine holds, with its generated
    /// schedule state and whether a worker is bound to it. Unlike
    /// [`Self::live_delegation_recovery_snapshots`], this includes operations
    /// that never bound a worker (an admitted delegation still queued, or one
    /// cancelled before its worker started), so a live harness can tell a
    /// delegation that ended without a worker from one still running.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub async fn __test_live_delegation_schedule_states(
        &self,
        session_id: &SessionId,
    ) -> Result<
        Vec<(
            meerkat_core::OperationId,
            crate::live_execution::LiveDelegationScheduleState,
            bool,
        )>,
        RuntimeDriverError,
    > {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        state
            .live_delegation_schedule_state_by_operation
            .iter()
            .map(|(dsl_operation_id, schedule_state)| {
                let operation_id: meerkat_core::OperationId =
                    serde_json::from_str(&dsl_operation_id.0).map_err(|error| {
                        RuntimeDriverError::ValidationFailed {
                            reason: format!(
                                "live delegation operation identity is corrupt: {error}"
                            ),
                        }
                    })?;
                Ok((
                    operation_id,
                    *schedule_state,
                    state
                        .live_delegation_worker_identity_by_operation
                        .contains_key(dsl_operation_id),
                ))
            })
            .collect()
    }

    /// Return a blocked live delegation, or one whose worker start failed
    /// before anything physical existed, to `Created` so the same exact
    /// operation may bind a fresh worker.
    pub async fn requeue_live_delegation(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveUserTurnCorrelation,
        >,
    ) -> Result<(), RuntimeDriverError> {
        let session_id = binding.session_id();
        let correlation = operation.domain_correlation();
        if correlation.channel_id() != binding.channel_id() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation requeue does not match the exact runtime binding"
                    .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RequeueLiveDelegation {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: operation_id.clone(),
                },
                "RequeueLiveDelegation",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        #[cfg(feature = "live")]
        self.persist_live_bridge_recovery_state(session_id, "RequeueLiveDelegation")
            .await?;
        if effects.as_slice().iter().any(|effect| {
            matches!(
                effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationRequeued {
                    operation_id: requeued,
                    ..
                } if requeued == &operation_id
            )
        }) {
            Ok(())
        } else {
            Err(RuntimeDriverError::Internal(
                "generated live delegation requeue emitted no matching effect".to_string(),
            ))
        }
    }

    /// Cancel one queued or blocked live delegation that has no live worker.
    /// A channel that already unbound is accepted without a binding fence.
    pub async fn cancel_queued_live_delegation(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveUserTurnCorrelation,
        >,
    ) -> Result<(), RuntimeDriverError> {
        let session_id = binding.session_id();
        let correlation = operation.domain_correlation();
        if correlation.channel_id() != binding.channel_id() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation cancellation does not match the exact runtime binding"
                    .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::CancelQueuedLiveDelegation {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: operation_id.clone(),
                },
                "CancelQueuedLiveDelegation",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        #[cfg(feature = "live")]
        self.persist_live_bridge_recovery_state(session_id, "CancelQueuedLiveDelegation")
            .await?;
        if effects.as_slice().iter().any(|effect| {
            matches!(
                effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationQueuedCancelled {
                    operation_id: cancelled,
                    ..
                } if cancelled == &operation_id
            )
        }) {
            Ok(())
        } else {
            Err(RuntimeDriverError::Internal(
                "generated queued live delegation cancellation emitted no matching effect"
                    .to_string(),
            ))
        }
    }

    /// Close a channel's delegation intake under its exact binding: from
    /// then on no delegation is admitted on the channel. Delegations admitted
    /// before keep their custody and still start, run and settle after the
    /// close. Closing again changes nothing.
    pub async fn close_live_delegation_intake(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
    ) -> Result<(), RuntimeDriverError> {
        let session_id = binding.session_id();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        self.apply_session_dsl_input(
            session_id,
            crate::meerkat_machine::dsl::MeerkatMachineInput::CloseLiveDelegationIntake {
                channel_id: binding.channel_id().to_string(),
                runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                    binding.runtime_id(),
                ),
                fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                    binding.fence_token(),
                ),
                generation: crate::meerkat_machine::dsl::Generation::from_domain(
                    binding.generation(),
                ),
            },
            "CloseLiveDelegationIntake",
        )
        .await
        .map(|_| ())
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })
    }

    /// Whether a channel's delegation intake is closed: the machine admits
    /// no delegation on it any more.
    pub async fn live_delegation_intake_closed(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) -> Result<bool, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        Ok(state
            .live_delegation_intake_closed_channels
            .contains(&channel_id.to_string()))
    }

    /// Mint the one-use authority for a templated executor-state narration.
    /// The machine refuses kinds that do not match the generated schedule
    /// state and repeats of the last released kind.
    /// Whether a delegation narration on this binding can be authorized at
    /// all, on lifecycle grounds alone. `AuthorizeLiveDelegationNarration`
    /// runs only in the `Idle`, `Attached` and `Running` phases and only on the
    /// channel's current execution binding; a coordinator that reads this
    /// first skips the narration with the typed reason instead of receiving a
    /// guard rejection. The item's schedule state is not consulted here: that
    /// refusal stays with the machine.
    #[cfg(feature = "live")]
    pub async fn live_delegation_narration_eligibility(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
    ) -> Result<(), crate::live_execution::LiveDelegationNarrationSkip> {
        use crate::live_execution::LiveDelegationNarrationSkip;
        use crate::meerkat_machine::dsl::MeerkatPhase;

        let session_id = binding.session_id();
        let state = self
            .session_dsl_state(session_id)
            .await
            .map_err(|_| LiveDelegationNarrationSkip::SessionGone)?;
        match state.lifecycle_phase {
            MeerkatPhase::Idle | MeerkatPhase::Attached | MeerkatPhase::Running => {}
            phase => {
                return Err(LiveDelegationNarrationSkip::SessionLifecycle(format!(
                    "{phase:?}"
                )));
            }
        }
        let channel = binding.channel_id().to_string();
        let channel_is_active = state
            .live_active_channel_by_session
            .get(&session_id.to_string())
            .is_some_and(|active| *active == channel);
        let binding_matches = state.live_execution_runtime_id_by_channel.get(&channel)
            == Some(&crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                binding.runtime_id(),
            ))
            && state
                .live_execution_fence_by_channel
                .get(&channel)
                .is_some_and(|fence| fence.0 == binding.fence_token())
            && state
                .live_execution_generation_by_channel
                .get(&channel)
                .is_some_and(|generation| generation.0 == binding.generation());
        if !channel_is_active || !binding_matches {
            return Err(LiveDelegationNarrationSkip::ChannelInactive);
        }
        Ok(())
    }

    pub async fn authorize_live_delegation_narration(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveUserTurnCorrelation,
        >,
        kind: crate::live_execution::LiveDelegationNarrationKind,
    ) -> Result<crate::live_execution::LiveDelegationNarrationAuthority, RuntimeDriverError> {
        let session_id = binding.session_id();
        let correlation = operation.domain_correlation();
        if correlation.channel_id() != binding.channel_id() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation narration does not match the exact runtime binding"
                    .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveDelegationNarration {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    provider_turn_correlation: correlation.provider().user_turn_id().to_string(),
                    kind,
                },
                "AuthorizeLiveDelegationNarration",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(authority) =
                crate::live_execution::LiveDelegationNarrationAuthority::from_generated_effect(
                    session_id, operation, kind, effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated live delegation narration emitted no matching authority effect".to_string(),
        ))
    }

    /// Authorize delivering one utterance continuation to an exact
    /// delegation's worker as a steer (`AuthorizeLiveDelegationSteer`), on
    /// the continuation's provider-final transcript digest. The steer stays
    /// provisional until [`Self::reconcile_live_delegation_steer`] reports
    /// its canonical commit.
    pub async fn authorize_live_delegation_steer(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveUserTurnCorrelation,
        >,
        continuation_id: &str,
        continuation_digest: &str,
    ) -> Result<crate::live_execution::LiveDelegationSteerAuthority, RuntimeDriverError> {
        let session_id = binding.session_id();
        let correlation = operation.domain_correlation();
        if correlation.channel_id() != binding.channel_id() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation steer does not match the exact runtime binding"
                    .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveDelegationSteer {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    provider_turn_correlation: correlation.provider().user_turn_id().to_string(),
                    continuation_id: continuation_id.to_owned(),
                    continuation_digest: continuation_digest.to_owned(),
                },
                "AuthorizeLiveDelegationSteer",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(authority) =
                crate::live_execution::LiveDelegationSteerAuthority::from_generated_effect(
                    session_id,
                    operation,
                    continuation_id,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated live delegation steer emitted no matching authority effect".to_string(),
        ))
    }

    /// Record the runtime's exact boundary delivery outcome of one authorized
    /// steer (`ResolveLiveDelegationSteerDelivery`): exactly once per steer.
    pub async fn resolve_live_delegation_steer_delivery(
        &self,
        authority: &crate::live_execution::LiveDelegationSteerAuthority,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
        delivered: bool,
    ) -> Result<(), RuntimeDriverError> {
        let session_id = binding.session_id();
        let correlation = authority.operation().domain_correlation();
        if authority.session_id() != session_id || correlation.channel_id() != binding.channel_id()
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation steer delivery does not match its exact binding"
                    .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        self.apply_session_dsl_input(
            session_id,
            crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveDelegationSteerDelivery {
                channel_id: correlation.channel_id().to_string(),
                runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                    binding.runtime_id(),
                ),
                fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                    binding.fence_token(),
                ),
                generation: crate::meerkat_machine::dsl::Generation::from_domain(
                    binding.generation(),
                ),
                operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                    authority.operation().operation_id(),
                ),
                continuation_id: authority.continuation_id().to_owned(),
                delivered,
            },
            "ResolveLiveDelegationSteerDelivery",
        )
        .await
        .map(|_| ())
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })
    }

    /// Whether a steer was delivered into its worker's running turn (`None`
    /// until its delivery resolved).
    pub async fn live_delegation_steer_delivered(
        &self,
        session_id: &SessionId,
        continuation_id: &str,
    ) -> Result<Option<bool>, RuntimeDriverError> {
        let state = self
            .session_dsl_state(session_id)
            .await
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
        Ok(state
            .live_delegation_steer_delivered_by_continuation
            .get(continuation_id)
            .copied())
    }

    /// Reconcile one provisional steer against its canonical commit
    /// (`ReconcileLiveDelegationSteer`): confirmed when the continuation's row
    /// committed with exactly the steered text, a material conflict when it
    /// committed differently, missing when it never committed.
    pub async fn reconcile_live_delegation_steer(
        &self,
        authority: &crate::live_execution::LiveDelegationSteerAuthority,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
        continuation_committed: bool,
        committed_digest_matches: bool,
    ) -> Result<meerkat_core::LiveHandoffReconciliation, RuntimeDriverError> {
        let session_id = binding.session_id();
        let correlation = authority.operation().domain_correlation();
        if authority.session_id() != session_id || correlation.channel_id() != binding.channel_id()
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation steer reconciliation does not match its exact binding"
                    .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ReconcileLiveDelegationSteer {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        authority.operation().operation_id(),
                    ),
                    continuation_id: authority.continuation_id().to_owned(),
                    continuation_committed,
                    committed_digest_matches,
                },
                "ReconcileLiveDelegationSteer",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        effects
            .as_slice()
            .iter()
            .find_map(|effect| {
                match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationSteerReconciled {
                    continuation_id,
                    reconciliation,
                    ..
                } if continuation_id == authority.continuation_id() => match reconciliation {
                    crate::meerkat_machine::dsl::LiveDelegationReconciliation::Confirmed => {
                        Some(meerkat_core::LiveHandoffReconciliation::Confirmed)
                    }
                    crate::meerkat_machine::dsl::LiveDelegationReconciliation::MaterialConflict => {
                        Some(meerkat_core::LiveHandoffReconciliation::MaterialConflict)
                    }
                    crate::meerkat_machine::dsl::LiveDelegationReconciliation::Missing => {
                        Some(meerkat_core::LiveHandoffReconciliation::Missing)
                    }
                    crate::meerkat_machine::dsl::LiveDelegationReconciliation::Provisional => None,
                },
                _ => None,
            }
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "generated steer reconciliation emitted no matching effect".to_string(),
                )
            })
    }

    /// Whether a continuation was already steered into a delegation's worker
    /// (`live_delegation_steer_operation_by_continuation`): a later
    /// delegation excludes it from its request.
    pub async fn live_delegation_continuation_steered(
        &self,
        session_id: &SessionId,
        continuation_id: &str,
    ) -> Result<bool, RuntimeDriverError> {
        let state = self
            .session_dsl_state(session_id)
            .await
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
        Ok(state
            .live_delegation_steer_operation_by_continuation
            .contains_key(continuation_id))
    }

    fn live_delegation_cancellation_authority_from_effects(
        &self,
        admission: &crate::live_execution::LiveDelegationExecutionAdmission,
        effects: &DslTransitionEffects,
    ) -> Result<crate::live_execution::LiveDelegationCancellationAuthority, RuntimeDriverError>
    {
        for effect in effects.as_slice() {
            if let Some(authority) =
                crate::live_execution::LiveDelegationCancellationAuthority::from_generated_effect(
                    admission.session_id(),
                    admission.operation(),
                    admission.worker_identity(),
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                admission.close_tool_execution_after_generated_terminal();
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated live cancellation authorization emitted no matching effect".to_string(),
        ))
    }

    /// Reconcile provider-final user input for one exact live delegation.
    ///
    /// `Confirmed` is derived only from exact digest equality with sealed
    /// SessionDocument canonical-commit evidence. Callers cannot provide a
    /// classification or copied generated effect.
    #[allow(clippy::too_many_arguments)]
    pub async fn reconcile_live_delegation_transcript(
        &self,
        session_id: &SessionId,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveUserTurnCorrelation,
        >,
        provisional: &meerkat_core::ProvisionalLiveHandoff,
        final_transcript: &meerkat_core::FinalLiveUserTranscriptCommitEvidence,
    ) -> Result<crate::live_execution::LiveHandoffReconciliationReceipt, RuntimeDriverError> {
        if final_transcript.session_id() != session_id {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "canonical live transcript evidence belongs to another session".to_string(),
            });
        }
        let derived_reconciliation = crate::live_execution::reconciliation_from_final_transcript(
            operation,
            provisional,
            final_transcript,
        )
        .map_err(|error| RuntimeDriverError::ValidationFailed {
            reason: error.to_string(),
        })?;
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let correlation = operation.domain_correlation();
        let (final_transcript_committed, normalized_digest_matches) = match derived_reconciliation {
            meerkat_core::LiveHandoffReconciliation::Confirmed => (true, true),
            meerkat_core::LiveHandoffReconciliation::MaterialConflict => (true, false),
            meerkat_core::LiveHandoffReconciliation::Missing => (false, false),
        };
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ReconcileLiveDelegationTranscript {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(runtime_id),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    provider_turn_correlation: correlation.provider().user_turn_id().to_string(),
                    final_transcript_committed,
                    normalized_digest_matches,
                },
                "ReconcileLiveDelegationTranscript",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        for effect in effects.as_slice() {
            if let Some(receipt) =
                crate::live_execution::LiveHandoffReconciliationReceipt::from_generated_effect(
                    session_id,
                    operation,
                    provisional,
                    derived_reconciliation,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(receipt);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated live delegation reconciliation emitted no matching authority effect"
                .to_string(),
        ))
    }

    /// Authorize consequential dispatch for one confirmed live delegation.
    ///
    /// A fresh authority identity is minted inside the runtime. The caller
    /// cannot provide a copied generated effect or choose the authority key.
    pub async fn authorize_live_consequential_effect(
        &self,
        session_id: &SessionId,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveUserTurnCorrelation,
        >,
        reconciliation: &crate::live_execution::LiveHandoffReconciliationReceipt,
    ) -> Result<crate::live_execution::FinalUserInputOperationWitness, RuntimeDriverError> {
        if reconciliation.admission().session_id() != session_id
            || reconciliation.admission().operation() != operation
            || reconciliation.disposition() != meerkat_core::LiveHandoffReconciliation::Confirmed
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live consequential authority does not match the exact confirmed session operation"
                    .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let correlation = operation.domain_correlation();
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveConsequentialEffect {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(runtime_id),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    authority_id: uuid::Uuid::new_v4().to_string(),
                },
                "AuthorizeLiveConsequentialEffect",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        for effect in effects.as_slice() {
            if let Some(witness) =
                crate::live_execution::FinalUserInputOperationWitness::from_generated_effect(
                    session_id,
                    operation,
                    reconciliation,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(witness);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated consequential authorization emitted no matching authority effect"
                .to_string(),
        ))
    }

    /// Record the exact worker terminal observation. The generated machine
    /// classifies late-terminal and result eligibility.
    pub async fn record_live_delegation_worker_terminal(
        &self,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        admission: &crate::live_execution::LiveDelegationExecutionAdmission,
        terminal: crate::live_execution::LiveDelegationWorkerTerminalKind,
    ) -> Result<crate::live_execution::LiveDelegationWorkerTerminalReceipt, RuntimeDriverError>
    {
        let session_id = admission.session_id();
        let operation = admission.operation();
        let correlation = operation.domain_correlation();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        if !live_delegation_worker_binding_matches(
            &state,
            runtime_id,
            fence_token,
            generation,
            operation,
            admission.worker_identity(),
        ) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "worker terminal observation has a stale exact binding".to_string(),
            });
        }
        if let Some(recorded_terminal) = state
            .live_delegation_worker_terminal_by_operation
            .get(&operation_id)
            .copied()
        {
            let recorded_terminal = match recorded_terminal {
                crate::meerkat_machine::dsl::LiveDelegationWorkerTerminalKind::Completed => {
                    crate::live_execution::LiveDelegationWorkerTerminalKind::Completed
                }
                crate::meerkat_machine::dsl::LiveDelegationWorkerTerminalKind::Cancelled => {
                    crate::live_execution::LiveDelegationWorkerTerminalKind::Cancelled
                }
                crate::meerkat_machine::dsl::LiveDelegationWorkerTerminalKind::Failed => {
                    crate::live_execution::LiveDelegationWorkerTerminalKind::Failed
                }
                crate::meerkat_machine::dsl::LiveDelegationWorkerTerminalKind::Blocked => {
                    crate::live_execution::LiveDelegationWorkerTerminalKind::Blocked
                }
            };
            if recorded_terminal != terminal {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason:
                        "live delegation worker terminal conflicts with committed generated state"
                            .to_string(),
                });
            }
            admission.close_tool_execution_after_generated_terminal();
            #[cfg(feature = "live")]
            self.persist_live_bridge_recovery_state(
                session_id,
                "RecordLiveDelegationWorkerTerminal:replay",
            )
            .await?;
            return Ok(
                crate::live_execution::LiveDelegationWorkerTerminalReceipt::from_recovered_generated_state(
                    operation,
                    admission.worker_identity(),
                    terminal,
                    state.live_delegation_late_terminal_operations.contains(&operation_id),
                    state.live_delegation_result_eligible_operations.contains(&operation_id),
                ),
            );
        }
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveDelegationWorkerTerminal {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(runtime_id),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id()),
                    worker_identity: admission.worker_identity().to_string(),
                    terminal: terminal.into(),
                },
                "RecordLiveDelegationWorkerTerminal",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        admission.close_tool_execution_after_generated_terminal();
        #[cfg(feature = "live")]
        self.persist_live_bridge_recovery_state(session_id, "RecordLiveDelegationWorkerTerminal")
            .await?;
        for effect in effects.as_slice() {
            if let Some(receipt) =
                crate::live_execution::LiveDelegationWorkerTerminalReceipt::from_generated_effect(
                    operation,
                    admission.worker_identity(),
                    terminal,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(receipt);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated worker terminal observation emitted no matching effect".to_string(),
        ))
    }

    /// Resolve the mechanical cancellation attempt under exact machine authority.
    pub async fn resolve_live_delegation_cancellation(
        &self,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        authority: &crate::live_execution::LiveDelegationCancellationAuthority,
        outcome: crate::live_execution::LiveDelegationCancellationOutcome,
    ) -> Result<(), RuntimeDriverError> {
        let session_id = authority.session_id();
        let operation = authority.operation();
        let correlation = operation.domain_correlation();
        let observed: crate::meerkat_machine::dsl::LiveDelegationCancellationOutcome =
            outcome.into();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveDelegationCancellation {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(runtime_id),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id()),
                    worker_identity: authority.worker_identity().to_string(),
                    outcome: observed,
                },
                "ResolveLiveDelegationCancellation",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        #[cfg(feature = "live")]
        self.persist_live_bridge_recovery_state(session_id, "ResolveLiveDelegationCancellation")
            .await?;
        let matched = effects.as_slice().iter().any(|effect| matches!(
            effect,
            crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationCancellationResolved {
                operation_id,
                worker_identity,
                outcome: resolved,
                ..
            } if operation_id == &crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id())
                && worker_identity == authority.worker_identity()
                && resolved == &observed
        ));
        if matched {
            Ok(())
        } else {
            Err(RuntimeDriverError::Internal(
                "generated cancellation resolution emitted no matching effect".to_string(),
            ))
        }
    }

    /// Authorize retirement only after the generated worker terminal edge.
    pub async fn authorize_live_delegation_worker_retirement(
        &self,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        admission: &crate::live_execution::LiveDelegationExecutionAdmission,
    ) -> Result<crate::live_execution::LiveDelegationWorkerRetirementAuthority, RuntimeDriverError>
    {
        let session_id = admission.session_id();
        let operation = admission.operation();
        let correlation = operation.domain_correlation();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        if !live_delegation_worker_binding_matches(
            &state,
            runtime_id,
            fence_token,
            generation,
            operation,
            admission.worker_identity(),
        ) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "worker retirement authorization has a stale exact binding".to_string(),
            });
        }
        if state
            .live_delegation_worker_phase_by_operation
            .get(&operation_id)
            == Some(&crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::RetirementAuthorized)
            && state
                .live_delegation_worker_identity_by_operation
                .get(&operation_id)
                .map(String::as_str)
                == Some(admission.worker_identity())
        {
            #[cfg(feature = "live")]
            self.persist_live_bridge_recovery_state(
                session_id,
                "AuthorizeLiveDelegationWorkerRetirement:replay",
            )
            .await?;
            return Ok(
                crate::live_execution::LiveDelegationWorkerRetirementAuthority::from_recovered_generated_state(
                    session_id,
                    operation,
                    admission.worker_identity(),
                ),
            );
        }
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveDelegationWorkerRetirement {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(runtime_id),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id()),
                    worker_identity: admission.worker_identity().to_string(),
                },
                "AuthorizeLiveDelegationWorkerRetirement",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        #[cfg(feature = "live")]
        self.persist_live_bridge_recovery_state(
            session_id,
            "AuthorizeLiveDelegationWorkerRetirement",
        )
        .await?;
        for effect in effects.as_slice() {
            if let Some(authority) =
                crate::live_execution::LiveDelegationWorkerRetirementAuthority::from_generated_effect(
                    session_id,
                    operation,
                    admission.worker_identity(),
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated worker retirement authorization emitted no matching effect".to_string(),
        ))
    }

    /// Resolve the shell's exact worker retirement attempt.
    pub async fn resolve_live_delegation_worker_retirement(
        &self,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        authority: &crate::live_execution::LiveDelegationWorkerRetirementAuthority,
        retired: bool,
    ) -> Result<(), RuntimeDriverError> {
        let session_id = authority.session_id();
        let operation = authority.operation();
        let correlation = operation.domain_correlation();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        if !live_delegation_worker_binding_matches(
            &state,
            runtime_id,
            fence_token,
            generation,
            operation,
            authority.worker_identity(),
        ) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "worker retirement resolution has a stale exact binding".to_string(),
            });
        }
        let committed_phase = if retired {
            crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Retired
        } else {
            crate::meerkat_machine::dsl::LiveDelegationWorkerPhase::Failed
        };
        if state
            .live_delegation_worker_phase_by_operation
            .get(&operation_id)
            == Some(&committed_phase)
        {
            #[cfg(feature = "live")]
            self.persist_live_bridge_recovery_state(
                session_id,
                "ResolveLiveDelegationWorkerRetirement:replay",
            )
            .await?;
            return Ok(());
        }
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveDelegationWorkerRetirement {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(runtime_id),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id()),
                    worker_identity: authority.worker_identity().to_string(),
                    retired,
                },
                "ResolveLiveDelegationWorkerRetirement",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        #[cfg(feature = "live")]
        self.persist_live_bridge_recovery_state(
            session_id,
            "ResolveLiveDelegationWorkerRetirement",
        )
        .await?;
        let matched = effects.as_slice().iter().any(|effect| matches!(
            effect,
            crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationWorkerRetirementResolved {
                operation_id,
                worker_identity,
                retired: observed,
                ..
            } if operation_id == &crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id())
                && worker_identity == authority.worker_identity()
                && observed == &retired
        ));
        if matched {
            Ok(())
        } else {
            Err(RuntimeDriverError::Internal(
                "generated worker retirement resolution emitted no matching effect".to_string(),
            ))
        }
    }

    /// Cheap ownership preflight for callers that would otherwise materialize
    /// an entire committed session boundary only to discover there is no live
    /// channel to receive it.
    #[cfg(feature = "live")]
    pub async fn has_live_context_projection_target(&self, session_id: &SessionId) -> bool {
        self.live_active_channel_for_session(session_id)
            .await
            .is_some()
    }

    /// Project the exact store-committed parent-session boundary into the
    /// generated live-context outbox. Absence of an active live channel is a
    /// truthful no-op; rows are never reconstructed from RunResult or events.
    #[cfg(feature = "live")]
    pub async fn enqueue_committed_parent_session_boundary(
        &self,
        session_id: &SessionId,
        committed: &meerkat_core::lifecycle::core_executor::BoundSessionCommit,
        store_commit_authority: &str,
    ) -> Result<usize, RuntimeDriverError> {
        self.enqueue_committed_session_boundary_with_provenance(
            session_id,
            committed,
            store_commit_authority,
            meerkat_core::generated::session_document::LiveContextCommittedTextProvenance::ParentSessionServiceTurn,
            None,
        )
        .await
    }

    /// Advance canonical coverage for rows committed by the active live
    /// transcript pipeline without echoing them to that same channel.
    #[cfg(feature = "live")]
    pub async fn enqueue_committed_live_transcript_boundary(
        &self,
        session_id: &SessionId,
        committed: &meerkat_core::lifecycle::core_executor::BoundSessionCommit,
        store_commit_authority: &str,
    ) -> Result<usize, RuntimeDriverError> {
        self.enqueue_committed_session_boundary_with_provenance(
            session_id,
            committed,
            store_commit_authority,
            meerkat_core::generated::session_document::LiveContextCommittedTextProvenance::LiveRealtimeTranscript,
            None,
        )
        .await
    }

    /// Mirror generated outbox custody into runtime row custody for
    /// `session_id`: a runtime-held row survives only while the generated
    /// outbox still queues its cursor or holds it pending delivery. Generated
    /// transitions that end an outbox (a close or abandoned admission without
    /// a live recovery obligation, an ambiguity recovery authorization) are
    /// followed by this with the session's projection gate held, so no
    /// enqueue or drain observes a row the generated outbox no longer owes.
    #[cfg(feature = "live")]
    async fn retain_live_context_rows_owed_by_generated_outbox(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let pending: std::collections::BTreeSet<u64> = state
            .live_context_pending_next_cursor_by_append
            .values()
            .copied()
            .collect();
        self.shared
            .live_context_queued_rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(row_session, cursor), _| {
                row_session != session_id
                    || state
                        .live_context_queued_append_by_cursor
                        .contains_key(cursor)
                    || pending.contains(cursor)
            });
        Ok(())
    }

    #[cfg(feature = "live")]
    pub(super) fn live_context_projection_gate(
        &self,
        session_id: &SessionId,
    ) -> Arc<tokio::sync::Mutex<()>> {
        let mut gates = self
            .shared
            .live_context_projection_gates
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        gates.retain(|_, gate| gate.strong_count() > 0);
        if let Some(gate) = gates.get(session_id).and_then(std::sync::Weak::upgrade) {
            return gate;
        }
        let gate = Arc::new(tokio::sync::Mutex::new(()));
        gates.insert(session_id.clone(), Arc::downgrade(&gate));
        gate
    }

    #[cfg(feature = "live")]
    async fn enqueue_committed_session_boundary_with_provenance(
        &self,
        session_id: &SessionId,
        committed: &meerkat_core::lifecycle::core_executor::BoundSessionCommit,
        store_commit_authority: &str,
        _provenance: meerkat_core::generated::session_document::LiveContextCommittedTextProvenance,
        expected_channel: Option<&meerkat_core::LiveChannelId>,
    ) -> Result<usize, RuntimeDriverError> {
        let projection_gate = self.live_context_projection_gate(session_id);
        let projection_guard = projection_gate.lock().await;
        let Some(channel_id) = self.live_active_channel_for_session(session_id).await else {
            return Ok(0);
        };
        if expected_channel.is_some_and(|expected| expected != &channel_id) {
            return Ok(0);
        }
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let channel = channel_id.as_str();
        let bound =
            live_context_execution_binding_is_complete(&state, channel).map_err(|reason| {
                RuntimeDriverError::ValidationFailed {
                    reason: reason.to_string(),
                }
            })?;
        let staged_presence = [
            state
                .live_experimental_staged_runtime_by_channel
                .contains_key(channel),
            state
                .live_experimental_staged_fence_by_channel
                .contains_key(channel),
            state
                .live_experimental_staged_generation_by_channel
                .contains_key(channel),
            state
                .live_experimental_staged_seed_cursor_by_channel
                .contains_key(channel),
        ];
        if staged_presence.iter().any(|present| *present)
            && !staged_presence.iter().all(|present| *present)
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "active live channel has a partial staged experimental execution binding"
                    .to_string(),
            });
        }
        let staged = staged_presence.iter().all(|present| *present);
        let recovery_source = state
            .live_context_recovery_source_by_replacement
            .get(channel)
            .cloned();
        if bound && !state.live_experimental_execution_channels.contains(channel) {
            return Ok(0);
        }
        if bound && (staged || recovery_source.is_some()) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "bound live channel retained pre-bind experimental authority".to_string(),
            });
        }
        let (binding, authority_cursor) = if bound {
            let cursor = state
                .live_context_cursor_by_channel
                .get(channel)
                .copied()
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "bound live context channel has no acknowledged cursor".to_string(),
                })?;
            (
                self.live_delegation_runtime_binding(session_id, &channel_id)
                    .await?,
                cursor,
            )
        } else if staged {
            let runtime_id = state
                .live_experimental_staged_runtime_by_channel
                .get(channel)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "complete staged live context lost its runtime identity".to_string(),
                })?;
            let fence = state
                .live_experimental_staged_fence_by_channel
                .get(channel)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "complete staged live context lost its fence token".to_string(),
                })?;
            let generation = state
                .live_experimental_staged_generation_by_channel
                .get(channel)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "complete staged live context lost its generation".to_string(),
                })?;
            let cursor = *state
                .live_experimental_staged_seed_cursor_by_channel
                .get(channel)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "complete staged live context lost its seed cursor".to_string(),
                })?;
            (
                crate::live_execution::LiveDelegationRuntimeBinding::new(
                    session_id.clone(),
                    channel_id.clone(),
                    crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
                    fence.0,
                    generation.0,
                ),
                cursor,
            )
        } else if let Some(source_channel) = recovery_source {
            let runtime_id = state
                .live_context_recovery_runtime_id_by_channel
                .get(&source_channel)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "context recovery replacement has no generated runtime identity"
                        .to_string(),
                })?;
            let fence = state
                .live_context_recovery_fence_by_channel
                .get(&source_channel)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "context recovery replacement has no generated runtime fence"
                        .to_string(),
                })?;
            let generation = state
                .live_context_recovery_generation_by_channel
                .get(&source_channel)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "context recovery replacement has no generated runtime generation"
                        .to_string(),
                })?;
            let cursor = *state
                .live_context_recovery_seed_cursor_by_channel
                .get(&source_channel)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "context recovery replacement has no generated seed cursor".to_string(),
                })?;
            if state
                .live_context_recovery_session_by_channel
                .get(&source_channel)
                != Some(&session_id.to_string())
            {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "context recovery replacement belongs to another session".to_string(),
                });
            }
            (
                crate::live_execution::LiveDelegationRuntimeBinding::new(
                    session_id.clone(),
                    channel_id.clone(),
                    crate::identifiers::LogicalRuntimeId::new(runtime_id.0.clone()),
                    fence.0,
                    generation.0,
                ),
                cursor,
            )
        } else {
            // An ordinary public realtime channel never enters the generated
            // experimental staging or recovery transitions. Its canonical
            // commit succeeds without creating experimental outbox truth.
            return Ok(0);
        };
        let queued_cursor = self
            .shared
            .live_context_queued_rows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .filter_map(|(queued_session, sequence)| {
                (queued_session == session_id).then_some(*sequence)
            })
            .max()
            .unwrap_or(0);
        let reserved_cursor = state
            .live_context_reserved_cursor_by_channel
            .get(channel)
            .copied()
            .unwrap_or(0);
        // A live recovery replacement's seed carries every row up to it; the
        // generated enqueue refuses those rows, so classification starts past
        // the highest live recovery seed.
        let live_recovery_seed = state
            .live_context_recovery_replacement_by_channel
            .iter()
            .filter(|(_, replacement)| {
                !state
                    .live_cancelled_recovery_channels
                    .contains(*replacement)
            })
            .filter_map(|(source, _)| {
                state
                    .live_context_recovery_seed_cursor_by_channel
                    .get(source)
            })
            .chain(
                state
                    .live_result_recovery_replacement_by_channel
                    .iter()
                    .filter(|(_, replacement)| {
                        !state
                            .live_cancelled_recovery_channels
                            .contains(*replacement)
                    })
                    .filter_map(|(source, _)| {
                        state
                            .live_result_recovery_seed_cursor_by_channel
                            .get(source)
                    }),
            )
            .copied()
            .max()
            .unwrap_or(0);
        let canonical_cursor = authority_cursor
            .max(reserved_cursor)
            .max(queued_cursor)
            .max(live_recovery_seed);
        let existing_member_interactions = state
            .live_delegation_existing_member_operations
            .iter()
            .filter_map(|operation| {
                state
                    .live_delegation_interaction_by_operation
                    .get(operation)
                    .cloned()
            })
            .collect();
        let rows = crate::live_context_mirror::classify_committed_boundary_rows_after(
            session_id,
            committed,
            canonical_cursor,
            &channel_id,
            store_commit_authority,
            &existing_member_interactions,
        )
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        let row_count = rows.len();
        for row in rows {
            let sequence = row.canonical_row_sequence();
            let queued = self.enqueue_live_context_row(&binding, row).await?;
            self.shared
                .live_context_queued_rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert((session_id.clone(), sequence), queued);
        }
        drop(projection_guard);
        self.request_live_context_drain(session_id, &channel_id);
        Ok(row_count)
    }

    #[cfg(feature = "live")]
    pub fn notify_committed_live_context(&self, session_id: &SessionId) {
        use std::sync::atomic::Ordering;
        if self.live_context_mirror_host().is_none() {
            return;
        }
        let mut tasks = self
            .shared
            .live_context_projection_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        tasks.retain(|session, task| {
            session == session_id
                || !matches!(
                    &*task
                        .outcome
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner),
                    Some(Ok(()))
                )
        });
        if let Some(current) = tasks.get(session_id) {
            let outcome = current
                .outcome
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if outcome.is_none() {
                current.generation.fetch_add(1, Ordering::AcqRel);
                return;
            }
        }
        let worker = Arc::new(crate::live_context_mirror::LiveContextDrainTask::new());
        tasks.insert(session_id.clone(), Arc::clone(&worker));
        let machine = self.clone();
        let session = session_id.clone();
        let owned = Arc::clone(&worker);
        let task = tokio::spawn(async move {
            use futures::FutureExt as _;
            loop {
                let generation = owned.generation.load(Ordering::Acquire);
                let result =
                    std::panic::AssertUnwindSafe(machine.project_committed_live_context(&session))
                        .catch_unwind()
                        .await
                        .unwrap_or_else(|_| {
                            Err(RuntimeDriverError::Internal(
                                "committed live context projection task panicked".to_string(),
                            ))
                        });
                if let Err(error) = &result {
                    tracing::warn!(%session, %error, "committed live context projection failed with retained observation");
                }
                let mut outcome = owned
                    .outcome
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if generation != owned.generation.load(Ordering::Acquire) {
                    continue;
                }
                *outcome = Some(result.map_err(Arc::new));
                owned.changed.notify_waiters();
                break;
            }
        });
        *worker
            .task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(task);
    }

    #[cfg(feature = "live")]
    async fn project_committed_live_context(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        loop {
            let Some(channel) = self.live_active_channel_for_session(session_id).await else {
                return Ok(());
            };
            let Some(host) = self.live_context_mirror_host() else {
                return Ok(());
            };
            let (committed, token) = host
                .committed_boundary(session_id)
                .await
                .map_err(RuntimeDriverError::Internal)?;
            self.enqueue_committed_session_boundary_with_provenance(
                session_id, &committed, &token,
                meerkat_core::generated::session_document::LiveContextCommittedTextProvenance::ParentSessionServiceTurn,
                Some(&channel),
            ).await?;
            if self
                .live_active_channel_for_session(session_id)
                .await
                .as_ref()
                == Some(&channel)
            {
                return Ok(());
            }
        }
    }

    #[cfg(feature = "live")]
    pub fn wake_live_context_outbox(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
    ) {
        self.request_live_context_drain(binding.session_id(), binding.channel_id());
    }

    #[cfg(feature = "live")]
    pub(super) fn request_live_context_drain(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) -> Arc<crate::live_context_mirror::LiveContextDrainTask> {
        use std::sync::atomic::Ordering;
        let mut tasks = self
            .shared
            .live_context_drain_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = (session_id.clone(), channel_id.clone());
        tasks.retain(|(session, channel), worker| {
            session != session_id
                || channel == channel_id
                || !matches!(
                    &*worker
                        .outcome
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner),
                    Some(Ok(()))
                )
        });
        if let Some(current) = tasks.get(&key) {
            let outcome = current
                .outcome
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !matches!(&*outcome, Some(Ok(()))) {
                current.generation.fetch_add(1, Ordering::AcqRel);
                return Arc::clone(current);
            }
        }
        let worker = Arc::new(crate::live_context_mirror::LiveContextDrainTask::new());
        tasks.insert(key, Arc::clone(&worker));
        let machine = self.clone();
        let session = session_id.clone();
        let channel = channel_id.clone();
        let owned = Arc::clone(&worker);
        let task = tokio::spawn(async move {
            use futures::FutureExt as _;
            loop {
                let generation = owned.generation.load(Ordering::Acquire);
                let result = std::panic::AssertUnwindSafe(
                    machine.drain_live_context_outbox_owned(&session, &channel),
                )
                .catch_unwind()
                .await
                .unwrap_or_else(|_| {
                    Err(RuntimeDriverError::Internal(
                        "live context drain task panicked".to_string(),
                    ))
                });
                if let Err(error) = &result {
                    tracing::warn!(%session, %error, "owned live context delivery remains failed with retained custody");
                }
                let mut outcome = owned
                    .outcome
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if result.is_ok() && generation != owned.generation.load(Ordering::Acquire) {
                    continue;
                }
                *outcome = Some(result.map_err(Arc::new));
                owned.changed.notify_waiters();
                break;
            }
        });
        *worker
            .task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(task);
        worker
    }

    /// Drain exact-next canonical rows while generated state proves a safe
    /// provider boundary. A deferred head remains under sealed local custody
    /// and is retried only when another generated lifecycle trigger calls this
    /// method.
    #[cfg(feature = "live")]
    pub async fn drain_live_context_outbox(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        let projection = self
            .shared
            .live_context_projection_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .cloned();
        if let Some(projection) = projection {
            projection.wait().await?;
        }
        let Some(channel) = self.live_active_channel_for_session(session_id).await else {
            return Ok(());
        };
        self.drain_live_context_outbox_for_channel(session_id, &channel)
            .await
    }

    /// [`Self::drain_live_context_outbox`] without joining the drain: the
    /// committed projection is awaited, then the active channel's drain is
    /// requested and runs on its own task.
    #[cfg(feature = "live")]
    pub(crate) async fn request_live_context_outbox_drain(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        let projection = self
            .shared
            .live_context_projection_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .cloned();
        if let Some(projection) = projection {
            projection.wait().await?;
        }
        if let Some(channel) = self.live_active_channel_for_session(session_id).await {
            drop(self.request_live_context_drain(session_id, &channel));
        }
        Ok(())
    }

    #[cfg(feature = "live")]
    pub async fn drain_live_context_outbox_for_channel(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) -> Result<(), RuntimeDriverError> {
        self.request_live_context_drain(session_id, channel_id)
            .wait()
            .await
    }

    /// Join exact delivery custody without treating a historical delivery
    /// failure as an in-flight operation. Failure stays retained for observers.
    #[cfg(feature = "live")]
    pub async fn quiesce_live_context_outbox_for_channel(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) -> crate::live_context_mirror::LiveContextDrainCompletion {
        let completion = self
            .request_live_context_drain(session_id, channel_id)
            .wait_completion()
            .await;
        if matches!(
            completion,
            crate::live_context_mirror::LiveContextDrainCompletion::Failed(_)
        ) {
            return completion;
        }
        // Source reads follow an already committed boundary and can wait behind
        // unrelated text work. Report completed failures without joining that work.
        let projection = self
            .shared
            .live_context_projection_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .cloned();
        if let Some(projection) = projection
            && let Some(Err(error)) = &*projection
                .outcome
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            return crate::live_context_mirror::LiveContextDrainCompletion::Failed(Arc::clone(
                error,
            ));
        }
        completion
    }

    #[cfg(feature = "live")]
    async fn drain_live_context_outbox_owned(
        &self,
        session_id: &SessionId,
        expected_channel: &meerkat_core::LiveChannelId,
    ) -> Result<(), RuntimeDriverError> {
        loop {
            let projection_gate = self.live_context_projection_gate(session_id);
            let projection_guard = projection_gate.lock().await;
            let Some(channel_id) = self.live_active_channel_for_session(session_id).await else {
                return Ok(());
            };
            if &channel_id != expected_channel {
                return Ok(());
            }
            let state = self.session_dsl_state(session_id).await.map_err(|reason| {
                RuntimeDriverError::ValidationFailed {
                    reason: reason.to_string(),
                }
            })?;
            if !live_context_execution_binding_is_complete(&state, channel_id.as_str()).map_err(
                |reason| RuntimeDriverError::ValidationFailed {
                    reason: reason.to_string(),
                },
            )? {
                return Ok(());
            }
            match state
                .live_context_preparation_phase_by_channel
                .get(channel_id.as_str())
            {
                None
                | Some(
                    crate::meerkat_machine::dsl::LiveContextPreparationPhase::ProviderAcknowledged,
                ) => {}
                // A failed bootstrap settles the outbox too: its reserved
                // history prefix is forgone first, then the rows queued
                // during the call are delivered without the summary.
                Some(crate::meerkat_machine::dsl::LiveContextPreparationPhase::Failed) => {
                    if super::live_context_preparation::live_context_bootstrap_prefix_is_uncrossed(
                        &state,
                        channel_id.as_str(),
                    ) {
                        if !self
                            .forgo_failed_live_context_bootstrap(session_id, &channel_id)
                            .await?
                        {
                            // Nothing was crossed (the channel was revoked
                            // meanwhile): its rows are not owed here.
                            return Ok(());
                        }
                        continue;
                    }
                }
                Some(_) => return Ok(()),
            }
            let binding = self
                .live_delegation_runtime_binding(session_id, &channel_id)
                .await?;
            let cursor = state
                .live_context_cursor_by_channel
                .get(channel_id.as_str())
                .copied()
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "active live channel has no generated canonical context cursor"
                        .to_string(),
                })?;
            let next_cursor =
                cursor
                    .checked_add(1)
                    .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                        reason: "live context cursor is exhausted".to_string(),
                    })?;
            let key = (session_id.clone(), next_cursor);
            let Some(queued) = self
                .shared
                .live_context_queued_rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&key)
                .cloned()
            else {
                return Ok(());
            };

            let Some(context) = queued.provider_context().map(ToString::to_string) else {
                self.advance_live_context_canonical_coverage(&queued)
                    .await?;
                self.shared
                    .live_context_queued_rows
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&key);
                continue;
            };

            let Some(host) = self.live_context_mirror_host() else {
                return Ok(());
            };
            // The causal tail (replays of speech the channel already heard,
            // held behind a late summary) goes out as one quiet append for
            // the whole contiguous run at the head: one row per append made
            // gpt-live-1 answer each replayed row again, which pushed a
            // delegation result's readout into the user's next question
            // (Turbo S S99, 7f770753 R3). The generated batch edge refuses a
            // run it cannot take as one (the turn boundary, a close or a
            // recovery); the ordinary one-row edge then decides, with its
            // typed deferrals.
            let batch_rows = if queued.is_causal_reassertion() {
                let run = {
                    let queued_rows = self
                        .shared
                        .live_context_queued_rows
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let mut run = Vec::new();
                    let mut row_cursor = next_cursor;
                    while let Some(row) = queued_rows.get(&(session_id.clone(), row_cursor)) {
                        if !row.is_causal_reassertion() || row.provider_context().is_none() {
                            break;
                        }
                        run.push(((session_id.clone(), row_cursor), row.clone()));
                        let Some(following) = row_cursor.checked_add(1) else {
                            break;
                        };
                        row_cursor = following;
                    }
                    run
                };
                (run.len() >= 2).then_some(run)
            } else if queued.is_text_chat_replay()
                && queued.row().author() == crate::meerkat_machine::dsl::LiveContextRowAuthor::User
            {
                // A new user turn between two receipts can strand the reply
                // behind the open turn (S98). Offer only an adjacent reply
                // already present in this commit. Never wait for a future row.
                next_cursor.checked_add(1).and_then(|reply_cursor| {
                    let reply_key = (session_id.clone(), reply_cursor);
                    let rows = self
                        .shared
                        .live_context_queued_rows
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let reply = rows.get(&reply_key)?;
                    (reply.is_text_chat_replay()
                        && reply.row().author()
                            == crate::meerkat_machine::dsl::LiveContextRowAuthor::Assistant
                        && reply.row().store_commit_authority()
                            == queued.row().store_commit_authority()
                        && reply.provider_context().is_some())
                    .then(|| vec![(key.clone(), queued.clone()), (reply_key, reply.clone())])
                })
            } else {
                None
            };
            let batch = if let Some(run) = batch_rows {
                self.authorize_live_context_quiet_batch(&run)
                    .await?
                    .map(|authority| (authority, run))
            } else {
                None
            };
            let (authority, context, carried) = if let Some((authority, run)) = batch {
                let context = run
                    .iter()
                    .filter_map(|(_, row)| row.provider_context())
                    .collect::<Vec<_>>()
                    .join("\n");
                (authority, context, run)
            } else {
                let authority = match self.authorize_queued_live_context_append(&queued).await? {
                    crate::live_execution::LiveContextAppendAdmission::Authorized(authority) => {
                        authority
                    }
                    crate::live_execution::LiveContextAppendAdmission::Deferred => return Ok(()),
                    crate::live_execution::LiveContextAppendAdmission::AlreadyCovered => {
                        self.shared
                            .live_context_queued_rows
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .remove(&key);
                        continue;
                    }
                };
                // A typed row superseded by newer heard speech (generated edge
                // AuthorizeLiveContextAppendSuperseded) travels together with the
                // speech rows that superseded it, in canonical order: sent alone,
                // the model spoke its stale value before the correction's replay
                // arrived (S99). The later rows still replay on their own edges.
                let context = if authority.kind()
                    == crate::live_execution::LiveContextAppendKind::SupersededTypedRow
                {
                    let queued_rows = self
                        .shared
                        .live_context_queued_rows
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let mut superseding: Vec<(u64, String)> = queued_rows
                        .iter()
                        .filter(|((row_session, row_cursor), row)| {
                            row_session == session_id
                                && *row_cursor > next_cursor
                                && row.is_heard_speech_replay()
                        })
                        .filter_map(|((_, row_cursor), row)| {
                            row.provider_context()
                                .map(|text| (*row_cursor, text.to_string()))
                        })
                        .collect();
                    drop(queued_rows);
                    superseding.sort_by_key(|(row_cursor, _)| *row_cursor);
                    // The generated edge guarantees a later queued heard-speech
                    // row; an empty set means runtime custody diverged from it.
                    // Fail closed rather than send the typed row without its
                    // correction (the S99 failure mode).
                    // The typed author decides whether the row may still be an
                    // open request: a typed turn's reply never is (#1629).
                    let role = if queued.row().author()
                        == crate::meerkat_machine::dsl::LiveContextRowAuthor::User
                    {
                        crate::live_execution::SupersededTypedRowRole::UserInput
                    } else {
                        crate::live_execution::SupersededTypedRowRole::Reply
                    };
                    crate::live_execution::superseded_typed_row_context(
                    &context,
                    role,
                    superseding.iter().map(|(_, text)| text.as_str()),
                )
                .ok_or_else(|| {
                    debug_assert!(
                        false,
                        "superseded typed row authorized without a queued superseding speech row"
                    );
                    tracing::error!(
                        session_id = %session_id,
                        channel_id = %channel_id,
                        cursor = next_cursor,
                        "live context invariant breach: superseded typed row has no queued superseding speech row; not sending it bare"
                    );
                    RuntimeDriverError::Internal(
                        "superseded typed row authorized without a queued superseding speech row"
                            .to_string(),
                    )
                })?
                } else if authority.kind()
                    == crate::live_execution::LiveContextAppendKind::RuntimeWorkReplay
                    && let Some(title) = queued.row().interaction_id().and_then(|interaction| {
                        self.post_close_result_title(session_id, interaction)
                    })
                {
                    crate::live_execution::post_close_result_context(&title, &context)
                } else {
                    context
                };
                (authority, context, vec![(key.clone(), queued.clone())])
            };
            drop(projection_guard);
            let (returned_authority, outcome) = host
                .append_context(authority, context)
                .await
                .map_err(RuntimeDriverError::Internal)?;
            let projection_guard = projection_gate.lock().await;
            let resolution = self
                .resolve_live_context_append(
                    binding.runtime_id(),
                    binding.fence_token(),
                    binding.generation(),
                    &returned_authority,
                    outcome,
                )
                .await?;
            match resolution {
                crate::live_execution::LiveContextAppendResolution::Resolved(receipt)
                    if receipt.outcome()
                        == meerkat_core::LiveAppendDeliveryOutcome::Acknowledged =>
                {
                    let mut queued_rows = self
                        .shared
                        .live_context_queued_rows
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    for (carried_key, _) in &carried {
                        queued_rows.remove(carried_key);
                    }
                }
                crate::live_execution::LiveContextAppendResolution::Resolved(receipt) => {
                    // A rejected append is offered again row by row: each
                    // carried row is queued afresh under its own cursor.
                    for (carried_key, carried_row) in carried {
                        if receipt.retry_allowed() {
                            let retry = self
                                .enqueue_live_context_row(&binding, carried_row.row().clone())
                                .await?;
                            self.shared
                                .live_context_queued_rows
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .insert(carried_key, retry);
                        } else {
                            self.shared
                                .live_context_queued_rows
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .remove(&carried_key);
                        }
                    }
                    return Ok(());
                }
                crate::live_execution::LiveContextAppendResolution::AmbiguityRecovery(recovery) => {
                    // Generated ambiguity resolution is the terminal no-retry
                    // authority for this append. Release local row custody
                    // before physical replacement realization so a host I/O
                    // failure can never make the old append retryable again.
                    // The authorization also ended every row the
                    // replacement's seed carries; release those too.
                    {
                        let mut queued_rows = self
                            .shared
                            .live_context_queued_rows
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        for (carried_key, _) in &carried {
                            queued_rows.remove(carried_key);
                        }
                    }
                    self.retain_live_context_rows_owed_by_generated_outbox(session_id)
                        .await?;
                    drop(projection_guard);
                    let closing = recovery.closing_channel_id().clone();
                    let replacement = recovery.replacement_channel_id().clone();
                    if let Err(error) = host.recover_ambiguous_append(recovery).await {
                        // The replacement was never realized: end its
                        // obligation instead of leaving it live forever.
                        self.cancel_unrealized_live_recovery_obligation(
                            session_id,
                            &closing,
                            &replacement,
                        )
                        .await?;
                        return Err(RuntimeDriverError::Internal(error));
                    }
                    return Ok(());
                }
            }
        }
    }

    /// Admit one exact SessionDocument-classified committed row into the
    /// generated per-session live-context outbox.
    #[cfg(feature = "live")]
    pub async fn enqueue_live_context_row(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
        row: crate::live_context_mirror::CommittedLiveContextRow,
    ) -> Result<crate::live_execution::LiveContextQueuedRow, RuntimeDriverError> {
        if row.session_id() != binding.session_id() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "committed live-context row belongs to another session".to_string(),
            });
        }
        let append_id = uuid::Uuid::new_v4().to_string();
        let disposition = match row.disposition() {
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::MirrorParentText => {
                crate::meerkat_machine::dsl::LiveContextRowDisposition::MirrorParentText
            }
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::AlreadyPresentInLiveChannel => {
                crate::meerkat_machine::dsl::LiveContextRowDisposition::AlreadyPresentInLiveChannel
            }
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::AssistantObservation => {
                crate::meerkat_machine::dsl::LiveContextRowDisposition::AssistantObservation
            }
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::ExcludedFromLiveContext => {
                crate::meerkat_machine::dsl::LiveContextRowDisposition::ExcludedFromLiveContext
            }
        };
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(binding.session_id())
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                binding.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::EnqueueLiveContextRow {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    append_id: append_id.clone(),
                    canonical_cursor: row.canonical_row_sequence(),
                    content_digest: row.content_digest().to_string(),
                    commit_authority_token: row.store_commit_authority().to_string(),
                    disposition,
                    payload_availability: row.payload_availability(),
                    row_source: row.source(),
                    row_author: row.author(),
                    observation_id: row.observation_id().map(ToString::to_string),
                },
                "EnqueueLiveContextRow",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(queued) =
                crate::live_execution::LiveContextQueuedRow::from_generated_effect(
                    binding,
                    &append_id,
                    row.clone(),
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(queued);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated context enqueue emitted no matching custody effect".to_string(),
        ))
    }

    /// Advance canonical coverage for an exact queued row that requires no
    /// provider send, including already-present live transcript rows.
    pub async fn advance_live_context_canonical_coverage(
        &self,
        queued: &crate::live_execution::LiveContextQueuedRow,
    ) -> Result<crate::live_execution::LiveContextCanonicalCoverageReceipt, RuntimeDriverError>
    {
        let binding = queued.binding();
        let next_cursor = queued.row().canonical_row_sequence();
        let previous_cursor =
            next_cursor
                .checked_sub(1)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "canonical live-context row sequence must be one-based".to_string(),
                })?;
        let disposition = match queued.row().disposition() {
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::AlreadyPresentInLiveChannel => {
                crate::meerkat_machine::dsl::LiveContextRowDisposition::AlreadyPresentInLiveChannel
            }
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::ExcludedFromLiveContext => {
                crate::meerkat_machine::dsl::LiveContextRowDisposition::ExcludedFromLiveContext
            }
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::AssistantObservation => {
                crate::meerkat_machine::dsl::LiveContextRowDisposition::ExcludedFromLiveContext
            }
            meerkat_core::generated::session_document::LiveContextCommittedRowDisposition::MirrorParentText => {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "mirrorable live-context row requires provider append authorization"
                        .to_string(),
                });
            }
        };
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(binding.session_id())
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                binding.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::AdvanceLiveContextCanonicalCoverage {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    append_id: queued.append_id().to_string(),
                    previous_cursor,
                    next_cursor,
                    disposition,
                },
                "AdvanceLiveContextCanonicalCoverage",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(receipt) =
                crate::live_execution::LiveContextCanonicalCoverageReceipt::from_generated_effect(
                    queued, effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(receipt);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated canonical coverage advance emitted no matching receipt".to_string(),
        ))
    }

    /// Mint pre-send authority for the exact mirrorable head of the generated
    /// live-context outbox. Generated state rejects active provider turns.
    pub async fn authorize_queued_live_context_append(
        &self,
        queued: &crate::live_execution::LiveContextQueuedRow,
    ) -> Result<crate::live_execution::LiveContextAppendAdmission, RuntimeDriverError> {
        if queued.provider_context().is_none() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "queued live-context row has no provider context payload".to_string(),
            });
        }
        let binding = queued.binding();
        let next_cursor = queued.row().canonical_row_sequence();
        let previous_cursor =
            next_cursor
                .checked_sub(1)
                .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                    reason: "canonical live-context row sequence must be one-based".to_string(),
                })?;
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(binding.session_id())
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                binding.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveContextAppend {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    append_id: queued.append_id().to_string(),
                    previous_cursor,
                    next_cursor,
                },
                "AuthorizeLiveContextAppend",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            use crate::meerkat_machine::dsl::MeerkatMachineEffect;
            match effect {
                MeerkatMachineEffect::LiveContextAppendDeferred {
                    channel_id,
                    append_id,
                    previous_cursor: previous,
                    next_cursor: next,
                } if channel_id == binding.channel_id().as_str()
                    && append_id == queued.append_id()
                    && *previous == previous_cursor
                    && *next == next_cursor =>
                {
                    return Ok(crate::live_execution::LiveContextAppendAdmission::Deferred);
                }
                MeerkatMachineEffect::LiveContextAppendAlreadyCovered {
                    channel_id,
                    append_id,
                    previous_cursor: previous,
                    next_cursor: next,
                } if channel_id == binding.channel_id().as_str()
                    && append_id == queued.append_id()
                    && *previous == previous_cursor
                    && *next == next_cursor =>
                {
                    return Ok(crate::live_execution::LiveContextAppendAdmission::AlreadyCovered);
                }
                _ => {}
            }
            if let Some(authority) =
                crate::live_execution::LiveContextAppendAuthority::from_queued_generated_effect(
                    queued, effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(
                    crate::live_execution::LiveContextAppendAdmission::Authorized(authority),
                );
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated context append authorization emitted no matching authority effect"
                .to_string(),
        ))
    }

    /// Authorize a heard-speech run or one text-chat pair at the
    /// outbox head (generated edge AuthorizeLiveContextCausalTailBatch).
    /// `None` when the generated state refuses the run as one append (a
    /// typed refusal leaves it unchanged); the caller then takes the
    /// ordinary one-row edge, which owns the typed deferrals.
    #[cfg(feature = "live")]
    pub(crate) async fn authorize_live_context_quiet_batch(
        &self,
        run: &[(
            (SessionId, u64),
            crate::live_execution::LiveContextQueuedRow,
        )],
    ) -> Result<Option<crate::live_execution::LiveContextAppendAuthority>, RuntimeDriverError> {
        let (Some((_, head)), Some(((_, last_cursor), _))) = (run.first(), run.last()) else {
            return Ok(None);
        };
        let binding = head.binding();
        let next_cursor = *last_cursor;
        let previous_cursor = head
            .row()
            .canonical_row_sequence()
            .checked_sub(1)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "canonical live-context row sequence must be one-based".to_string(),
            })?;
        let tail_cursors: std::collections::BTreeSet<u64> =
            run.iter().map(|((_, row_cursor), _)| *row_cursor).collect();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(binding.session_id())
            .await?;
        let effects = match self
            .apply_session_dsl_input_typed(
                binding.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveContextCausalTailBatch {
                    channel_id: binding.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    append_id: head.append_id().to_string(),
                    previous_cursor,
                    next_cursor,
                    tail_cursors,
                },
                "AuthorizeLiveContextCausalTailBatch",
            )
            .await
        {
            Ok((_, effects)) => effects,
            // A typed refusal: the run cannot go as one append now.
            Err(RuntimeDriverError::ValidationFailed { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        for effect in effects.as_slice() {
            if let Some(authority) =
                crate::live_execution::LiveContextAppendAuthority::from_quiet_batch_effect(
                    head,
                    previous_cursor,
                    next_cursor,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(Some(authority));
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated quiet batch authorization emitted no matching authority effect".to_string(),
        ))
    }

    /// Resolve the delivery of one exact pre-authorized context append.
    pub async fn resolve_live_context_append(
        &self,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        authority: &crate::live_execution::LiveContextAppendAuthority,
        outcome: meerkat_core::LiveAppendDeliveryOutcome,
    ) -> Result<crate::live_execution::LiveContextAppendResolution, RuntimeDriverError> {
        let session_id = authority.session_id();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let observation = match outcome {
            meerkat_core::LiveAppendDeliveryOutcome::Acknowledged => {
                crate::meerkat_machine::dsl::LiveContextAppendObservation::Delivered
            }
            meerkat_core::LiveAppendDeliveryOutcome::Rejected => {
                crate::meerkat_machine::dsl::LiveContextAppendObservation::Rejected
            }
            meerkat_core::LiveAppendDeliveryOutcome::Ambiguous => {
                crate::meerkat_machine::dsl::LiveContextAppendObservation::Ambiguous
            }
            meerkat_core::LiveAppendDeliveryOutcome::InterruptedByClose => {
                crate::meerkat_machine::dsl::LiveContextAppendObservation::InterruptedByClose
            }
        };
        let replacement_channel_id =
            matches!(outcome, meerkat_core::LiveAppendDeliveryOutcome::Ambiguous)
                .then(|| meerkat_core::LiveChannelId::new(uuid::Uuid::new_v4().to_string()));
        let canonical_seed_cursor = if replacement_channel_id.is_some() {
            let state = self.session_dsl_state(session_id).await.map_err(|reason| {
                RuntimeDriverError::ValidationFailed {
                    reason: reason.to_string(),
                }
            })?;
            known_live_context_canonical_cursor(&state, authority.channel_id().as_str())?
        } else {
            0
        };
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveContextAppend {
                    channel_id: authority.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        runtime_id,
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    append_id: authority.append_id().to_string(),
                    previous_cursor: authority.previous_cursor(),
                    next_cursor: authority.next_cursor(),
                    replacement_channel_id: replacement_channel_id
                        .as_ref()
                        .map_or_else(String::new, ToString::to_string),
                    observation,
                    canonical_seed_cursor,
                },
                "ResolveLiveContextAppend",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(receipt) =
                crate::live_execution::LiveContextAppendResolutionReceipt::from_generated_effect(
                    authority, outcome, effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(crate::live_execution::LiveContextAppendResolution::Resolved(receipt));
            }
            if let Some(replacement_channel_id) = replacement_channel_id.as_ref()
                && let Some(recovery) = crate::live_execution::LiveContextAmbiguityRecoveryAuthority::from_generated_effect(
                    authority,
                    replacement_channel_id,
                    canonical_seed_cursor,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(
                    crate::live_execution::LiveContextAppendResolution::AmbiguityRecovery(
                        recovery,
                    ),
                );
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated context append resolution emitted no matching authority effect".to_string(),
        ))
    }

    /// Atomically accept the exact replacement WebRTC answer and bind its
    /// execution after provider SessionReady acknowledges its actual seed.
    /// Generated authority separately validates a concurrent reservation
    /// against the pinned recovery cursor without claiming it was delivered.
    #[cfg(feature = "live")]
    pub async fn accept_live_context_recovery_webrtc_answer_and_bind_execution(
        &self,
        provider_binding: &meerkat_live::ProviderWebrtcBinding,
        bound_ready: &meerkat_live::ProviderWebrtcBoundReadyReceipt,
        answer_observation_sequence: u64,
        recovery: &crate::live_execution::LiveContextAmbiguityRecoveryAuthority,
    ) -> Result<LiveWebrtcAnswerExecutionBindingAuthority, RuntimeDriverError> {
        if provider_binding.session_id() != recovery.session_id()
            || provider_binding.channel_id() != recovery.replacement_channel_id()
            || provider_binding.runtime_fence().get() != recovery.fence_token()
            || provider_binding.runtime_generation().get() != recovery.generation()
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason:
                    "provider recovery binding does not match exact generated recovery authority"
                        .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(recovery.session_id())
            .await?;
        let state = self
            .session_dsl_state(recovery.session_id())
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            })?;
        let dsl_runtime_id = state.active_runtime_id.clone().ok_or_else(|| {
            RuntimeDriverError::ValidationFailed {
                reason: "atomic recovery answer has no active generated runtime binding"
                    .to_string(),
            }
        })?;
        if dsl_runtime_id.0.as_str() != recovery.runtime_id().0.as_str()
            || state.active_fence_token
                != Some(crate::meerkat_machine::dsl::FenceToken::from_domain(
                    recovery.fence_token(),
                ))
            || state.active_runtime_generation
                != Some(crate::meerkat_machine::dsl::Generation::from_domain(
                    recovery.generation(),
                ))
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason:
                    "generated recovery authority does not match the active runtime incarnation"
                        .to_string(),
            });
        }
        let canonical_seed_cursor = bound_ready
            .__consume_for_generated_bind(provider_binding)
            .map_err(|error| RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "provider recovery bound-ready authority rejected: {}",
                    error.reason_code()
                ),
            })?;
        let activation_receipt = uuid::Uuid::new_v4().to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                recovery.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::BindLiveContextRecoveryChannel {
                    activation_receipt: activation_receipt.clone(),
                    session_id: recovery.session_id().to_string(),
                    closing_channel_id: recovery.closing_channel_id().to_string(),
                    replacement_channel_id: recovery.replacement_channel_id().to_string(),
                    answer_observation_sequence,
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        recovery.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        recovery.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        recovery.generation(),
                    ),
                    append_id: recovery.append_id().to_string(),
                    canonical_seed_cursor,
                },
                "BindLiveContextRecoveryChannel",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            let crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveContextRecoveryChannelBound {
                activation_receipt: effect_activation,
                session_id,
                closing_channel_id,
                replacement_channel_id,
                append_id,
                canonical_seed_cursor: effect_seed_cursor,
                status,
                answered,
                sequence,
                answer_observation_sequence: effect_answer_sequence,
                runtime_id,
                fence_token,
                generation,
            } = effect else {
                continue;
            };
            if session_id != &recovery.session_id().to_string()
                || closing_channel_id != recovery.closing_channel_id().as_str()
                || replacement_channel_id != recovery.replacement_channel_id().as_str()
                || append_id != recovery.append_id()
                || effect_activation != &activation_receipt
                || *effect_seed_cursor != canonical_seed_cursor
                || *effect_answer_sequence != answer_observation_sequence
                || runtime_id.0.as_str() != recovery.runtime_id().0.as_str()
                || fence_token.0 != recovery.fence_token()
                || generation.0 != recovery.generation()
            {
                return Err(RuntimeDriverError::Internal(
                    "atomic recovery WebRTC answer binding effect did not match exact authority input"
                        .to_string(),
                ));
            }
            let answer = LiveWebrtcAnswerResultAuthority {
                status: *status,
                answered: *answered,
                sequence: *sequence,
                answer_observation_sequence: *effect_answer_sequence,
            };
            let binding = crate::live_execution::LiveDelegationRuntimeBinding::new(
                recovery.session_id().clone(),
                recovery.replacement_channel_id().clone(),
                recovery.runtime_id().clone(),
                recovery.fence_token(),
                recovery.generation(),
            );
            self.shared
                .live_context_queued_rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .retain(|(queued_session, sequence), _| {
                    queued_session != recovery.session_id() || *sequence > canonical_seed_cursor
                });
            return Ok(LiveWebrtcAnswerExecutionBindingAuthority::new_active(
                answer,
                binding,
                activation_receipt,
            ));
        }
        Err(RuntimeDriverError::Internal(
            "atomic recovery WebRTC answer binding emitted no matching generated effect"
                .to_string(),
        ))
    }

    /// Atomic answer-and-bind for a replacement channel authorized by one
    /// ambiguous delegation-result delivery. This is distinct from canonical
    /// context recovery and joins the exact operation plus result digest.
    #[cfg(feature = "live")]
    pub async fn accept_live_delegation_result_recovery_webrtc_answer_and_bind_execution(
        &self,
        provider_binding: &meerkat_live::ProviderWebrtcBinding,
        bound_ready: &meerkat_live::ProviderWebrtcBoundReadyReceipt,
        answer_observation_sequence: u64,
        recovery: &crate::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority,
    ) -> Result<LiveWebrtcAnswerExecutionBindingAuthority, RuntimeDriverError> {
        if provider_binding.session_id() != recovery.session_id()
            || provider_binding.channel_id() != recovery.replacement_channel_id()
            || provider_binding.runtime_fence().get() != recovery.fence_token()
            || provider_binding.runtime_generation().get() != recovery.generation()
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "provider result-recovery binding does not match exact generated authority"
                    .to_string(),
            });
        }
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(recovery.session_id())
            .await?;
        let state = self
            .session_dsl_state(recovery.session_id())
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            })?;
        let dsl_runtime_id = state.active_runtime_id.clone().ok_or_else(|| {
            RuntimeDriverError::ValidationFailed {
                reason: "atomic result-recovery answer has no active runtime identity".to_string(),
            }
        })?;
        if dsl_runtime_id.0.as_str() != recovery.runtime_id().0.as_str()
            || state.active_fence_token
                != Some(crate::meerkat_machine::dsl::FenceToken::from_domain(
                    recovery.fence_token(),
                ))
            || state.active_runtime_generation
                != Some(crate::meerkat_machine::dsl::Generation::from_domain(
                    recovery.generation(),
                ))
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "result-recovery authority does not match active runtime incarnation"
                    .to_string(),
            });
        }
        let canonical_seed_cursor = bound_ready
            .__consume_for_generated_bind(provider_binding)
            .map_err(|error| RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "provider result-recovery bound-ready authority rejected: {}",
                    error.reason_code()
                ),
            })?;
        let operation = recovery.delivery().operation();
        let activation_receipt = uuid::Uuid::new_v4().to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                recovery.session_id(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::BindLiveDelegationResultRecoveryChannel {
                    activation_receipt: activation_receipt.clone(),
                    session_id: recovery.session_id().to_string(),
                    closing_channel_id: recovery.closing_channel_id().to_string(),
                    replacement_channel_id: recovery.replacement_channel_id().to_string(),
                    answer_observation_sequence,
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        recovery.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        recovery.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        recovery.generation(),
                    ),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    result_digest: recovery.delivery().result_digest().to_string(),
                    canonical_seed_cursor,
                },
                "BindLiveDelegationResultRecoveryChannel",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            let crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationResultRecoveryChannelBound {
                activation_receipt: effect_activation,
                session_id,
                closing_channel_id,
                replacement_channel_id,
                operation_id,
                result_digest,
                canonical_seed_cursor: effect_seed_cursor,
                status,
                answered,
                sequence,
                answer_observation_sequence: effect_answer_sequence,
                runtime_id,
                fence_token,
                generation,
            } = effect else {
                continue;
            };
            if session_id != &recovery.session_id().to_string()
                || closing_channel_id != recovery.closing_channel_id().as_str()
                || replacement_channel_id != recovery.replacement_channel_id().as_str()
                || operation_id
                    != &crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    )
                || result_digest != recovery.delivery().result_digest()
                || effect_activation != &activation_receipt
                || *effect_seed_cursor != canonical_seed_cursor
                || *effect_answer_sequence != answer_observation_sequence
                || runtime_id.0.as_str() != recovery.runtime_id().0.as_str()
                || fence_token.0 != recovery.fence_token()
                || generation.0 != recovery.generation()
            {
                return Err(RuntimeDriverError::Internal(
                    "atomic result-recovery answer binding effect mismatched exact authority"
                        .to_string(),
                ));
            }
            let answer = LiveWebrtcAnswerResultAuthority {
                status: *status,
                answered: *answered,
                sequence: *sequence,
                answer_observation_sequence: *effect_answer_sequence,
            };
            let binding = crate::live_execution::LiveDelegationRuntimeBinding::new(
                recovery.session_id().clone(),
                recovery.replacement_channel_id().clone(),
                recovery.runtime_id().clone(),
                recovery.fence_token(),
                recovery.generation(),
            );
            self.shared
                .live_context_queued_rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .retain(|(queued_session, sequence), _| {
                    queued_session != recovery.session_id() || *sequence > canonical_seed_cursor
                });
            return Ok(LiveWebrtcAnswerExecutionBindingAuthority::new_active(
                answer,
                binding,
                activation_receipt,
            ));
        }
        Err(RuntimeDriverError::Internal(
            "atomic result-recovery answer binding emitted no exact generated effect".to_string(),
        ))
    }

    /// Mint pre-send authority for the exact confirmed delegation result.
    pub async fn authorize_live_delegation_result_release(
        &self,
        session_id: &SessionId,
        runtime_id: &crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
        operation: &meerkat_core::exact_operation::ExactOperationIdentity<
            meerkat_core::LiveUserTurnCorrelation,
        >,
        reconciliation: &crate::live_execution::LiveHandoffReconciliationReceipt,
    ) -> Result<crate::live_execution::LiveDelegationResultReleaseAuthority, RuntimeDriverError>
    {
        if reconciliation.admission().session_id() != session_id
            || reconciliation.admission().operation() != operation
            || reconciliation.disposition() != meerkat_core::LiveHandoffReconciliation::Confirmed
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live result release does not match the exact confirmed session operation"
                    .to_string(),
            });
        }
        let correlation = operation.domain_correlation();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        if state
            .live_result_released_operations
            .contains(&operation_id)
        {
            let disposition = match state
                .live_result_release_disposition_by_operation
                .get(&operation_id)
                .copied()
            {
                Some(crate::meerkat_machine::dsl::LiveDelegationResultDisposition::OpenTurn) => {
                    meerkat_core::LiveResultDisposition::OpenTurn
                }
                Some(
                    crate::meerkat_machine::dsl::LiveDelegationResultDisposition::DeferredContext,
                ) => meerkat_core::LiveResultDisposition::DeferredContext,
                None => {
                    return Err(RuntimeDriverError::Internal(
                        "committed live result release has no disposition".to_string(),
                    ));
                }
            };
            return Ok(
                crate::live_execution::LiveDelegationResultReleaseAuthority::from_recovered_generated_state(
                    session_id,
                    operation,
                    disposition,
                ),
            );
        }
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
                    channel_id: correlation.channel_id().to_string(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(runtime_id),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    provider_turn_correlation: correlation.provider().user_turn_id().to_string(),
                },
                "AuthorizeLiveDelegationResultRelease",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            let expected_disposition = match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationResultReleaseAuthorized {
                    disposition: crate::meerkat_machine::dsl::LiveDelegationResultDisposition::OpenTurn,
                    ..
                } => meerkat_core::LiveResultDisposition::OpenTurn,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveDelegationResultReleaseAuthorized {
                    disposition: crate::meerkat_machine::dsl::LiveDelegationResultDisposition::DeferredContext,
                    ..
                } => meerkat_core::LiveResultDisposition::DeferredContext,
                _ => continue,
            };
            if let Some(authority) =
                crate::live_execution::LiveDelegationResultReleaseAuthority::from_generated_effect(
                    session_id,
                    operation,
                    reconciliation,
                    expected_disposition,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated result release authorization emitted no matching authority effect"
                .to_string(),
        ))
    }

    /// Mint the distinct one-use provider-context delivery authority for an
    /// exact released delegation result: the worker's answer, or the host
    /// sentence that stands in for an answer the worker did not give. The
    /// result text is digest-bound here and never enters the canonical
    /// SessionDocument cursor lifecycle.
    pub async fn authorize_live_delegation_result_delivery(
        &self,
        release: &crate::live_execution::LiveDelegationResultReleaseAuthority,
        result_text: &str,
    ) -> Result<crate::live_execution::LiveDelegationResultDeliveryAuthority, RuntimeDriverError>
    {
        if result_text.trim().is_empty() {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "live delegation result delivery text must not be empty".to_string(),
            });
        }
        let session_id = release.session_id();
        let operation = release.operation();
        let correlation = operation.domain_correlation();
        #[cfg(feature = "live")]
        self.wait_live_context_ready_for_results(session_id, correlation.channel_id())
            .await?;
        let channel = correlation.channel_id().to_string();
        let result_digest = crate::live_execution::live_delegation_result_digest(result_text);
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        if let Some(committed_digest) = state
            .live_result_delivery_digest_by_operation
            .get(&operation_id)
        {
            if committed_digest != &result_digest {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "live result delivery digest conflicts with committed generated state"
                        .to_string(),
                });
            }
            return Ok(
                crate::live_execution::LiveDelegationResultDeliveryAuthority::from_recovered_generated_state(
                    release,
                    committed_digest.clone(),
                ),
            );
        }
        let runtime_id = state
            .live_execution_runtime_id_by_channel
            .get(&channel)
            .cloned()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live result delivery has no generated runtime binding".to_string(),
            })?;
        let fence_token = state
            .live_execution_fence_by_channel
            .get(&channel)
            .copied()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live result delivery has no generated fence binding".to_string(),
            })?;
        let generation = state
            .live_execution_generation_by_channel
            .get(&channel)
            .copied()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live result delivery has no generated generation binding".to_string(),
            })?;
        let disposition = match release.disposition() {
            meerkat_core::LiveResultDisposition::OpenTurn => {
                crate::meerkat_machine::dsl::LiveDelegationResultDisposition::OpenTurn
            }
            meerkat_core::LiveResultDisposition::DeferredContext => {
                crate::meerkat_machine::dsl::LiveDelegationResultDisposition::DeferredContext
            }
        };
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
                    channel_id: channel,
                    runtime_id,
                    fence_token,
                    generation,
                    interaction_id: correlation.interaction_id().to_string(),
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    provider_turn_correlation: correlation.provider().user_turn_id().to_string(),
                    result_digest: result_digest.clone(),
                    disposition,
                },
                "AuthorizeLiveDelegationResultDelivery",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(authority) =
                crate::live_execution::LiveDelegationResultDeliveryAuthority::from_generated_effect(
                    release,
                    &result_digest,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(authority);
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated result delivery authorization emitted no matching authority effect"
                .to_string(),
        ))
    }

    /// Resolve the exact provider observation for one result-context send.
    /// Every observation is terminal; ambiguous delivery additionally carries
    /// generated recovery debt and can never be blindly replayed.
    pub async fn resolve_live_delegation_result_delivery(
        &self,
        authority: &crate::live_execution::LiveDelegationResultDeliveryAuthority,
        observation: crate::live_execution::LiveDelegationResultDeliveryObservation,
    ) -> Result<crate::live_execution::LiveDelegationResultDeliveryResolution, RuntimeDriverError>
    {
        let resolution = self
            .resolve_live_delegation_result_delivery_under_mutation_gate(authority, observation)
            .await?;
        // Runtime row custody exists only with live context mirroring.
        #[cfg(feature = "live")]
        if matches!(
            resolution,
            crate::live_execution::LiveDelegationResultDeliveryResolution::AmbiguityRecovery(_)
        ) {
            // The recovery authorization ended the outbox rows its
            // replacement's seed carries; release their runtime custody.
            let projection_gate = self.live_context_projection_gate(authority.session_id());
            let _projection_guard = projection_gate.lock().await;
            self.retain_live_context_rows_owed_by_generated_outbox(authority.session_id())
                .await?;
        }
        Ok(resolution)
    }

    async fn resolve_live_delegation_result_delivery_under_mutation_gate(
        &self,
        authority: &crate::live_execution::LiveDelegationResultDeliveryAuthority,
        observation: crate::live_execution::LiveDelegationResultDeliveryObservation,
    ) -> Result<crate::live_execution::LiveDelegationResultDeliveryResolution, RuntimeDriverError>
    {
        let session_id = authority.session_id();
        let operation = authority.operation();
        let channel = operation.domain_correlation().channel_id().to_string();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let operation_id =
            crate::meerkat_machine::dsl::OperationId::from_domain(operation.operation_id());
        if let Some(committed_observation) = state
            .live_result_delivery_observation_by_operation
            .get(&operation_id)
            .copied()
        {
            let committed_observation = match committed_observation {
                crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::Delivered => {
                    crate::live_execution::LiveDelegationResultDeliveryObservation::Delivered
                }
                crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::Rejected => {
                    crate::live_execution::LiveDelegationResultDeliveryObservation::Rejected
                }
                crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::Ambiguous => {
                    crate::live_execution::LiveDelegationResultDeliveryObservation::Ambiguous
                }
                crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::InterruptedByClose => {
                    crate::live_execution::LiveDelegationResultDeliveryObservation::InterruptedByClose
                }
            };
            if committed_observation != observation {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason:
                        "live result delivery observation conflicts with committed generated state"
                            .to_string(),
                });
            }
            if committed_observation
                != crate::live_execution::LiveDelegationResultDeliveryObservation::Ambiguous
            {
                let speech_disposition = if committed_observation
                    == crate::live_execution::LiveDelegationResultDeliveryObservation::InterruptedByClose {
                    crate::live_execution::LiveDelegationResultSpeechDisposition::Unmeasured
                } else if committed_observation
                    != crate::live_execution::LiveDelegationResultDeliveryObservation::Delivered
                {
                    crate::live_execution::LiveDelegationResultSpeechDisposition::NotDelivered
                } else if state
                    .live_result_speech_suppressed_operations
                    .contains(&operation_id)
                {
                    crate::live_execution::LiveDelegationResultSpeechDisposition::SuppressedByNewerUserTurn
                } else {
                    crate::live_execution::LiveDelegationResultSpeechDisposition::Eligible
                };
                return Ok(
                    crate::live_execution::LiveDelegationResultDeliveryResolution::Resolved(
                        crate::live_execution::LiveDelegationResultDeliveryReceipt::from_recovered_generated_state(
                            authority,
                            committed_observation,
                            speech_disposition,
                        ),
                    ),
                );
            }
            let replacement = state
                .live_result_recovery_replacement_by_channel
                .get(&channel)
                .cloned()
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "committed ambiguous live result has no replacement channel".to_string(),
                    )
                })?;
            let replacement_channel_id = meerkat_core::LiveChannelId::new(replacement);
            let seed_cursor = *state
                .live_result_recovery_seed_cursor_by_channel
                .get(&channel)
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "committed ambiguous live result has no seed cursor".to_string(),
                    )
                })?;
            let llm_identity = state
                .live_result_recovery_identity_by_channel
                .get(&channel)
                .cloned()
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "committed ambiguous live result has no execution identity".to_string(),
                    )
                })?
                .try_into()
                .map_err(|_| {
                    RuntimeDriverError::Internal(
                        "committed ambiguous live result has invalid execution identity"
                            .to_string(),
                    )
                })?;
            let recovery_runtime = state
                .live_result_recovery_runtime_id_by_channel
                .get(&channel)
                .cloned()
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "committed ambiguous live result has no runtime identity".to_string(),
                    )
                })?;
            let recovery_fence = state
                .live_result_recovery_fence_by_channel
                .get(&channel)
                .copied()
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "committed ambiguous live result has no fence".to_string(),
                    )
                })?;
            let recovery_generation = state
                .live_result_recovery_generation_by_channel
                .get(&channel)
                .copied()
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "committed ambiguous live result has no generation".to_string(),
                    )
                })?;
            return Ok(
                crate::live_execution::LiveDelegationResultDeliveryResolution::AmbiguityRecovery(
                    crate::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority::from_recovered_generated_state(
                        authority,
                        operation.domain_correlation().channel_id().clone(),
                        replacement_channel_id,
                        seed_cursor,
                        llm_identity,
                        crate::identifiers::LogicalRuntimeId::new(recovery_runtime.0),
                        recovery_fence.0,
                        recovery_generation.0,
                    ),
                ),
            );
        }
        let runtime_id = state
            .live_execution_runtime_id_by_channel
            .get(&channel)
            .cloned()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live result resolution has no generated runtime binding".to_string(),
            })?;
        let fence_token = state
            .live_execution_fence_by_channel
            .get(&channel)
            .copied()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live result resolution has no generated fence binding".to_string(),
            })?;
        let generation = state
            .live_execution_generation_by_channel
            .get(&channel)
            .copied()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "live result resolution has no generated generation binding".to_string(),
            })?;
        let dsl_observation = match observation {
            crate::live_execution::LiveDelegationResultDeliveryObservation::Delivered => {
                crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::Delivered
            }
            crate::live_execution::LiveDelegationResultDeliveryObservation::Rejected => {
                crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::Rejected
            }
            crate::live_execution::LiveDelegationResultDeliveryObservation::Ambiguous => {
                crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::Ambiguous
            }
            crate::live_execution::LiveDelegationResultDeliveryObservation::InterruptedByClose => {
                crate::meerkat_machine::dsl::LiveDelegationResultDeliveryObservation::InterruptedByClose
            }
        };
        let replacement_channel_id = matches!(
            observation,
            crate::live_execution::LiveDelegationResultDeliveryObservation::Ambiguous
        )
        .then(|| meerkat_core::LiveChannelId::new(uuid::Uuid::new_v4().to_string()));
        let canonical_seed_cursor = if replacement_channel_id.is_some() {
            known_live_context_canonical_cursor(&state, &channel)?
        } else {
            0
        };
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveDelegationResultDelivery {
                    channel_id: channel,
                    runtime_id,
                    fence_token,
                    generation,
                    operation_id: crate::meerkat_machine::dsl::OperationId::from_domain(
                        operation.operation_id(),
                    ),
                    result_digest: authority.result_digest().to_string(),
                    replacement_channel_id: replacement_channel_id
                        .as_ref()
                        .map_or_else(String::new, ToString::to_string),
                    observation: dsl_observation,
                    canonical_seed_cursor,
                },
                "ResolveLiveDelegationResultDelivery",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        for effect in effects.as_slice() {
            if let Some(receipt) =
                crate::live_execution::LiveDelegationResultDeliveryReceipt::from_generated_effect(
                    authority,
                    observation,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(
                    crate::live_execution::LiveDelegationResultDeliveryResolution::Resolved(
                        receipt,
                    ),
                );
            }
            if let Some(replacement_channel_id) = replacement_channel_id.as_ref()
                && let Some(recovery) = crate::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority::from_generated_effect(
                    authority,
                    replacement_channel_id,
                    effect,
                )
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?
            {
                return Ok(
                    crate::live_execution::LiveDelegationResultDeliveryResolution::AmbiguityRecovery(
                        recovery,
                    ),
                );
            }
        }
        Err(RuntimeDriverError::Internal(
            "generated result delivery resolution emitted no matching receipt effect".to_string(),
        ))
    }

    /// Hand committed ambiguity recovery authority to the installed recovery
    /// host. A host failure ends the recovery through the generated
    /// cancellation (its replacement was never realized and can never bind);
    /// callers must not retry result resolution or replay the provider
    /// context append.
    #[cfg(feature = "live")]
    pub async fn realize_live_delegation_result_ambiguity_recovery(
        &self,
        authority: crate::live_execution::LiveDelegationResultAmbiguityRecoveryAuthority,
    ) -> Result<(), RuntimeDriverError> {
        let session_id = authority.session_id().clone();
        let closing = authority.closing_channel_id().clone();
        let replacement = authority.replacement_channel_id().clone();
        let outcome = match self.live_context_mirror_host() {
            Some(host) => host
                .recover_ambiguous_delegation_result(authority)
                .await
                .map_err(RuntimeDriverError::Internal),
            None => Err(RuntimeDriverError::ValidationFailed {
                reason: "live result ambiguity recovery host is not installed".to_string(),
            }),
        };
        if outcome.is_err() {
            self.cancel_unrealized_live_recovery_obligation(&session_id, &closing, &replacement)
                .await?;
        }
        outcome
    }

    /// End an ambiguity recovery whose replacement was never admitted (its
    /// realization failed), through the generated cancellation, and release
    /// the runtime rows of the outbox rows only that replacement was owed.
    /// Returns whether an obligation was ended: a replacement that was
    /// admitted ends its recovery through its own close or abandonment, and a
    /// recovery already bound or cancelled needs nothing.
    #[cfg(feature = "live")]
    pub(crate) async fn cancel_unrealized_live_recovery_obligation(
        &self,
        session_id: &SessionId,
        closing: &meerkat_core::LiveChannelId,
        replacement: &meerkat_core::LiveChannelId,
    ) -> Result<bool, RuntimeDriverError> {
        let projection_gate = self.live_context_projection_gate(session_id);
        let _projection_guard = projection_gate.lock().await;
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let session_key = session_id.to_string();
        let closing = closing.to_string();
        let replacement = replacement.to_string();
        let owns = |recoveries: &std::collections::BTreeMap<String, String>| {
            recoveries.get(&closing) == Some(&replacement)
        };
        if !(owns(&state.live_context_recovery_replacement_by_channel)
            || owns(&state.live_result_recovery_replacement_by_channel))
            || state
                .live_cancelled_recovery_channels
                .contains(&replacement)
            || state
                .live_channel_session_by_channel
                .contains_key(&replacement)
        {
            return Ok(false);
        }
        // The exact complement the generated guard requires: a row stays only
        // while another live obligation or the active channel is still owed it.
        let other_live_obligation = state
            .live_context_recovery_replacement_by_channel
            .values()
            .chain(state.live_result_recovery_replacement_by_channel.values())
            .any(|other| {
                other != &replacement && !state.live_cancelled_recovery_channels.contains(other)
            });
        let active_floor = state
            .live_active_channel_by_session
            .get(&session_key)
            .and_then(|active| {
                state
                    .live_context_cursor_by_channel
                    .get(active)
                    .or_else(|| {
                        state
                            .live_experimental_staged_seed_cursor_by_channel
                            .get(active)
                    })
            })
            .copied();
        let keep = |append: &String| {
            other_live_obligation
                || state
                    .live_context_queued_cursor_by_append
                    .get(append)
                    .zip(active_floor)
                    .is_some_and(|(cursor, floor)| *cursor > floor)
        };
        let mut retained_sessions = state.live_context_queued_session_by_append.clone();
        retained_sessions.retain(|append, _| keep(append));
        let mut retained_cursors = state.live_context_queued_cursor_by_append.clone();
        retained_cursors.retain(|append, _| keep(append));
        let mut retained_digests = state.live_context_queued_digest_by_append.clone();
        retained_digests.retain(|append, _| keep(append));
        let mut retained_commits = state.live_context_queued_commit_token_by_append.clone();
        retained_commits.retain(|append, _| keep(append));
        let mut retained_dispositions = state.live_context_queued_disposition_by_append.clone();
        retained_dispositions.retain(|append, _| keep(append));
        let mut retained_append_by_cursor = state.live_context_queued_append_by_cursor.clone();
        retained_append_by_cursor.retain(|_, append| keep(append));
        self.apply_session_dsl_input(
            session_id,
            crate::meerkat_machine::dsl::MeerkatMachineInput::CancelLiveRecoveryObligation {
                session_id: session_key,
                closing_channel_id: closing,
                replacement_channel_id: replacement,
                retained_sessions,
                retained_cursors,
                retained_digests,
                retained_commits,
                retained_dispositions,
                retained_append_by_cursor,
            },
            "CancelLiveRecoveryObligation",
        )
        .await
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(session_id, "CancelLiveRecoveryObligation")
            .await?;
        self.retain_live_context_rows_owed_by_generated_outbox(session_id)
            .await?;
        Ok(true)
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_open_admission(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        llm_identity: &meerkat_core::SessionLlmIdentity,
    ) -> Result<LiveOpenAdmissionAuthority, RuntimeDriverError> {
        self.resolve_live_open_admission_with_member_turn_reasoning(
            session_id,
            channel_id,
            llm_identity,
            None,
        )
        .await
    }

    /// The one place this crate builds the live open admission and applies
    /// it: through the session apply, the seam that counts an admitted open
    /// for the quiescence read. The shipped admission calls it under the
    /// session's mutation gate; the test-support door calls it bare.
    #[cfg(any(feature = "live", test, feature = "test-support"))]
    async fn apply_live_open_admission(
        &self,
        session_id: &SessionId,
        channel_id: String,
        llm_identity: crate::meerkat_machine::dsl::SessionLlmIdentity,
        member_turn_reasoning: Option<crate::meerkat_machine::dsl::LiveMemberTurnReasoning>,
    ) -> Result<DslTransitionEffects, String> {
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveOpenAdmission {
                    session_id: session_id.to_string(),
                    channel_id,
                    llm_identity,
                    member_turn_reasoning,
                },
                "ResolveLiveOpenAdmission",
            )
            .await?;
        Ok(effects)
    }

    /// [`Self::resolve_live_open_admission`] sealing the reasoning-effort
    /// preference for the member turns this channel's delegations start
    /// (#1823). The machine keeps it on the admitted channel, keyed by its
    /// freshly minted id, and copies it into each worker start authorization.
    #[cfg(feature = "live")]
    pub async fn resolve_live_open_admission_with_member_turn_reasoning(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        llm_identity: &meerkat_core::SessionLlmIdentity,
        member_turn_reasoning: Option<
            meerkat_core::lifecycle::run_primitive::RequestReasoningPreference,
        >,
    ) -> Result<LiveOpenAdmissionAuthority, RuntimeDriverError> {
        // An unsupported level is refused before the admission can bind the
        // channel; it never degrades to an open without a preference.
        let member_turn_reasoning = member_turn_reasoning
            .map(crate::meerkat_machine::dsl::LiveMemberTurnReasoning::try_from_domain)
            .transpose()
            .map_err(|unsupported| RuntimeDriverError::ValidationFailed {
                reason: format!("live open member-turn reasoning refused: {unsupported}"),
            })?;
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let channel_id_string = channel_id.to_string();
        let effects = self
            .apply_live_open_admission(
                session_id,
                channel_id_string.clone(),
                crate::meerkat_machine::dsl::SessionLlmIdentity::from_domain(llm_identity),
                member_turn_reasoning,
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        let authority = effects.as_slice().iter().find_map(|effect| match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveOpenAdmissionResolved {
                session_id: effect_session_id,
                channel_id: effect_channel_id,
                bound_llm_identity,
                admitted,
                rejection,
                sequence,
            } if *effect_session_id == session_id.to_string()
                && *effect_channel_id == channel_id_string =>
            {
                Some(LiveOpenAdmissionAuthority::from_generated_effect(
                    session_id.clone(),
                    channel_id.clone(),
                    *admitted,
                    *rejection,
                    bound_llm_identity.clone(),
                    *sequence,
                ))
            }
            _ => None,
        });
        match authority {
            Some(authority) => authority.map_err(RuntimeDriverError::Internal),
            None => Err(RuntimeDriverError::Internal(format!(
                "ResolveLiveOpenAdmission for channel '{channel_id_string}' emitted no LiveOpenAdmissionResolved effect"
            ))),
        }
    }

    #[cfg(feature = "live")]
    pub async fn live_channel_bound_llm_identity(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> Result<Option<meerkat_core::SessionLlmIdentity>, RuntimeDriverError> {
        Ok(self
            .live_channel_binding(session_id, channel_id)
            .await?
            .map(crate::live_execution::LiveChannelBinding::into_identity))
    }

    /// The current generated binding of `channel_id` on `session_id`: the
    /// identity admitted at open plus the execution profile admitted for the
    /// channel. `None` when the channel is not bound to the session. Absence
    /// of a profile is the generated fact that the channel follows its
    /// session's identity; it is never inferred from identity inequality.
    #[cfg(feature = "live")]
    pub async fn live_channel_binding(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> Result<Option<crate::live_execution::LiveChannelBinding>, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let channel = channel_id.to_string();
        if state.live_channel_session_by_channel.get(&channel) != Some(&session_id.to_string()) {
            return Ok(None);
        }
        let Some(identity) = state
            .live_channel_identity_by_channel
            .get(&channel)
            .cloned()
        else {
            return Ok(None);
        };
        let identity = meerkat_core::SessionLlmIdentity::try_from(identity)
            .map_err(RuntimeDriverError::Internal)?;
        Ok(Some(crate::live_execution::LiveChannelBinding::new(
            identity,
            state
                .live_execution_profile_by_channel
                .get(&channel)
                .cloned(),
        )))
    }

    #[cfg(feature = "live")]
    pub async fn abandon_live_open_admission(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> Result<(), RuntimeDriverError> {
        let projection_gate = self.live_context_projection_gate(session_id);
        let _projection_guard = projection_gate.lock().await;
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        self.apply_session_dsl_input(
            session_id,
            crate::meerkat_machine::dsl::MeerkatMachineInput::AbandonLiveOpenAdmission {
                session_id: session_id.to_string(),
                channel_id: channel_id.to_string(),
            },
            "AbandonLiveOpenAdmission",
        )
        .await
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(session_id, "AbandonLiveOpenAdmission")
            .await?;
        self.retain_live_context_rows_owed_by_generated_outbox(session_id)
            .await
    }

    #[cfg(feature = "live")]
    pub async fn live_channel_is_active_for_session(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> bool {
        self.live_channel_activity_for_session(session_id, channel_id)
            .await
            .unwrap_or(false)
    }

    #[cfg(feature = "live")]
    /// Record that `channel_id`'s close-time assistant playback settlement
    /// was deferred past a running member turn. Refused while the channel
    /// is still bound: the debt exists only for a closed channel.
    pub async fn defer_live_close_settlement(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> Result<(), RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        self.apply_session_dsl_input(
            session_id,
            crate::meerkat_machine::dsl::MeerkatMachineInput::DeferLiveCloseSettlement {
                session_id: session_id.to_string(),
                channel_id: channel_id.to_string(),
            },
            "DeferLiveCloseSettlement",
        )
        .await
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        #[cfg(any(test, feature = "test-support"))]
        if self
            .test_fail_next_live_close_settlement_deferral
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            return Err(RuntimeDriverError::Internal(
                "injected failure persisting the deferred live close settlement".to_string(),
            ));
        }
        #[cfg(feature = "live")]
        self.persist_live_bridge_recovery_state(session_id, "DeferLiveCloseSettlement")
            .await?;
        Ok(())
    }

    /// Fail the next [`Self::defer_live_close_settlement`] after its machine
    /// transition, as a failed recovery-state persist does (test support).
    #[cfg(all(feature = "live", any(test, feature = "test-support")))]
    #[doc(hidden)]
    pub fn __fail_next_live_close_settlement_deferral_for_test(&self) {
        self.test_fail_next_live_close_settlement_deferral
            .store(true, std::sync::atomic::Ordering::Release);
    }

    #[cfg(feature = "live")]
    /// The deferred close-time playback settlement for `channel_id` ran.
    pub async fn resolve_live_close_settlement(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> Result<(), RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        self.apply_session_dsl_input(
            session_id,
            crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveCloseSettlement {
                session_id: session_id.to_string(),
                channel_id: channel_id.to_string(),
            },
            "ResolveLiveCloseSettlement",
        )
        .await
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        #[cfg(feature = "live")]
        self.persist_live_bridge_recovery_state(session_id, "ResolveLiveCloseSettlement")
            .await?;
        Ok(())
    }

    #[cfg(feature = "live")]
    /// Record, before `channel_id`'s close is recorded, that the close's
    /// host realization may replay deferred rows on this session after it,
    /// and take the custody that reports the replay's end. Only a close of
    /// a live channel calls this.
    ///
    /// The custody is counted for the session in this process first, before
    /// the machine is asked, and stays counted until its end was reported:
    /// from here on the quiescence read cannot answer quiet for the session
    /// on this close's account, whatever the machine answers below.
    ///
    /// The machine then admits the begin only while the channel is still
    /// bound to the session, so no instant shows the channel closed with a
    /// replay to come and no record of it. A begin the machine refused (the
    /// channel is not bound, a replay of it is already running, the session
    /// is gone or its durability degraded) leaves the custody counted and
    /// not recorded ([`LiveCloseReplayCustody::is_recorded`]): the session
    /// reads a replay as running until that custody ends, and no outcome is
    /// kept for it.
    ///
    /// Every close that can detach a replay takes one and ends it: at once
    /// when the close detached nothing, at the replay's end otherwise.
    ///
    /// Provisional and hidden: a seam between the runtime and the close's
    /// host realization, not a stable contract.
    #[doc(hidden)]
    pub async fn begin_live_close_replay(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> LiveCloseReplayCustody {
        let outstanding = self.enter_live_close_replay_custody(session_id).await;
        // The custody reports its end from its drop too, on the process's
        // cleanup runtime. Without one a dropped custody stays counted.
        let cleanup = match MachineCleanupTaskSpawner::acquire() {
            Ok(cleanup) => Some(cleanup),
            Err(error) => {
                tracing::warn!(
                    %session_id,
                    %channel_id,
                    %error,
                    "no cleanup runtime for a live close's replay custody: if its holder drops it, the session keeps reading a replay as running"
                );
                None
            }
        };
        let begun = async {
            let _mutation_guard = self
                .lock_current_durability_ready_session_mutation_gate(session_id)
                .await?;
            self.apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::BeginLiveCloseReplay {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                },
                "BeginLiveCloseReplay",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })
        }
        .await;
        let recorded = match begun {
            Ok(_) => true,
            Err(error) => {
                tracing::debug!(
                    %session_id,
                    %channel_id,
                    %error,
                    "the session machine did not record a live close's replay; its custody stays counted until it ends"
                );
                false
            }
        };
        LiveCloseReplayCustody::begun(self, session_id, channel_id, outstanding, recorded, cleanup)
    }

    /// Enter one close replay custody of `session_id` into this process's
    /// outstanding set. When the session has an entry the change is made
    /// inside a hold of its authority's lock, with a bump of its quiescence
    /// counter: a quiescence read samples the set and the counter under that
    /// lock, so it never sees one without the other.
    #[cfg(feature = "live")]
    async fn enter_live_close_replay_custody(&self, session_id: &SessionId) -> u64 {
        let sessions = self.sessions.read().await;
        match sessions.get(session_id) {
            Some(entry) => {
                let _authority = entry
                    .dsl_authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let custody = self.live_close_replay_custodies.enter(session_id);
                entry.quiescence.bump();
                custody
            }
            None => self.live_close_replay_custodies.enter(session_id),
        }
    }

    /// Take one close replay custody of `session_id` out of this process's
    /// outstanding set, as [`Self::enter_live_close_replay_custody`] put it
    /// in. The entry the session has now is the one whose counter moves,
    /// whichever entry the custody began under.
    #[cfg(feature = "live")]
    async fn leave_live_close_replay_custody(&self, session_id: &SessionId, custody: u64) {
        let sessions = self.sessions.read().await;
        match sessions.get(session_id) {
            Some(entry) => {
                let _authority = entry
                    .dsl_authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                self.live_close_replay_custodies.leave(session_id, custody);
                entry.quiescence.bump();
            }
            None => self.live_close_replay_custodies.leave(session_id, custody),
        }
    }

    /// A custody that was never begun, for a row that drives a close's
    /// deferred settlement on a fixture that closed its channel without the
    /// shipped close (test support). It is counted nowhere and reports
    /// nothing; no input is applied and no gate is taken to make it.
    #[cfg(all(feature = "live", any(test, feature = "test-support")))]
    #[doc(hidden)]
    pub fn __unrecorded_live_close_replay_custody_for_test(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> LiveCloseReplayCustody {
        LiveCloseReplayCustody::never_begun(self, session_id, channel_id)
    }

    #[cfg(feature = "live")]
    /// The one end of a close replay's custody, called only by
    /// [`LiveCloseReplayCustody`] (its report and its drop).
    ///
    /// When the machine recorded the begin, the end is reported to it first:
    /// this is the one place that builds `EndLiveCloseReplay`. The channel
    /// leaves the machine's set of running replays, and its outcome is kept
    /// with the channel when the channel is gone. The machine refuses an end
    /// for a channel whose replay is not running (a second report, or the
    /// report of an earlier entry's replay to a new entry of the session).
    /// Then the custody leaves this process's outstanding set, whatever the
    /// machine answered: the replay has ended.
    ///
    /// An end that is refused is not retried, because no later report could
    /// be accepted by the same authority. The session's mutation gate
    /// refuses only an entry whose durability degraded, and such an entry
    /// has no way back to ready: it keeps its authority, with the channel
    /// still in the running set, until its registration is replaced by an
    /// entry whose recovered authority holds no replay. Until then the read
    /// answers it as degraded. The session apply refuses only an entry that
    /// is draining for its unregister, and the machine only one that is
    /// destroyed or holds no such replay.
    pub(super) async fn end_live_close_replay(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        custody: u64,
        recorded: bool,
        outcome: crate::meerkat_machine::dsl::LiveCloseReplayOutcome,
    ) {
        if recorded {
            let ended = async {
                let _mutation_guard = self
                    .lock_current_durability_ready_session_mutation_gate(session_id)
                    .await?;
                self.apply_session_dsl_input(
                    session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::EndLiveCloseReplay {
                        session_id: session_id.to_string(),
                        channel_id: channel_id.to_string(),
                        outcome,
                    },
                    "EndLiveCloseReplay",
                )
                .await
                .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })
            }
            .await;
            if let Err(error) = ended {
                tracing::warn!(
                    %session_id,
                    %channel_id,
                    ?outcome,
                    %error,
                    "the end of a live close's replay could not be recorded in the session machine"
                );
            }
        }
        self.leave_live_close_replay_custody(session_id, custody)
            .await;
    }

    /// Check a durable playback target before admitting the next live channel.
    /// Keep the open lease through settlement. Any active channel prevents
    /// repair, as does a deferred settlement for this specific target.
    ///
    /// A close takes process custody before unbinding, even when the machine
    /// cannot record its replay. Sample both under the same authority lock so
    /// a detached replay, including one from a prior registration, wins.
    #[cfg(feature = "live")]
    pub async fn live_playback_owner_is_orphaned(
        &self,
        lease: &crate::member_live::MemberLiveLifecycleLease,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> bool {
        let session_id = lease.session_id();
        let sessions = self.sessions.read().await;
        let Some(entry) = sessions.get(session_id) else {
            return false;
        };
        if !lease.matches_gate(&entry.live_lifecycle_gate)
            || entry.require_durability_ready().is_err()
            || entry
                .registration_blocked_by_unregister(session_id)
                .is_some()
        {
            return false;
        }
        let Ok(authority) = entry.dsl_authority.lock() else {
            return false;
        };
        let state = authority.state();
        state.live_active_channel_by_session.is_empty()
            && !state
                .live_close_settlement_deferred_channels
                .contains(channel_id.as_str())
            && state.live_close_replay_running_channels.is_empty()
            && !self.live_close_replay_custodies.any(session_id)
    }

    #[cfg(feature = "live")]
    /// What the session shows of the replay a live channel's close detaches,
    /// or `None` when the session has no runtime entry. The value
    /// [`Self::session_quiescence`] answers as `live_close_replay`, for a
    /// caller that may wait for the session map and holds no comms runtime
    /// to pass. It changes nothing.
    #[doc(hidden)]
    pub async fn session_live_close_replay(
        &self,
        session_id: &SessionId,
    ) -> Option<crate::session_quiescence::SessionLiveCloseReplay> {
        let sessions = self.sessions.read().await;
        let entry = sessions.get(session_id)?;
        let authority = entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Some(crate::session_quiescence::SessionLiveCloseReplay::sample(
            authority.state(),
            &session_id.to_string(),
            self.live_close_replay_custodies.any(session_id),
        ))
    }

    /// Admit a live open of `channel_id` on `session_id` through the session
    /// apply, as the shipped admission is applied, and answer whether the
    /// machine admitted it (test support; needs no `live` feature). With the
    /// three doors below it lets a row of another crate drive the machine
    /// facts the quiescence read's `live_close_replay` is decided from. They
    /// apply the machine's own inputs and write no state beside them; no
    /// custody is taken, so the read follows the machine alone.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn __admit_live_open_for_test(
        &self,
        session_id: &SessionId,
        channel_id: &str,
    ) -> Result<bool, String> {
        let effects = self
            .apply_live_open_admission(
                session_id,
                channel_id.to_string(),
                crate::meerkat_machine::dsl::SessionLlmIdentity {
                    model: "live-close-replay-row".to_string(),
                    provider: crate::meerkat_machine::dsl::Provider::OpenAI,
                    self_hosted_server_id: None,
                    provider_params_repr: None,
                    auth_binding: None,
                },
                None,
            )
            .await?;
        Ok(effects.as_slice().iter().any(|effect| {
            matches!(
                effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveOpenAdmissionResolved {
                    admitted: true,
                    ..
                }
            )
        }))
    }

    /// Begin the replay of `channel_id`'s close in the session machine
    /// (`BeginLiveCloseReplay`), as the shipped close does before it records
    /// the close (test support; see [`Self::__admit_live_open_for_test`]).
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn __begin_live_close_replay_for_test(
        &self,
        session_id: &SessionId,
        channel_id: &str,
    ) -> Result<(), String> {
        self.apply_session_dsl_input(
            session_id,
            crate::meerkat_machine::dsl::MeerkatMachineInput::BeginLiveCloseReplay {
                session_id: session_id.to_string(),
                channel_id: channel_id.to_string(),
            },
            "BeginLiveCloseReplay",
        )
        .await
        .map(|_| ())
    }

    /// Record the close of `channel_id` in the session machine
    /// (`RecordLiveCloseClosed`), as the close result does (test support;
    /// see [`Self::__admit_live_open_for_test`]).
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn __record_live_close_for_test(
        &self,
        session_id: &SessionId,
        channel_id: &str,
    ) -> Result<(), String> {
        self.apply_session_dsl_input(
            session_id,
            crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveCloseClosed {
                session_id: session_id.to_string(),
                channel_id: channel_id.to_string(),
                close_observation_sequence: 1,
            },
            "RecordLiveCloseClosed",
        )
        .await
        .map(|_| ())
    }

    /// End the replay of `channel_id`'s close in the session machine with
    /// `outcome` (`EndLiveCloseReplay`), as the replay's custody does (test
    /// support; see [`Self::__admit_live_open_for_test`]).
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn __end_live_close_replay_for_test(
        &self,
        session_id: &SessionId,
        channel_id: &str,
        outcome: crate::meerkat_machine::dsl::LiveCloseReplayOutcome,
    ) -> Result<(), String> {
        self.apply_session_dsl_input(
            session_id,
            crate::meerkat_machine::dsl::MeerkatMachineInput::EndLiveCloseReplay {
                session_id: session_id.to_string(),
                channel_id: channel_id.to_string(),
                outcome,
            },
            "EndLiveCloseReplay",
        )
        .await
        .map(|_| ())
    }

    #[cfg(feature = "live")]
    /// Closed channels of `session_id` whose playback settlement is still
    /// deferred.
    pub async fn live_close_settlement_deferred_channels(
        &self,
        session_id: &SessionId,
    ) -> Vec<meerkat_live::LiveChannelId> {
        self.session_dsl_state(session_id)
            .await
            .map(|state| {
                state
                    .live_close_settlement_deferred_channels
                    .iter()
                    .map(|channel| meerkat_live::LiveChannelId::new(channel.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[cfg(feature = "live")]
    /// Observe commits of a session's machine authority: the generation
    /// advances once after every transition committed through the session's
    /// apply seam that changed the machine state. A refused input and a
    /// transition that leaves the state unchanged (an observation that only
    /// emits effects) do not advance it, so a waiter that applies an
    /// observation while retrying never wakes itself. It advances on every
    /// state-changing transition, including every transition that writes an
    /// `AuthorizeLiveDelegationResultRelease` guard input (result delivery
    /// resolution, which frees the channel's result slot; live close; open
    /// abandonment; transcript confirmation; worker terminal recording). A
    /// waiter marks the current generation seen, attempts its guarded
    /// transition, and on refusal awaits the next advance. `None` when the
    /// session has no runtime entry; the receiver reports closed once the
    /// entry it observed is removed. In-process only.
    pub async fn subscribe_session_machine_commits(
        &self,
        session_id: &SessionId,
    ) -> Option<crate::tokio::sync::watch::Receiver<u64>> {
        self.sessions
            .read()
            .await
            .get(session_id)
            .map(|entry| entry.dsl_commits.subscribe())
    }

    #[cfg(feature = "live")]
    /// Whether `channel_id` is the session's active live channel, or `None`
    /// when the session's machine state could not be read. A caller that
    /// acts on "inactive" (for example by merging a delegation result into
    /// the source member) must treat `None` as unknown and retry instead.
    pub async fn live_channel_activity_for_session(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> Option<bool> {
        let state = self.session_dsl_state(session_id).await.ok()?;
        Some(
            state
                .live_active_channel_by_session
                .get(&session_id.to_string())
                .is_some_and(|active| *active == channel_id.to_string()),
        )
    }

    #[cfg(feature = "live")]
    pub async fn live_session_for_active_channel(
        &self,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> Option<SessionId> {
        let channel_id = channel_id.to_string();
        let session_ids = {
            let sessions = self.sessions.read().await;
            sessions.keys().cloned().collect::<Vec<_>>()
        };

        for session_id in session_ids {
            let Ok(state) = self.session_dsl_state(&session_id).await else {
                continue;
            };
            if state
                .live_channel_session_by_channel
                .get(&channel_id)
                .is_some_and(|owner| owner == &session_id.to_string())
            {
                return Some(session_id);
            }
        }
        None
    }

    /// Read-only routing projection over generated live channel status
    /// authority. Active channels route through the active binding; closed
    /// retained channels route through the machine-owned close result map.
    #[cfg(feature = "live")]
    pub async fn live_session_for_status_channel(
        &self,
        channel_id: &meerkat_live::LiveChannelId,
    ) -> Option<SessionId> {
        let channel_id = channel_id.to_string();
        let session_ids = {
            let sessions = self.sessions.read().await;
            sessions.keys().cloned().collect::<Vec<_>>()
        };

        for session_id in session_ids {
            let Ok(state) = self.session_dsl_state(&session_id).await else {
                continue;
            };
            if state
                .live_channel_session_by_channel
                .get(&channel_id)
                .is_some_and(|owner| owner == &session_id.to_string())
                || state.live_close_status_by_channel.contains_key(&channel_id)
            {
                return Some(session_id);
            }
        }
        None
    }

    /// Read-only routing projection over generated WebRTC token-owner state.
    /// Admission still occurs only when the selected machine resolves the
    /// typed admission input.
    #[cfg(feature = "live")]
    pub async fn live_session_for_webrtc_token(&self, token: &str) -> Option<SessionId> {
        let session_ids = {
            let sessions = self.sessions.read().await;
            sessions.keys().cloned().collect::<Vec<_>>()
        };

        for session_id in session_ids {
            let Ok(state) = self.session_dsl_state(&session_id).await else {
                continue;
            };
            if state.live_webrtc_token_channel_by_token.contains_key(token) {
                return Some(session_id);
            }
        }
        None
    }

    /// Read-only routing projection over generated WebSocket token-owner
    /// state. The token lookup selects which machine receives the admission
    /// input; it does not decide token validity or public result class.
    #[cfg(feature = "live")]
    pub async fn live_session_for_websocket_token(&self, token: &str) -> Option<SessionId> {
        let session_ids = {
            let sessions = self.sessions.read().await;
            sessions.keys().cloned().collect::<Vec<_>>()
        };

        for session_id in session_ids {
            let Ok(state) = self.session_dsl_state(&session_id).await else {
                continue;
            };
            if state
                .live_websocket_token_channel_by_token
                .contains_key(token)
            {
                return Some(session_id);
            }
        }
        None
    }

    #[cfg(feature = "live")]
    pub async fn live_active_channel_for_session(
        &self,
        session_id: &SessionId,
    ) -> Option<meerkat_live::LiveChannelId> {
        self.session_dsl_state(session_id)
            .await
            .ok()
            .and_then(|state| {
                state
                    .live_active_channel_by_session
                    .get(&session_id.to_string())
                    .cloned()
            })
            .map(meerkat_live::LiveChannelId::new)
    }

    /// Read-only projection of the exact runtime generation/fence used to
    /// bind remote WebRTC transport custody. Absence is preserved so a remote
    /// answer strategy can fail closed; local WebRTC does not require these
    /// member-incarnation facts.
    #[cfg(feature = "live")]
    pub async fn live_webrtc_runtime_binding(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<meerkat_live::LiveWebrtcRuntimeBinding>, RuntimeDriverError> {
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        Ok(state
            .active_runtime_generation
            .zip(state.active_fence_token)
            .map(
                |(generation, fence)| meerkat_live::LiveWebrtcRuntimeBinding {
                    generation: generation.0,
                    fence: fence.0,
                },
            ))
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_refresh_queued_result(
        &self,
        session_id: &SessionId,
        acceptance: &meerkat_live::LiveRefreshQueueAcceptance,
    ) -> Result<LiveRefreshResultAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let channel_id = acceptance.channel_id().to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveRefreshQueued {
                    channel_id: channel_id.clone(),
                    queue_acceptance_sequence: acceptance.acceptance_sequence(),
                },
                "RecordLiveRefreshQueued",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveRefreshResultResolved {
                    channel_id: effect_channel_id,
                    status,
                    sequence,
                    queue_acceptance_sequence,
                } if *effect_channel_id == channel_id => Some(LiveRefreshResultAuthority {
                    status: *status,
                    sequence: *sequence,
                    queue_acceptance_sequence: *queue_acceptance_sequence,
                }),
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "RecordLiveRefreshQueued for channel '{channel_id}' emitted no LiveRefreshResultResolved effect"
                ))
            })
    }

    /// Commit the generated close of `channel_id` and release the runtime
    /// rows of the outbox it ended, as one step under the session's
    /// projection gate, which is taken before the mutation gate (the order
    /// live-context preparation uses). The mutation guard is returned so the
    /// caller finishes close cleanup under it.
    #[cfg(feature = "live")]
    async fn commit_live_close_closed(
        &self,
        session_id: &SessionId,
        channel_id: &str,
        close_observation_sequence: u64,
    ) -> Result<
        (
            DslTransitionEffects,
            crate::tokio::sync::OwnedMutexGuard<()>,
        ),
        RuntimeDriverError,
    > {
        let projection_gate = self.live_context_projection_gate(session_id);
        let _projection_guard = projection_gate.lock().await;
        let mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveCloseClosed {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.to_string(),
                    close_observation_sequence,
                },
                "RecordLiveCloseClosed",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        self.persist_live_bridge_recovery_state(session_id, "RecordLiveCloseClosed")
            .await?;
        self.retain_live_context_rows_owed_by_generated_outbox(session_id)
            .await?;
        Ok((effects, mutation_guard))
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_close_result(
        &self,
        session_id: &SessionId,
        observation: &meerkat_live::LiveChannelCloseObservation,
    ) -> Result<LiveCloseResultAuthority, RuntimeDriverError> {
        let channel_id = observation.channel_id().to_string();
        let (effects, _mutation_guard) = self
            .commit_live_close_closed(session_id, &channel_id, observation.close_sequence())
            .await?;

        let authority = effects.as_slice().iter().find_map(|effect| match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveCloseResultResolved {
                channel_id: effect_channel_id,
                status,
                sequence,
                close_observation_sequence,
            } if *effect_channel_id == channel_id
                && *close_observation_sequence == observation.close_sequence() =>
            {
                Some(LiveCloseResultAuthority::from_generated_effect(
                    channel_id.clone(),
                    *status,
                    *sequence,
                    *close_observation_sequence,
                ))
            }
            _ => None,
        });
        match authority {
            Some(authority) => {
                let authority = authority.map_err(RuntimeDriverError::Internal)?;
                if let Some(commit) = authority.channel_close_commit_authority()
                    && let Some(host) = self.live_context_mirror_host()
                {
                    host.retire_closed_channel(session_id, commit).await;
                }
                self.publish_live_channel_closed(session_id, observation)
                    .await;
                Ok(authority)
            }
            None => Err(RuntimeDriverError::Internal(format!(
                "RecordLiveCloseClosed for channel '{channel_id}' emitted no LiveCloseResultResolved effect"
            ))),
        }
    }

    /// Report one committed close on the session event stream. A media fault
    /// recorded by the generated media-health edge names the reason (with its
    /// reopen recommendation); otherwise the closing path's reason stands.
    #[cfg(feature = "live")]
    async fn publish_live_channel_closed(
        &self,
        session_id: &SessionId,
        observation: &meerkat_live::LiveChannelCloseObservation,
    ) {
        let Some(publisher) = self.live_channel_close_publisher() else {
            return;
        };
        let media_fault = self
            .session_dsl_state(session_id)
            .await
            .ok()
            .and_then(|state| {
                state
                    .live_media_fault_reopen_recommended_by_channel
                    .get(observation.channel_id())
                    .copied()
            });
        let (reason, reopen_recommended) = match media_fault {
            Some(reopen_recommended) => (
                meerkat_core::LiveChannelCloseReason::MediaFault,
                reopen_recommended,
            ),
            None => (observation.reason(), false),
        };
        publisher
            .publish_live_channel_closed(
                session_id,
                &meerkat_live::LiveChannelId::new(observation.channel_id()),
                reason,
                reopen_recommended,
            )
            .await;
    }

    /// Consume the exact one-use rollback capability from an atomic accepted
    /// WebRTC answer after physical close/reject has produced its observation.
    #[cfg(feature = "live")]
    pub async fn rollback_live_webrtc_answer_execution_binding(
        &self,
        authority: LiveWebrtcAnswerExecutionRollbackAuthority,
        observation: &meerkat_live::LiveChannelCloseObservation,
    ) -> Result<LiveCloseResultAuthority, RuntimeDriverError> {
        let session_id = authority.binding().session_id().clone();
        let observed_channel = meerkat_live::LiveChannelId::new(observation.channel_id());
        if !authority.authorizes(&session_id, &observed_channel) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "WebRTC answer rollback observation does not match exact bound channel"
                    .to_string(),
            });
        }
        self.resolve_live_close_result(&session_id, observation)
            .await
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_command_result(
        &self,
        session_id: &SessionId,
        acceptance: &meerkat_live::LiveCommandQueueAcceptance,
    ) -> Result<LiveCommandResultAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let channel_id = acceptance.channel_id().to_string();
        let command = dsl_live_command_kind(acceptance.kind());
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveCommandAccepted {
                    channel_id: channel_id.clone(),
                    command,
                    command_acceptance_sequence: acceptance.acceptance_sequence(),
                },
                "RecordLiveCommandAccepted",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveCommandResultResolved {
                    channel_id: effect_channel_id,
                    command: effect_command,
                    sequence,
                    command_acceptance_sequence,
                } if *effect_channel_id == channel_id
                    && *effect_command == command
                    && *command_acceptance_sequence == acceptance.acceptance_sequence() =>
                {
                    Some(LiveCommandResultAuthority {
                        command: *effect_command,
                        sequence: *sequence,
                        command_acceptance_sequence: *command_acceptance_sequence,
                    })
                }
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "RecordLiveCommandAccepted for channel '{channel_id}' emitted no LiveCommandResultResolved effect"
                ))
            })
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_command_rejection_result(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        command: crate::meerkat_machine::dsl::LiveCommandPublicKind,
        error: &meerkat_live::LiveAdapterHostError,
    ) -> Result<LiveCommandRejectionAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let channel_id = channel_id.to_string();
        let rejection = dsl_live_command_rejection_reason(error);
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveCommandRejected {
                    channel_id: channel_id.clone(),
                    command,
                    rejection,
                },
                "RecordLiveCommandRejected",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveCommandRejectionResolved {
                    channel_id: effect_channel_id,
                    command: effect_command,
                    rejection: effect_rejection,
                    public_error_class,
                    sequence,
                } if *effect_channel_id == channel_id
                    && *effect_command == command
                    && *effect_rejection == rejection =>
                {
                    Some(LiveCommandRejectionAuthority {
                        command: *effect_command,
                        rejection: *effect_rejection,
                        public_error_class: *public_error_class,
                        sequence: *sequence,
                    })
                }
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "RecordLiveCommandRejected for channel '{channel_id}' emitted no LiveCommandRejectionResolved effect"
                ))
            })
    }

    #[cfg(feature = "live")]
    pub async fn resolve_unbound_live_command_rejection_result(
        &self,
        channel_id: &meerkat_live::LiveChannelId,
        command: crate::meerkat_machine::dsl::LiveCommandPublicKind,
    ) -> Result<LiveCommandRejectionAuthority, RuntimeDriverError> {
        let channel_id = channel_id.to_string();
        let rejection = crate::meerkat_machine::dsl::LiveCommandRejectionReason::ChannelNotFound;
        let effects = apply_dsl_transition_on_authority(
            &self.live_unbound_rejection_authority,
            &self.live_unbound_rejection_quiescence,
            crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveCommandRejected {
                channel_id: channel_id.clone(),
                command,
                rejection,
            },
            "RecordLiveCommandRejected:UnboundChannel",
        )
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveCommandRejectionResolved {
                    channel_id: effect_channel_id,
                    command: effect_command,
                    rejection: effect_rejection,
                    public_error_class,
                    sequence,
                } if *effect_channel_id == channel_id
                    && *effect_command == command
                    && *effect_rejection == rejection =>
                {
                    Some(LiveCommandRejectionAuthority {
                        command: *effect_command,
                        rejection: *effect_rejection,
                        public_error_class: *public_error_class,
                        sequence: *sequence,
                    })
                }
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "RecordLiveCommandRejected for unbound channel '{channel_id}' emitted no LiveCommandRejectionResolved effect"
                ))
            })
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_channel_request_rejection_result(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        request: crate::meerkat_machine::dsl::LiveChannelRequestPublicKind,
        error: &meerkat_live::LiveAdapterHostError,
    ) -> Result<LiveChannelRequestRejectionAuthority, RuntimeDriverError> {
        self.resolve_live_channel_request_rejection_reason_result(
            session_id,
            channel_id,
            request,
            dsl_live_channel_request_rejection_reason(error),
        )
        .await
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_channel_request_rejection_reason_result(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        request: crate::meerkat_machine::dsl::LiveChannelRequestPublicKind,
        rejection: crate::meerkat_machine::dsl::LiveChannelRequestRejectionReason,
    ) -> Result<LiveChannelRequestRejectionAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let channel_id = channel_id.to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveChannelRequestRejected {
                    channel_id: channel_id.clone(),
                    request,
                    rejection,
                },
                "RecordLiveChannelRequestRejected",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveChannelRequestRejectionResolved {
                    channel_id: effect_channel_id,
                    request: effect_request,
                    rejection: effect_rejection,
                    public_error_class,
                    sequence,
                } if *effect_channel_id == channel_id
                    && *effect_request == request
                    && *effect_rejection == rejection =>
                {
                    Some(LiveChannelRequestRejectionAuthority {
                        request: *effect_request,
                        rejection: *effect_rejection,
                        public_error_class: *public_error_class,
                        sequence: *sequence,
                    })
                }
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "RecordLiveChannelRequestRejected for channel '{channel_id}' emitted no LiveChannelRequestRejectionResolved effect"
                ))
            })
    }

    #[cfg(feature = "live")]
    pub async fn resolve_unbound_live_channel_request_rejection_result(
        &self,
        channel_id: &meerkat_live::LiveChannelId,
        request: crate::meerkat_machine::dsl::LiveChannelRequestPublicKind,
    ) -> Result<LiveChannelRequestRejectionAuthority, RuntimeDriverError> {
        let channel_id = channel_id.to_string();
        let rejection =
            crate::meerkat_machine::dsl::LiveChannelRequestRejectionReason::ChannelNotFound;
        let effects = apply_dsl_transition_on_authority(
            &self.live_unbound_rejection_authority,
            &self.live_unbound_rejection_quiescence,
            crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveChannelRequestRejected {
                channel_id: channel_id.clone(),
                request,
                rejection,
            },
            "RecordLiveChannelRequestRejected:UnboundChannel",
        )
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveChannelRequestRejectionResolved {
                    channel_id: effect_channel_id,
                    request: effect_request,
                    rejection: effect_rejection,
                    public_error_class,
                    sequence,
                } if *effect_channel_id == channel_id
                    && *effect_request == request
                    && *effect_rejection == rejection =>
                {
                    Some(LiveChannelRequestRejectionAuthority {
                        request: *effect_request,
                        rejection: *effect_rejection,
                        public_error_class: *public_error_class,
                        sequence: *sequence,
                    })
                }
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "RecordLiveChannelRequestRejected for unbound channel '{channel_id}' emitted no LiveChannelRequestRejectionResolved effect"
                ))
            })
    }

    #[cfg(feature = "live")]
    pub async fn record_live_webrtc_token_issued(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        token: &str,
        issued_at_ms: u64,
        ttl_ms: u64,
    ) -> Result<LiveWebrtcTokenAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let channel_id = channel_id.to_string();
        let token = token.to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveWebrtcTokenIssued {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.clone(),
                    token: token.clone(),
                    issued_at_ms,
                    ttl_ms,
                },
                "RecordLiveWebrtcTokenIssued",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveWebrtcTokenIssued {
                    session_id: effect_session_id,
                    channel_id: effect_channel_id,
                    token: effect_token,
                    expires_at_ms,
                    sequence,
                } if *effect_session_id == session_id.to_string()
                    && *effect_channel_id == channel_id
                    && *effect_token == token =>
                {
                    Some(LiveWebrtcTokenAuthority {
                        token: effect_token.clone(),
                        expires_at_ms: *expires_at_ms,
                        sequence: *sequence,
                    })
                }
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "RecordLiveWebrtcTokenIssued for channel '{channel_id}' emitted no LiveWebrtcTokenIssued effect"
                ))
            })
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_webrtc_answer_admission(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        token: &str,
        observed_at_ms: u64,
    ) -> Result<LiveWebrtcAnswerAdmissionAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let channel_id = channel_id.to_string();
        let token = token.to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveWebrtcAnswerAdmission {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.clone(),
                    token: token.clone(),
                    observed_at_ms,
                },
                "ResolveLiveWebrtcAnswerAdmission",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveWebrtcAnswerAdmissionResolved {
                    session_id: effect_session_id,
                    channel_id: effect_channel_id,
                    token: effect_token,
                    admitted,
                    rejection,
                    public_error_class,
                    sequence,
                } if *effect_session_id == session_id.to_string()
                    && *effect_channel_id == channel_id
                    && *effect_token == token =>
                {
                    Some(LiveWebrtcAnswerAdmissionAuthority {
                        admitted: *admitted,
                        rejection: *rejection,
                        public_error_class: *public_error_class,
                        sequence: *sequence,
                        transport_seal: admitted.then(|| {
                            meerkat_live::LiveWebrtcAnswerAdmissionSeal::__from_generated_admission(
                                meerkat_live::LiveChannelId::new(effect_channel_id),
                                session_id.clone(),
                            )
                        }),
                    })
                }
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "ResolveLiveWebrtcAnswerAdmission for channel '{channel_id}' emitted no LiveWebrtcAnswerAdmissionResolved effect"
                ))
            })
    }

    #[cfg(feature = "live")]
    pub async fn accept_live_webrtc_answer_and_bind_execution(
        &self,
        provider_binding: &meerkat_live::ProviderWebrtcBinding,
        bound_ready: &meerkat_live::ProviderWebrtcBoundReadyReceipt,
        answer_observation_sequence: u64,
    ) -> Result<LiveWebrtcAnswerExecutionBindingAuthority, RuntimeDriverError> {
        let session_id = provider_binding.session_id();
        let channel_id = provider_binding.channel_id();
        let fence_token = provider_binding.runtime_fence().get();
        let generation = provider_binding.runtime_generation().get();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self.session_dsl_state(session_id).await.map_err(|reason| {
            RuntimeDriverError::ValidationFailed {
                reason: reason.to_string(),
            }
        })?;
        let dsl_runtime_id = state.active_runtime_id.clone().ok_or_else(|| {
            RuntimeDriverError::ValidationFailed {
                reason: "atomic WebRTC answer has no active generated runtime binding".to_string(),
            }
        })?;
        if state.active_fence_token
            != Some(crate::meerkat_machine::dsl::FenceToken::from_domain(
                fence_token,
            ))
            || state.active_runtime_generation
                != Some(crate::meerkat_machine::dsl::Generation::from_domain(
                    generation,
                ))
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason:
                    "provider bound-ready authority does not match the active runtime incarnation"
                        .to_string(),
            });
        }
        let runtime_id = crate::identifiers::LogicalRuntimeId::new(dsl_runtime_id.0.clone());
        let canonical_seed_cursor = bound_ready
            .__consume_for_generated_bind(provider_binding)
            .map_err(|error| RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "provider bound-ready authority rejected: {}",
                    error.reason_code()
                ),
            })?;
        let channel = channel_id.to_string();
        // The provider session may start with rows committed after staging
        // (sealed at its creation): advance the staged seed to exactly that
        // cursor through the generated edge, one row at a time, before the
        // bind admits it. A seed behind the staging stays for the bind's
        // guard to refuse.
        if let Some(staged) = state
            .live_experimental_staged_seed_cursor_by_channel
            .get(&channel)
            .copied()
        {
            for previous_seed_cursor in staged..canonical_seed_cursor {
                self.apply_session_dsl_input(
                    session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::AdvanceLiveExperimentalStagedSeed {
                        session_id: session_id.to_string(),
                        channel_id: channel.clone(),
                        runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(&runtime_id),
                        fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                        generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                        previous_seed_cursor,
                        next_seed_cursor: previous_seed_cursor + 1,
                    },
                    "AdvanceLiveExperimentalStagedSeed",
                )
                .await
                .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
                // The generated edge removed a row queued at this cursor; its
                // runtime custody goes with it.
                self.shared
                    .live_context_queued_rows
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&(session_id.clone(), previous_seed_cursor + 1));
            }
        }
        let activation_receipt = uuid::Uuid::new_v4().to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveWebrtcAnswerAcceptedAndBindExecution {
                    session_id: session_id.to_string(),
                    channel_id: channel.clone(),
                    answer_observation_sequence,
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(&runtime_id),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(generation),
                    canonical_seed_cursor,
                    activation_receipt: activation_receipt.clone(),
                },
                "RecordLiveWebrtcAnswerAcceptedAndBindExecution",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        for effect in effects.as_slice() {
            let crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveWebrtcAnswerAcceptedAndExecutionBound {
                session_id: effect_session_id,
                channel_id: effect_channel_id,
                status,
                answered,
                sequence,
                answer_observation_sequence: effect_answer_sequence,
                runtime_id: effect_runtime_id,
                fence_token: effect_fence,
                generation: effect_generation,
                canonical_seed_cursor: effect_seed_cursor,
                activation_receipt: effect_activation_receipt,
            } = effect else {
                continue;
            };
            if effect_session_id != &session_id.to_string()
                || effect_channel_id != &channel
                || *effect_answer_sequence != answer_observation_sequence
                || effect_runtime_id
                    != &crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(&runtime_id)
                || effect_fence
                    != &crate::meerkat_machine::dsl::FenceToken::from_domain(fence_token)
                || effect_generation
                    != &crate::meerkat_machine::dsl::Generation::from_domain(generation)
                || *effect_seed_cursor != canonical_seed_cursor
                || effect_activation_receipt != &activation_receipt
            {
                return Err(RuntimeDriverError::Internal(
                    "atomic WebRTC answer binding effect did not match exact authority input"
                        .to_string(),
                ));
            }
            let answer = LiveWebrtcAnswerResultAuthority {
                status: *status,
                answered: *answered,
                sequence: *sequence,
                answer_observation_sequence: *effect_answer_sequence,
            };
            let binding = crate::live_execution::LiveDelegationRuntimeBinding::new(
                session_id.clone(),
                channel_id.clone(),
                runtime_id,
                fence_token,
                generation,
            );
            self.shared
                .live_context_queued_rows
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .retain(|(queued_session, sequence), _| {
                    queued_session != session_id || *sequence > canonical_seed_cursor
                });
            return Ok(LiveWebrtcAnswerExecutionBindingAuthority::new_active(
                answer,
                binding,
                activation_receipt,
            ));
        }
        Err(RuntimeDriverError::Internal(
            "atomic WebRTC answer binding emitted no matching generated effect".to_string(),
        ))
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_webrtc_answer_result(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        answer_observation_sequence: u64,
    ) -> Result<LiveWebrtcAnswerResultAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let channel_id = channel_id.to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveWebrtcAnswerAccepted {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.clone(),
                    answer_observation_sequence,
                },
                "RecordLiveWebrtcAnswerAccepted",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveWebrtcAnswerResultResolved {
                    channel_id: effect_channel_id,
                    status,
                    answered,
                    sequence,
                    answer_observation_sequence: effect_observation_sequence,
                } if *effect_channel_id == channel_id
                    && *effect_observation_sequence == answer_observation_sequence =>
                {
                    Some(LiveWebrtcAnswerResultAuthority {
                        status: *status,
                        answered: *answered,
                        sequence: *sequence,
                        answer_observation_sequence: *effect_observation_sequence,
                    })
                }
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "RecordLiveWebrtcAnswerAccepted for channel '{channel_id}' emitted no LiveWebrtcAnswerResultResolved effect"
                ))
            })
    }

    #[cfg(feature = "live")]
    pub async fn record_live_websocket_token_issued(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        token: &str,
        issued_at_ms: u64,
        ttl_ms: u64,
    ) -> Result<LiveWebsocketTokenAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let channel_id = channel_id.to_string();
        let token = token.to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveWebsocketTokenIssued {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.clone(),
                    token: token.clone(),
                    issued_at_ms,
                    ttl_ms,
                },
                "RecordLiveWebsocketTokenIssued",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveWebsocketTokenIssued {
                    session_id: effect_session_id,
                    channel_id: effect_channel_id,
                    token: effect_token,
                    expires_at_ms,
                    sequence,
                } if *effect_session_id == session_id.to_string()
                    && *effect_channel_id == channel_id
                    && *effect_token == token =>
                {
                    Some(LiveWebsocketTokenAuthority {
                        token: effect_token.clone(),
                        expires_at_ms: *expires_at_ms,
                        sequence: *sequence,
                    })
                }
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "RecordLiveWebsocketTokenIssued for channel '{channel_id}' emitted no LiveWebsocketTokenIssued effect"
                ))
            })
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_websocket_token_admission(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_live::LiveChannelId,
        token: &str,
        observed_at_ms: u64,
    ) -> Result<LiveWebsocketTokenAdmissionAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let channel_id = channel_id.to_string();
        let token = token.to_string();
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveWebsocketTokenAdmission {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.clone(),
                    token: token.clone(),
                    observed_at_ms,
                },
                "ResolveLiveWebsocketTokenAdmission",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        extract_live_websocket_token_admission(
            effects.as_slice(),
            &session_id.to_string(),
            &channel_id,
            &token,
            "ResolveLiveWebsocketTokenAdmission",
        )
    }

    #[cfg(feature = "live")]
    pub async fn resolve_unbound_live_websocket_token_admission(
        &self,
        channel_id: &meerkat_live::LiveChannelId,
        token: &str,
        observed_at_ms: u64,
    ) -> Result<LiveWebsocketTokenAdmissionAuthority, RuntimeDriverError> {
        let channel_id = channel_id.to_string();
        let token = token.to_string();
        let effects = apply_dsl_transition_on_authority(
            &self.live_unbound_rejection_authority,
            &self.live_unbound_rejection_quiescence,
            crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveLiveWebsocketTokenAdmission {
                session_id: String::new(),
                channel_id: channel_id.clone(),
                token: token.clone(),
                observed_at_ms,
            },
            "ResolveLiveWebsocketTokenAdmission:UnboundChannel",
        )
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        extract_live_websocket_token_admission(
            effects.as_slice(),
            "",
            &channel_id,
            &token,
            "ResolveLiveWebsocketTokenAdmission:UnboundChannel",
        )
    }

    #[cfg(feature = "live")]
    pub async fn resolve_live_channel_status_result(
        &self,
        session_id: &SessionId,
        observation: &meerkat_live::LiveChannelStatusObservation,
    ) -> Result<LiveChannelStatusAuthority, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let channel_id = observation.channel_id().to_string();
        let (status, degradation_reason, degradation_detail) =
            dsl_live_channel_status_from_observation(observation.status());
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RecordLiveChannelStatus {
                    channel_id: channel_id.clone(),
                    status,
                    status_observation_sequence: observation.observation_sequence(),
                    degradation_reason,
                    degradation_detail: degradation_detail.clone(),
                },
                "RecordLiveChannelStatus",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;

        let authority = effects.as_slice().iter().find_map(|effect| match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveChannelStatusResolved {
                channel_id: effect_channel_id,
                status,
                sequence,
                status_observation_sequence,
                degradation_reason,
                degradation_detail,
                media_fault_reopen_recommended,
            } if *effect_channel_id == channel_id
                && *status_observation_sequence == observation.observation_sequence() =>
            {
                Some(LiveChannelStatusAuthority::from_generated_effect(
                    effect_channel_id.clone(),
                    *status,
                    *sequence,
                    *status_observation_sequence,
                    *degradation_reason,
                    degradation_detail.clone(),
                    *media_fault_reopen_recommended,
                ))
            }
            _ => None,
        });
        match authority {
            Some(Ok(authority)) => Ok(authority),
            Some(Err(reason)) => Err(RuntimeDriverError::Internal(reason)),
            None => Err(RuntimeDriverError::Internal(format!(
                "RecordLiveChannelStatus for channel '{channel_id}' emitted no LiveChannelStatusResolved effect"
            ))),
        }
    }

    /// Ask the client for its raw decoded-audio counters for a channel's
    /// first assistant output (`RequestLiveMediaHealth`), at that output's
    /// typed end. Returns `false` without a request when the channel's first
    /// output was already requested; any other refusal (a stale binding, an
    /// inactive channel, an empty transcript) is an error.
    pub async fn request_live_media_health(
        &self,
        binding: &crate::live_execution::LiveDelegationRuntimeBinding,
        output_id: &str,
        assistant_transcript_nonempty: bool,
    ) -> Result<bool, RuntimeDriverError> {
        let session_id = binding.session_id();
        let channel_id = binding.channel_id().to_string();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let state = self
            .session_dsl_state(session_id)
            .await
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
        if state
            .live_media_health_requested_output_by_channel
            .contains_key(channel_id.as_str())
        {
            return Ok(false);
        }
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::RequestLiveMediaHealth {
                    session_id: session_id.to_string(),
                    channel_id: channel_id.clone(),
                    runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        binding.runtime_id(),
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from_domain(
                        binding.fence_token(),
                    ),
                    generation: crate::meerkat_machine::dsl::Generation::from_domain(
                        binding.generation(),
                    ),
                    output_id: output_id.to_owned(),
                    assistant_transcript_nonempty,
                },
                "RequestLiveMediaHealth",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        let requested = effects.as_slice().iter().any(|effect| {
            matches!(
                effect,
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveMediaHealthRequested {
                    channel_id: effect_channel,
                    output_id: effect_output,
                    ..
                } if *effect_channel == channel_id && effect_output == output_id
            )
        });
        if requested {
            Ok(true)
        } else {
            Err(RuntimeDriverError::Internal(
                "RequestLiveMediaHealth emitted no LiveMediaHealthRequested effect".to_string(),
            ))
        }
    }

    /// The output the runtime requested media health for on a channel (its
    /// first assistant output), when the request was made.
    pub async fn live_media_health_requested_output(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
    ) -> Result<Option<String>, RuntimeDriverError> {
        let state = self
            .session_dsl_state(session_id)
            .await
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
        Ok(state
            .live_media_health_requested_output_by_channel
            .get(channel_id.as_str())
            .cloned())
    }

    /// Judge the client's raw decoded-audio counters for the requested output
    /// (`ObserveLiveChannelMediaHealth`). Refused unless the report names the
    /// exact output the runtime requested on the session's active channel and
    /// that output was not judged yet.
    pub async fn observe_live_media_health(
        &self,
        session_id: &SessionId,
        channel_id: &meerkat_core::LiveChannelId,
        output_id: &str,
        decoded_frames: u64,
        audible_frames: u64,
        max_rms_micros: u64,
    ) -> Result<crate::live_execution::LiveMediaHealthJudgement, RuntimeDriverError> {
        let channel = channel_id.to_string();
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ObserveLiveChannelMediaHealth {
                    session_id: session_id.to_string(),
                    channel_id: channel.clone(),
                    output_id: output_id.to_owned(),
                    decoded_frames,
                    audible_frames,
                    max_rms_micros,
                },
                "ObserveLiveChannelMediaHealth",
            )
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        effects
            .as_slice()
            .iter()
            .find_map(|effect| {
                match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::LiveChannelMediaHealthJudged {
                    channel_id: effect_channel,
                    output_id: effect_output,
                    media_faulted,
                    reopen_recommended,
                    ..
                } if *effect_channel == channel && effect_output == output_id => Some(
                    crate::live_execution::LiveMediaHealthJudgement::new(
                        *media_faulted,
                        *reopen_recommended,
                    ),
                ),
                _ => None,
            }
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "ObserveLiveChannelMediaHealth emitted no LiveChannelMediaHealthJudged effect"
                        .to_string(),
                )
            })
    }

    pub(super) async fn cancel_after_boundary_inner(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        self.cancel_after_boundary_inner_for_incarnation(session_id, None, false, None)
            .await
            .map(|_| ())
    }

    /// A failure after an exact-run cancel was accepted keeps that fact: the
    /// generated transition already recorded the run's turn
    /// `cancel_after_boundary`, so the run ends at its next boundary whatever
    /// happened to the live delivery. Report the outcome as owned by the
    /// run's recorded cancel, never as a run that ended before it. Ambient
    /// cancellation keeps its error as is.
    fn accepted_exact_cancel_failure(
        requested_run_id: Option<&meerkat_core::RunId>,
        error: RuntimeDriverError,
    ) -> RuntimeDriverError {
        match requested_run_id {
            Some(run_id) => RuntimeDriverError::InterruptDispatchOutcomeUnknown {
                run_id: run_id.clone(),
                reason: format!(
                    "the run's boundary cancel is recorded in its turn state; its live delivery failed: {error}"
                ),
            },
            None => error,
        }
    }

    /// Withdraw a staged boundary-cancel dispatch after a failure that follows
    /// the staging. An exact-run cancel is recorded by then, so the
    /// withdrawal's own failure is reported as owned by that recorded cancel
    /// too: after staging, an exact-run cancel never fails with a bare error.
    fn abort_staged_boundary_cancel_dispatch(
        &self,
        authority: &Arc<std::sync::Mutex<crate::meerkat_machine::dsl::MeerkatMachineAuthority>>,
        dispatch_generation: u64,
        requested_run_id: Option<&meerkat_core::RunId>,
    ) -> Result<(), RuntimeDriverError> {
        self.abort_boundary_cancel_dispatch(authority, dispatch_generation)
            .map(|_| ())
            .map_err(|error| Self::accepted_exact_cancel_failure(requested_run_id, error))
    }

    fn abort_boundary_cancel_dispatch(
        &self,
        authority: &Arc<std::sync::Mutex<crate::meerkat_machine::dsl::MeerkatMachineAuthority>>,
        dispatch_generation: u64,
    ) -> Result<bool, RuntimeDriverError> {
        #[cfg(test)]
        if self
            .test_fail_next_boundary_cancel_dispatch_abort
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            return Err(RuntimeDriverError::Internal(
                "injected boundary-cancel dispatch abort failure".to_string(),
            ));
        }
        Self::abort_dsl_boundary_cancel_dispatch_if_current(authority, dispatch_generation)
    }

    pub(super) async fn cancel_after_boundary_inner_for_incarnation(
        &self,
        session_id: &SessionId,
        expected_member: Option<
            &meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
        >,
        fence_member_residency: bool,
        requested_run_id: Option<&meerkat_core::RunId>,
    ) -> Result<bool, RuntimeDriverError> {
        let expected_member = expected_member.cloned();
        let (
            member_lease,
            witness,
            held_mutation_gate,
            boundary_handle,
            dispatch,
            pending_dispatch,
            dispatch_generation,
            dispatch_lifecycle_phase,
        ) = {
            let member_lease = if fence_member_residency {
                Some(
                    self.acquire_member_effect_authority_lease(
                        session_id,
                        expected_member.as_ref(),
                    )
                    .await?,
                )
            } else {
                match expected_member.as_ref() {
                    Some(expected_member) => Some(
                        self.acquire_member_effect_authority_lease(
                            session_id,
                            Some(expected_member),
                        )
                        .await?,
                    ),
                    None => None,
                }
            };
            let (captured_session_gate, preacquired_gate_guard) = match &member_lease {
                Some(lease) => (lease.session_mutation_gate.clone(), None),
                None => {
                    let guard = self
                        .lock_current_durability_ready_session_mutation_gate(session_id)
                        .await?;
                    let gate = {
                        let sessions = self.sessions.read().await;
                        let entry =
                            sessions
                                .get(session_id)
                                .ok_or(RuntimeDriverError::NotReady {
                                    state: RuntimeState::Destroyed,
                                })?;
                        entry.mutation_gate.clone()
                    };
                    (gate, Some(guard))
                }
            };
            let held_mutation_gate = match preacquired_gate_guard {
                Some(guard) => guard,
                None => self
                    .lock_live_session_mutation_gate(session_id, &captured_session_gate)
                    .await
                    .map_err(degraded_gate_wait_refusal)?,
            };
            let (captured_dsl_authority, captured_quiescence) = {
                let sessions = self.sessions.read().await;
                let Some(entry) = sessions.get(session_id) else {
                    return Err(if member_lease.is_some() {
                        RuntimeDriverError::StaleAuthority {
                            reason: "boundary-cancel runtime session disappeared".to_string(),
                        }
                    } else {
                        RuntimeDriverError::NotReady {
                            state: RuntimeState::Destroyed,
                        }
                    });
                };
                if !entry.mutation_gate.same_gate(&captured_session_gate) {
                    return Err(RuntimeDriverError::StaleAuthority {
                        reason: "boundary-cancel runtime session was replaced".to_string(),
                    });
                }
                entry.require_durability_ready().map_err(|required| {
                    RuntimeDriverError::RecoveryRepairBlocked {
                        evidence_digest: None,
                        reason: required.to_string(),
                    }
                })?;
                (Arc::clone(&entry.dsl_authority), entry.quiescence.clone())
            };
            let state = self
                .existing_session_runtime_state(session_id)
                .await
                .unwrap_or(RuntimeState::Destroyed);
            // An exact-run request is teardown control, not new ingress. An
            // unregister/archive drain can begin after a queued input was
            // admitted but before that input binds its run. Retirement must
            // still be able to cancel that exact run once it becomes current.
            // Ordinary and member-routed cancellation retain the Draining
            // admission fence.
            if requested_run_id.is_none() {
                self.reject_unregistration_drain_ingress(session_id, state)
                    .await?;
            }
            if let Some(requested_run_id) = requested_run_id {
                let (raw_phase, current_run_id) = {
                    let authority = captured_dsl_authority
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    (
                        crate::meerkat_machine::dsl_authority::runtime_phase_from_authority(
                            &authority,
                        ),
                        crate::meerkat_machine::dsl_authority::current_run_id_from_authority(
                            &authority,
                        ),
                    )
                };
                if !matches!(raw_phase, RuntimeState::Running | RuntimeState::Retired)
                    || current_run_id.as_ref() != Some(requested_run_id)
                {
                    return Ok(false);
                }
            }
            let staged_result = if let Some(requested_run_id) = requested_run_id {
                // The exact teardown caller already proved the current run,
                // session gate, and DSL authority under M above. Stage on
                // that captured authority so an unregister-owned closed
                // handle gate cannot misclassify teardown control as a new
                // lifecycle mutation. Its distinct generated input also owns
                // the Retired-with-a-draining-run case without opening the
                // ambient CancelAfterBoundary input in Retired.
                Self::stage_dsl_transition_on_authority(
                    &captured_dsl_authority,
                    &captured_quiescence,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::CancelAfterBoundaryForRun {
                        run_id: crate::meerkat_machine::dsl::RunId::from_domain(requested_run_id),
                        reason: "boundary cancel".to_string(),
                    },
                    "CancelAfterBoundaryForRun",
                )
            } else {
                self.stage_session_dsl_transition(
                    session_id,
                    crate::meerkat_machine::dsl::MeerkatMachineInput::CancelAfterBoundary {
                        reason: "boundary cancel".to_string(),
                    },
                    "CancelAfterBoundary",
                )
                .await
            };
            let staged = match staged_result {
                Ok(staged) => staged,
                Err(_) => {
                    // The exact-run arms accept only a cancellable turn. A
                    // refusal for the still-current run whose turn already
                    // ended is native proof that the run ended before the
                    // cancel; nothing was recorded or dispatched.
                    if let Some(requested_run_id) = requested_run_id {
                        let authority = captured_dsl_authority
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let state = authority.state();
                        if state.current_run_id
                            == Some(crate::meerkat_machine::dsl::RunId::from_domain(
                                requested_run_id,
                            ))
                            && matches!(
                                state.turn_phase,
                                crate::meerkat_machine::dsl::TurnPhase::Ready
                                    | crate::meerkat_machine::dsl::TurnPhase::Completed
                                    | crate::meerkat_machine::dsl::TurnPhase::Failed
                                    | crate::meerkat_machine::dsl::TurnPhase::Cancelled
                            )
                        {
                            return Ok(false);
                        }
                    }
                    // Stage-first classification (dispatch_user_interrupt
                    // shape): the machine rejected the input; a Destroyed
                    // binding surfaces as the terminal `Destroyed` truth,
                    // every other phase as `NotReady`.
                    let state = self
                        .existing_session_runtime_state(session_id)
                        .await
                        .unwrap_or(RuntimeState::Destroyed);
                    if state == RuntimeState::Destroyed {
                        return Err(RuntimeDriverError::Destroyed);
                    }
                    return Err(RuntimeDriverError::NotReady { state });
                }
            };
            // The machine decided the dispatch: the runtime-loop effect with
            // no run current, or the exact-run cancel bound to the current
            // run, which only the exact-run boundary handle delivers.
            let projection =
                crate::effect::boundary_cancel_dispatch_optional_from_dsl_effects(&staged.effects);
            #[cfg(test)]
            let projection = if self
                .test_fail_next_boundary_cancel_effect_projection
                .swap(false, std::sync::atomic::Ordering::AcqRel)
            {
                Err("injected boundary-cancel effect projection failure".to_string())
            } else {
                projection
            };
            let dispatch = match projection {
                Ok(dispatch) => dispatch,
                Err(error) => {
                    let dispatch_generation = staged
                        .committed_snapshot
                        .state()
                        .boundary_cancel_dispatch_generation;
                    self.abort_staged_boundary_cancel_dispatch(
                        &captured_dsl_authority,
                        dispatch_generation,
                        requested_run_id,
                    )?;
                    return Err(Self::accepted_exact_cancel_failure(
                        requested_run_id,
                        RuntimeDriverError::Internal(error),
                    ));
                }
            };
            let Some(dispatch) = dispatch else {
                // Machine-owned convergence: a boundary-cancel dispatch is
                // already outstanding, so the machine took the typed
                // AlreadyPending arm (no dispatch effect). The request is
                // satisfied by the outstanding dispatch — and this bound is
                // what stops a boundary handle that re-enters
                // `cancel_after_boundary` from recursing unboundedly.
                let already_pending = staged.effects.as_slice().iter().any(|effect| {
                    matches!(
                        effect,
                        crate::meerkat_machine::dsl::MeerkatMachineEffect::BoundaryCancelAlreadyPending
                    )
                });
                if !already_pending {
                    return Err(RuntimeDriverError::Internal(
                        "CancelAfterBoundary emitted no boundary-cancel dispatch and no BoundaryCancelAlreadyPending"
                            .to_string(),
                    ));
                }
                return Ok(true);
            };
            let dispatch_generation = staged
                .committed_snapshot
                .state()
                .boundary_cancel_dispatch_generation;
            let dispatch_lifecycle_phase = staged.committed_snapshot.state().lifecycle_phase;
            // Arm exact compensation before the first post-transition await.
            // From this point caller cancellation may only drop an
            // acknowledgement, never strand BoundaryCancelAlreadyPending.
            let pending_dispatch = PendingBoundaryCancelDispatchGuard::new(
                Arc::clone(&captured_dsl_authority),
                dispatch_generation,
            );

            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                drop(sessions);
                self.abort_staged_boundary_cancel_dispatch(
                    &captured_dsl_authority,
                    dispatch_generation,
                    requested_run_id,
                )?;
                return Err(Self::accepted_exact_cancel_failure(
                    requested_run_id,
                    RuntimeDriverError::NotReady {
                        state: RuntimeState::Destroyed,
                    },
                ));
            };
            if !entry.mutation_gate.same_gate(&captured_session_gate)
                || !Arc::ptr_eq(&entry.dsl_authority, &captured_dsl_authority)
            {
                drop(sessions);
                self.abort_staged_boundary_cancel_dispatch(
                    &captured_dsl_authority,
                    dispatch_generation,
                    requested_run_id,
                )?;
                return Err(Self::accepted_exact_cancel_failure(
                    requested_run_id,
                    RuntimeDriverError::StaleAuthority {
                        reason: "boundary-cancel runtime session authority changed while staging"
                            .to_string(),
                    },
                ));
            }
            let Some(attachment_id) = entry.live_attachment_id() else {
                drop(sessions);
                self.abort_staged_boundary_cancel_dispatch(
                    &captured_dsl_authority,
                    dispatch_generation,
                    requested_run_id,
                )?;
                return Err(Self::accepted_exact_cancel_failure(
                    requested_run_id,
                    RuntimeDriverError::NotReady {
                        state: RuntimeState::Idle,
                    },
                ));
            };
            let Some(effect_tx) = entry.effect_sender() else {
                drop(sessions);
                self.abort_staged_boundary_cancel_dispatch(
                    &captured_dsl_authority,
                    dispatch_generation,
                    requested_run_id,
                )?;
                return Err(Self::accepted_exact_cancel_failure(
                    requested_run_id,
                    RuntimeDriverError::NotReady {
                        state: RuntimeState::Idle,
                    },
                ));
            };
            (
                member_lease,
                RuntimeEffectDispatchAttachmentWitness {
                    mutation_gate: captured_session_gate,
                    driver: entry.driver.clone(),
                    dsl_authority: captured_dsl_authority,
                    attachment_id,
                    effect_tx,
                },
                held_mutation_gate,
                entry.boundary_handle(),
                dispatch,
                pending_dispatch,
                dispatch_generation,
                dispatch_lifecycle_phase,
            )
        };

        let member_authority = member_lease.map(|lease| RuntimeEffectDispatchMemberAuthority {
            lease,
            expected_member,
        });
        let gate_guard = self
            .dispatch_cancel_after_boundary_runtime_effect(
                session_id,
                witness,
                held_mutation_gate,
                boundary_handle,
                member_authority,
                pending_dispatch,
                dispatch,
                dispatch_generation,
                dispatch_lifecycle_phase,
                requested_run_id.is_some(),
                "CancelAfterBoundary",
            )
            .await
            .map_err(|error| Self::accepted_exact_cancel_failure(requested_run_id, error))?;
        drop(gate_guard);
        Ok(true)
    }

    /// Stop the attached runtime executor through the out-of-band control
    /// channel. When no loop is attached yet, a stop command is applied directly
    /// against the driver so queued work is still terminated consistently.
    pub async fn stop_runtime_executor(
        &self,
        session_id: &SessionId,
        reason: impl Into<String>,
    ) -> Result<(), RuntimeDriverError> {
        match self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::StopRuntimeExecutor {
                    session_id: session_id.clone(),
                    reason: reason.into(),
                },
            )
            .await
            .map_err(MeerkatMachine::driver_error_from_command_error)?
        {
            MeerkatMachineCommandResult::Unit => Ok(()),
            other => Err(RuntimeDriverError::Internal(format!(
                "stop_runtime_executor: unexpected command result variant: {other:?}"
            ))),
        }
    }

    pub(super) async fn stop_runtime_executor_inner(
        &self,
        session_id: &SessionId,
        reason: String,
    ) -> Result<(), RuntimeDriverError> {
        self.request_runtime_stop(session_id, reason).await
    }

    /// [`Self::stop_runtime_executor`] for one exact current registration,
    /// awaiting the owned stop cleanup coordinator to terminal completion.
    ///
    /// `stop_runtime_executor` returns typed `RuntimeStopInProgress` once the
    /// caller grace elapses while the coordinator keeps running. Callers that
    /// must act on the STOPPED state (health probes, retirement, tests reading
    /// registration state right after the stop) observe terminal completion
    /// here instead. The coordinator is machine-owned, so dropping this future
    /// never cancels cleanup. The witness keeps a same-`SessionId` replacement
    /// outside this authority: a stale or absent registration is an idempotent
    /// `Ok(false)` and no stop is requested against the replacement.
    pub async fn stop_runtime_executor_until_terminal_if_current(
        &self,
        registration: &super::RuntimeSessionRegistrationWitness,
        reason: impl Into<String>,
    ) -> Result<bool, RuntimeDriverError> {
        if !registration.belongs_to(self) {
            return Ok(false);
        }
        match self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::StopRuntimeExecutorUntilTerminal {
                    session_id: registration.session_id().clone(),
                    epoch_id: registration.epoch_id().clone(),
                    reason: reason.into(),
                },
            )
            .await
            .map_err(MeerkatMachine::driver_error_from_command_error)?
        {
            MeerkatMachineCommandResult::Bool(stopped) => Ok(stopped),
            other => Err(RuntimeDriverError::Internal(format!(
                "stop_runtime_executor_until_terminal_if_current: unexpected command result variant: {other:?}"
            ))),
        }
    }

    pub(super) async fn stop_runtime_executor_until_terminal_inner(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        reason: String,
    ) -> Result<bool, RuntimeDriverError> {
        let current_epoch = {
            let sessions = self.sessions.read().await;
            sessions.get(session_id).map(|entry| entry.epoch_id.clone())
        };
        if current_epoch.as_ref() != Some(epoch_id) {
            return Ok(false);
        }
        self.request_runtime_stop_with_wait(
            session_id,
            reason,
            super::session_management::RuntimeStopCallerWait::UntilTerminal,
        )
        .await
        .map(|()| true)
    }

    /// Accept an input and return a completion handle that resolves when the
    /// input reaches a terminal state (Consumed or Abandoned).
    ///
    /// Returns `(AcceptOutcome, Option<CompletionHandle>)`:
    /// - `(Accepted, Some(handle))` — await handle for result
    /// - `(Accepted, None)` — input reached a terminal state during admission
    /// - `(Deduplicated, Some(handle))` — joined in-flight waiter
    /// - `(Deduplicated, None)` — input already terminal; no waiter needed
    /// - `(Rejected, _)` — returned as `Err(ValidationFailed)`
    pub async fn accept_input_with_completion(
        &self,
        session_id: &SessionId,
        input: Input,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        self.accept_input_with_completion_boxed(session_id, input)
            .await
    }

    /// [`Self::accept_input_with_completion`] for one external event on the
    /// queue lane whose turn carries `turn_context` as request-only context
    /// (a scheduled event's wake facts): the context is handed to the turn
    /// that takes the event and never becomes session history.
    ///
    /// The context is no part of the event. It is kept on the event's
    /// runtime row until the event is terminal, so it survives a restart
    /// between the admission and the turn, and it enters no replay identity:
    /// the same event admitted again under its idempotency key is a
    /// duplicate whatever context it carries, and the first admission's
    /// context stands. Events that share a turn each bring their context,
    /// in admission order.
    ///
    /// Anything but an external event with queue handling is refused with
    /// [`RuntimeDriverError::ValidationFailed`] and admits nothing: a prompt
    /// carries its context in its own turn metadata, and a steer event joins
    /// a running turn, where a row's context is not read.
    pub async fn accept_queued_external_event_with_turn_context(
        &self,
        session_id: &SessionId,
        input: Input,
        turn_context: meerkat_core::lifecycle::run_primitive::TurnRequestContext,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        Self::require_queued_external_event(&input)?;
        match self
            .execute_meerkat_machine_ingress_command_with_turn_context(
                MeerkatMachineCommand::AcceptWithCompletion {
                    session_id: session_id.clone(),
                    input,
                    register_completion: true,
                    replay_policy: crate::accept::InputReplayPolicy::KeyOnly,
                    admission_requirement: crate::accept::AdmissionRequirement::Any,
                    member_residency: MemberResidencyExpectation::Unfenced,
                    expected_attachment: None,
                    // An external event is no peer message: it carries none.
                    peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                    operator_notice: None,
                },
                turn_context,
            )
            .await?
        {
            MeerkatMachineCommandResult::AcceptWithCompletion {
                outcome,
                handle,
                admission_signal: _,
            } => Ok((outcome, handle)),
            other => Err(RuntimeDriverError::Internal(format!(
                "unexpected accept result for a queued event with turn context: {other:?}"
            ))),
        }
    }

    /// The one input an admission beside a turn context takes: an external
    /// event on the queue lane.
    fn require_queued_external_event(input: &Input) -> Result<(), RuntimeDriverError> {
        if matches!(
            input,
            Input::ExternalEvent(event)
                if event.handling_mode == meerkat_core::types::HandlingMode::Queue
        ) {
            return Ok(());
        }
        Err(RuntimeDriverError::ValidationFailed {
            reason: "an admission beside a turn context takes a queued external event only"
                .to_string(),
        })
    }

    /// [`Self::accept_input_with_completion`] for a keyed prompt whose
    /// process-local resource owner (for example a trusted host's custody of
    /// the original the prompt binds) is settled by native admission, as
    /// [`Self::accept_input_with_completion_for_attachment_and_replay_policy_with_custody`]
    /// settles it, without an attachment fence. The replay contract is
    /// `ExactPrompt`: a duplicate is the same prompt and context, verified
    /// from the existing admission's retained witness. Before the credential
    /// boundary, dropping the returned future settles `NotAdmitted`; after
    /// it, dropping the acknowledgement cannot cancel the native-owned
    /// settlement. This does not change the native admission result.
    pub fn accept_input_with_completion_and_custody<'a>(
        &'a self,
        session_id: &'a SessionId,
        input: Input,
        custody: Box<dyn crate::input_admission_custody::NativeInputAdmissionCustody>,
    ) -> AcceptInputWithCompletionFuture<'a> {
        self.accept_prompt_with_completion_and_custody(session_id, input, None, custody)
    }

    /// Admit `input` as an urgent operator notice carrying `mark`: the
    /// member's next turn takes it before every other queued input, the
    /// turn names it by its input id, and its stored row reads whether the
    /// member was told of it and whether the member acknowledged it
    /// ([`Self::acknowledge_input`]).
    ///
    /// The mark is this call's argument and no member of the input: only a
    /// host that calls a notice entry can make a prompt a notice. The
    /// entry refuses, with `ValidationFailed` and before anything is
    /// admitted, an input that is not a prompt, a prompt whose origin is
    /// neither the operator nor the system, a prompt with steer handling,
    /// a prompt with a supersession key, and a prompt that is not durable.
    /// A keyed notice replays as any
    /// keyed input (key only here); the mark is part of an exact replay
    /// ([`crate::verify_exact_operator_notice_replay`]).
    pub async fn accept_operator_notice_with_completion(
        &self,
        session_id: &SessionId,
        input: Input,
        mark: crate::input::OperatorNoticeMark,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        match self
            .execute_meerkat_machine_ingress_command(MeerkatMachineCommand::AcceptWithCompletion {
                session_id: session_id.clone(),
                input,
                register_completion: true,
                replay_policy: crate::accept::InputReplayPolicy::KeyOnly,
                admission_requirement: crate::accept::AdmissionRequirement::Any,
                member_residency: MemberResidencyExpectation::Unfenced,
                expected_attachment: None,
                peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                operator_notice: Some(mark),
            })
            .await?
        {
            MeerkatMachineCommandResult::AcceptWithCompletion {
                outcome,
                handle,
                admission_signal: _,
            } => Ok((outcome, handle)),
            other => Err(RuntimeDriverError::Internal(format!(
                "unexpected operator notice accept result: {other:?}"
            ))),
        }
    }

    /// [`Self::accept_input_with_completion_and_custody`] for an urgent
    /// operator notice carrying `mark`
    /// ([`Self::accept_operator_notice_with_completion`]). The replay
    /// contract is `ExactPrompt`, and the mark is part of it: a duplicate is
    /// the same prompt admitted as a notice with the same mark.
    pub fn accept_operator_notice_with_completion_and_custody<'a>(
        &'a self,
        session_id: &'a SessionId,
        input: Input,
        mark: crate::input::OperatorNoticeMark,
        custody: Box<dyn crate::input_admission_custody::NativeInputAdmissionCustody>,
    ) -> AcceptInputWithCompletionFuture<'a> {
        self.accept_prompt_with_completion_and_custody(session_id, input, Some(mark), custody)
    }

    fn accept_prompt_with_completion_and_custody<'a>(
        &'a self,
        session_id: &'a SessionId,
        input: Input,
        operator_notice: Option<crate::input::OperatorNoticeMark>,
        custody: Box<dyn crate::input_admission_custody::NativeInputAdmissionCustody>,
    ) -> AcceptInputWithCompletionFuture<'a> {
        // Construct before boxing: even a never-polled future owns its cleanup.
        let custody = crate::input_admission_custody::NativeInputAdmissionGuard::new(custody);
        let session_id = session_id.clone();
        Box::pin(async move {
            if !matches!(input, Input::Prompt(_)) || input.header().idempotency_key.is_none() {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: "exact prompt replay requires a prompt with a stable idempotency key"
                        .to_string(),
                });
            }
            match self
                .execute_meerkat_machine_ingress_command_with_custody(
                    MeerkatMachineCommand::AcceptWithCompletion {
                        session_id,
                        input,
                        register_completion: true,
                        replay_policy: crate::accept::InputReplayPolicy::ExactPrompt,
                        admission_requirement: crate::accept::AdmissionRequirement::Any,
                        member_residency: MemberResidencyExpectation::Unfenced,
                        expected_attachment: None,
                        peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                        operator_notice,
                    },
                    Some(custody),
                )
                .await?
            {
                MeerkatMachineCommandResult::AcceptWithCompletion {
                    outcome,
                    handle,
                    admission_signal: _,
                } => Ok((outcome, handle)),
                other => Err(RuntimeDriverError::Internal(format!(
                    "unexpected custody accept result: {other:?}"
                ))),
            }
        })
    }

    pub(crate) async fn accept_peer_ingress_with_completion(
        &self,
        facts: meerkat_core::interaction::PeerIngressClaimCommitFacts,
        session_id: &SessionId,
        input: Input,
        peer_message_marks: meerkat_core::comms::PeerMessageMarks,
    ) -> super::PeerIngressAcceptFinalization {
        let submitted_input_id = input.id().clone();
        let end = self
            .accept_marked_peer_input_end(
                session_id,
                input,
                MemberResidencyExpectation::Unfenced,
                None,
                peer_message_marks,
            )
            .await;
        let end = self.read_stored_end_of_duplicate(session_id, end).await;
        self.finalize_peer_ingress_accept(facts, submitted_input_id, end)
    }

    pub(crate) async fn accept_peer_ingress_with_completion_for_member_residency(
        &self,
        facts: meerkat_core::interaction::PeerIngressClaimCommitFacts,
        session_id: &SessionId,
        input: Input,
        expected_member: Option<
            &meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
        >,
        peer_message_marks: meerkat_core::comms::PeerMessageMarks,
    ) -> super::PeerIngressAcceptFinalization {
        let submitted_input_id = input.id().clone();
        // The fence of `accept_input_with_completion_for_member_residency`:
        // no expected member means true PeerOnly.
        let member_residency = expected_member
            .map_or(MemberResidencyExpectation::PeerOnly, |expected| {
                MemberResidencyExpectation::Placed(expected.clone())
            });
        let end = self
            .accept_marked_peer_input_end(
                session_id,
                input,
                member_residency,
                None,
                peer_message_marks,
            )
            .await;
        // An exact member-residency mismatch is an authoritative rejection of
        // this addressed delivery, not an uncertain transport failure.  The
        // runtime-owned peer-ingress seam therefore terminalizes the queue
        // claim as Rejected so the sender cannot mistake a definite fence
        // refusal for ambiguous delivery. The fence is judged before the
        // admission write, so only a command that admitted nothing is read
        // this way: a stale-authority error after the input stood admitted
        // (the runtime attachment lost on the way to a boundary cancel) is
        // finalized by the admission below.
        let end = match end {
            super::AcceptCommandEnd::Failed(RuntimeDriverError::StaleAuthority { reason }) => {
                super::AcceptCommandEnd::Failed(RuntimeDriverError::ValidationFailed { reason })
            }
            other => other,
        };
        let end = self.read_stored_end_of_duplicate(session_id, end).await;
        self.finalize_peer_ingress_accept(facts, submitted_input_id, end)
    }

    /// Terminalize a peer-ingress claim the drain refused before admission as
    /// `Rejected`, admitting nothing, so the sender learns of a definite
    /// refusal rather than an ambiguous delivery.
    pub(crate) fn reject_peer_ingress_before_admission(
        &self,
        facts: meerkat_core::interaction::PeerIngressClaimCommitFacts,
        reason: String,
    ) -> super::PeerIngressAcceptFinalization {
        self.finalize_peer_ingress_accept(
            facts,
            meerkat_core::lifecycle::InputId::new(),
            super::AcceptCommandEnd::Failed(RuntimeDriverError::ValidationFailed { reason }),
        )
    }

    /// Admit one governed peer delivery the installed host bound
    /// (`NativeWorkAuthorizationHost::bind_peer_ingress`), under the same
    /// key-only replay contract and member-residency fence as the delivery's
    /// unbound path, with the host's custody of the original it enrolled
    /// settled by native admission exactly once. Answers the command's end:
    /// the drain reads the admission of a delivery whose input stood
    /// admitted when a later step of the command failed.
    pub(crate) async fn accept_governed_peer_input_end(
        &self,
        session_id: &SessionId,
        input: Input,
        member_residency: MemberResidencyExpectation,
        custody: Option<crate::input_admission_custody::NativeInputAdmissionGuard>,
    ) -> super::AcceptCommandEnd {
        self.accept_marked_peer_input_end(
            session_id,
            input,
            member_residency,
            custody,
            meerkat_core::comms::PeerMessageMarks::default(),
        )
        .await
    }

    /// [`Self::accept_governed_peer_input_end`] as the released accept
    /// functions answer, for the rows that read it so.
    #[cfg(test)]
    pub(crate) async fn accept_governed_peer_input(
        &self,
        session_id: &SessionId,
        input: Input,
        member_residency: MemberResidencyExpectation,
        custody: Option<crate::input_admission_custody::NativeInputAdmissionGuard>,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        self.accept_governed_peer_input_end(session_id, input, member_residency, custody)
            .await
            .into_released()
    }

    /// The command's end of [`Self::accept_input_with_completion`], for a
    /// drain delivery that reads the admission of an input admitted before
    /// a later step of the command failed. Boxed, as the other accepts a
    /// drain awaits are.
    pub(crate) fn accept_input_end<'a>(
        &'a self,
        session_id: &'a SessionId,
        input: Input,
    ) -> AcceptCommandEndFuture<'a> {
        let session_id = session_id.clone();
        Box::pin(async move {
            self.accept_command_end(
                MeerkatMachineCommand::AcceptWithCompletion {
                    session_id,
                    input,
                    register_completion: true,
                    replay_policy: crate::accept::InputReplayPolicy::KeyOnly,
                    admission_requirement: crate::accept::AdmissionRequirement::Any,
                    member_residency: MemberResidencyExpectation::Unfenced,
                    expected_attachment: None,
                    peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                    operator_notice: None,
                },
                None,
                "accept_input_with_completion",
            )
            .await
        })
    }

    /// The command's end of
    /// [`Self::accept_input_with_completion_for_member_residency`], for a
    /// drain delivery, as [`Self::accept_input_end`] is.
    pub(crate) fn accept_input_end_for_member_residency<'a>(
        &'a self,
        session_id: &'a SessionId,
        input: Input,
        expected_member: Option<
            &meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
        >,
    ) -> AcceptCommandEndFuture<'a> {
        let session_id = session_id.clone();
        let member_residency = expected_member
            .map_or(MemberResidencyExpectation::PeerOnly, |expected| {
                MemberResidencyExpectation::Placed(expected.clone())
            });
        Box::pin(async move {
            self.accept_command_end(
                MeerkatMachineCommand::AcceptWithCompletion {
                    session_id,
                    input,
                    register_completion: true,
                    replay_policy: crate::accept::InputReplayPolicy::KeyOnly,
                    admission_requirement: crate::accept::AdmissionRequirement::Any,
                    member_residency,
                    expected_attachment: None,
                    peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                    operator_notice: None,
                },
                None,
                "fenced accept",
            )
            .await
        })
    }

    /// Admit one peer delivery with the delivery marks its claim held: the
    /// ordinary ingress command under the key-only replay contract, the
    /// given member-residency fence and, for a governed delivery, the host's
    /// custody of the original it enrolled. The accept keeps the marks on
    /// the input's row; they decide nothing of the admission. The three
    /// durable peer-ingress entries and the volatile governed one meet here.
    /// Boxed, as the other accepts a drain awaits are. Answers the command's
    /// end: a delivery whose input stood admitted when a later step of the
    /// command failed keeps its admission and its completion.
    fn accept_marked_peer_input_end<'a>(
        &'a self,
        session_id: &'a SessionId,
        input: Input,
        member_residency: MemberResidencyExpectation,
        custody: Option<crate::input_admission_custody::NativeInputAdmissionGuard>,
        peer_message_marks: meerkat_core::comms::PeerMessageMarks,
    ) -> AcceptCommandEndFuture<'a> {
        let session_id = session_id.clone();
        Box::pin(async move {
            self.accept_command_end(
                MeerkatMachineCommand::AcceptWithCompletion {
                    session_id,
                    input,
                    register_completion: true,
                    replay_policy: crate::accept::InputReplayPolicy::KeyOnly,
                    admission_requirement: crate::accept::AdmissionRequirement::Any,
                    member_residency,
                    expected_attachment: None,
                    peer_message_marks,
                    operator_notice: None,
                },
                custody,
                "peer accept",
            )
            .await
        })
    }

    /// [`Self::accept_governed_peer_input`] for a durable peer-ingress claim,
    /// finalized as the claim's runtime receipt. A replay conflict (the
    /// delivery's key or id already admitted under another binding) is a
    /// definite refusal of this delivery: the claim ends `Rejected` instead
    /// of staying the session's FIFO head. A fenced residency mismatch ends
    /// it `Rejected` too, as on the unbound fenced path.
    pub(crate) async fn accept_governed_peer_ingress_with_completion(
        &self,
        facts: meerkat_core::interaction::PeerIngressClaimCommitFacts,
        session_id: &SessionId,
        input: Input,
        member_residency: MemberResidencyExpectation,
        custody: Option<crate::input_admission_custody::NativeInputAdmissionGuard>,
        peer_message_marks: meerkat_core::comms::PeerMessageMarks,
    ) -> super::PeerIngressAcceptFinalization {
        let submitted_input_id = input.id().clone();
        let fenced = matches!(member_residency, MemberResidencyExpectation::Placed(_));
        // Both refusals below admit nothing (the fence is judged before the
        // admission write, and the replay conflict is the write's own
        // refusal), so only a command that ended `Failed` is read as one.
        let end = match self
            .accept_marked_peer_input_end(
                session_id,
                input,
                member_residency,
                custody,
                peer_message_marks,
            )
            .await
        {
            super::AcceptCommandEnd::Failed(RuntimeDriverError::InputIdempotencyConflict {
                existing_id,
            }) => super::AcceptCommandEnd::Failed(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "governed peer delivery replay conflict: input {existing_id} was \
                         admitted for this delivery under another binding"
                ),
            }),
            super::AcceptCommandEnd::Failed(RuntimeDriverError::StaleAuthority { reason })
                if fenced =>
            {
                super::AcceptCommandEnd::Failed(RuntimeDriverError::ValidationFailed { reason })
            }
            other => other,
        };
        let end = self.read_stored_end_of_duplicate(session_id, end).await;
        self.finalize_peer_ingress_accept(facts, submitted_input_id, end)
    }

    fn finalize_peer_ingress_accept(
        &self,
        facts: meerkat_core::interaction::PeerIngressClaimCommitFacts,
        submitted_input_id: meerkat_core::lifecycle::InputId,
        end: super::AcceptCommandEnd,
    ) -> super::PeerIngressAcceptFinalization {
        use meerkat_core::interaction::PeerIngressClaimTerminalOutcome as Terminal;
        // An input that stood admitted when a later step of its command
        // failed finalizes the claim by its admission, like one whose
        // command ran to its end: the receipt records what the store holds,
        // and the delivery is not kept to be offered again as a duplicate.
        let (admission, failed_after_admission, stored_end) = match end {
            super::AcceptCommandEnd::Answered {
                outcome,
                completion,
                stored_end,
            } => (Some((outcome, completion)), None, stored_end),
            super::AcceptCommandEnd::AdmittedThenFailed(failed) => (
                Some((failed.outcome, failed.completion)),
                Some(failed.error),
                failed.stored_end,
            ),
            super::AcceptCommandEnd::Failed(RuntimeDriverError::ValidationFailed { .. }) => {
                (None, None, None)
            }
            super::AcceptCommandEnd::Failed(error) => {
                return super::PeerIngressAcceptFinalization::MechanismError(error);
            }
        };
        let (terminal, completion) = match admission {
            Some((outcome, completion)) => {
                let terminal = match &outcome {
                    AcceptOutcome::Accepted { input_id, .. } => Terminal::RuntimeAccepted {
                        input_id: input_id.clone(),
                    },
                    AcceptOutcome::Deduplicated {
                        input_id,
                        existing_id,
                        ..
                    } => Terminal::RuntimeDeduplicated {
                        input_id: input_id.clone(),
                        existing_id: existing_id.clone(),
                    },
                    AcceptOutcome::Rejected { .. } => Terminal::RuntimeRejected {
                        input_id: submitted_input_id,
                    },
                };
                (terminal, completion)
            }
            None => (
                Terminal::RuntimeRejected {
                    input_id: submitted_input_id,
                },
                None,
            ),
        };
        let admission_stands = !matches!(terminal, Terminal::RuntimeRejected { .. });
        super::PeerIngressAcceptFinalization::Finalized {
            receipt: Arc::new(super::DurablePeerIngressAdmissionReceipt::new(
                facts, terminal,
            )),
            completion,
            admission_stands,
            failed_after_admission,
            stored_end,
        }
    }

    /// Accept input only if one exact committed executor attachment still owns
    /// the session. The machine holds that session's mutation gate from the
    /// witness check through durable admission, so an attachment replacement
    /// cannot split surface request context from the executor that consumes it.
    pub async fn accept_input_with_completion_for_attachment(
        &self,
        witness: &RuntimeExecutorAttachmentWitness,
        input: Input,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        self.accept_input_with_completion_for_attachment_and_replay_policy(
            witness,
            input,
            crate::accept::InputReplayPolicy::KeyOnly,
        )
        .await
    }

    /// Exact-attachment ingress with an explicit request-only replay contract.
    /// `ExactPrompt` refuses a non-prompt, missing key, or an old admission
    /// whose retained witness cannot prove the same prompt and context.
    pub async fn accept_input_with_completion_for_attachment_and_replay_policy(
        &self,
        witness: &RuntimeExecutorAttachmentWitness,
        input: Input,
        replay_policy: crate::accept::InputReplayPolicy,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        self.accept_input_for_attachment_with_optional_custody(
            witness,
            input,
            replay_policy,
            None,
            None,
        )
        .await
    }

    /// Transfer an existing process-local input resource owner at the same
    /// credential boundary as ordinary exact-attachment admission. Before that
    /// boundary, dropping the returned future settles `NotAdmitted`. After it,
    /// dropping the acknowledgement cannot cancel the native-owned settlement.
    ///
    /// An `ExactPrompt` replay can consume the supplied custody. A key-only
    /// duplicate cannot prove the reserved payload was admitted, so it settles
    /// `Uncertain` instead. This does not change the native admission result.
    pub fn accept_input_with_completion_for_attachment_and_replay_policy_with_custody<'a>(
        &'a self,
        witness: &'a RuntimeExecutorAttachmentWitness,
        input: Input,
        replay_policy: crate::accept::InputReplayPolicy,
        custody: Box<dyn crate::input_admission_custody::NativeInputAdmissionCustody>,
    ) -> AcceptInputWithCompletionFuture<'a> {
        // Construct before boxing: even a never-polled future owns its cleanup.
        let custody = crate::input_admission_custody::NativeInputAdmissionGuard::new(custody);
        Box::pin(self.accept_input_for_attachment_with_optional_custody(
            witness,
            input,
            replay_policy,
            Some(custody),
            None,
        ))
    }

    /// Exact-attachment ingress for an urgent operator notice carrying
    /// `mark` ([`Self::accept_operator_notice_with_completion`]), with the
    /// attachment fence of
    /// [`Self::accept_input_with_completion_for_attachment_and_replay_policy`]
    /// and, when `custody` is given, the custody transfer of
    /// [`Self::accept_input_with_completion_for_attachment_and_replay_policy_with_custody`].
    /// Under `ExactPrompt` the mark is part of the replay: a duplicate is
    /// the same prompt admitted as a notice with the same mark.
    pub fn accept_operator_notice_with_completion_for_attachment<'a>(
        &'a self,
        witness: &'a RuntimeExecutorAttachmentWitness,
        input: Input,
        mark: crate::input::OperatorNoticeMark,
        replay_policy: crate::accept::InputReplayPolicy,
        custody: Option<Box<dyn crate::input_admission_custody::NativeInputAdmissionCustody>>,
    ) -> AcceptInputWithCompletionFuture<'a> {
        // Construct before boxing: even a never-polled future owns its cleanup.
        let custody = custody.map(crate::input_admission_custody::NativeInputAdmissionGuard::new);
        Box::pin(self.accept_input_for_attachment_with_optional_custody(
            witness,
            input,
            replay_policy,
            custody,
            Some(mark),
        ))
    }

    async fn accept_input_for_attachment_with_optional_custody(
        &self,
        witness: &RuntimeExecutorAttachmentWitness,
        input: Input,
        replay_policy: crate::accept::InputReplayPolicy,
        admission_custody: Option<crate::input_admission_custody::NativeInputAdmissionGuard>,
        operator_notice: Option<crate::input::OperatorNoticeMark>,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        if replay_policy == crate::accept::InputReplayPolicy::ExactPrompt
            && (!matches!(input, Input::Prompt(_)) || input.header().idempotency_key.is_none())
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "exact prompt replay requires a prompt with a stable idempotency key"
                    .to_string(),
            });
        }
        if !witness.belongs_to(self) {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "input admission attachment witness belongs to another machine".to_string(),
            });
        }
        match self
            .execute_meerkat_machine_ingress_command_with_custody(
                MeerkatMachineCommand::AcceptWithCompletion {
                    session_id: witness.session_id().clone(),
                    input,
                    register_completion: true,
                    replay_policy,
                    admission_requirement: crate::accept::AdmissionRequirement::Any,
                    member_residency: MemberResidencyExpectation::Unfenced,
                    expected_attachment: Some(witness.clone()),
                    peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                    operator_notice,
                },
                admission_custody,
            )
            .await?
        {
            MeerkatMachineCommandResult::AcceptWithCompletion {
                outcome,
                handle,
                admission_signal: _,
            } => Ok((outcome, handle)),
            other => Err(RuntimeDriverError::Internal(format!(
                "unexpected exact-attachment accept result: {other:?}"
            ))),
        }
    }

    /// Accept input only while both the exact executor attachment and the
    /// expected mob-member residency still own the session. `None` means true
    /// PeerOnly (never VacantPlaced). Both fences are checked under the same
    /// session mutation gate before durable admission, so a request cannot be
    /// transferred to a replacement attachment or member incarnation.
    pub async fn accept_input_with_completion_for_attachment_and_member_residency(
        &self,
        witness: &RuntimeExecutorAttachmentWitness,
        input: Input,
        expected_member: Option<
            &meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
        >,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        self.accept_input_with_completion_for_attachment_and_member_residency_requiring(
            witness,
            input,
            expected_member,
            crate::accept::AdmissionRequirement::Any,
        )
        .await
    }

    /// [`Self::accept_queued_external_event_with_turn_context`] under the
    /// attachment and member-residency fences of
    /// [`Self::accept_input_with_completion_for_attachment_and_member_residency`].
    pub async fn accept_queued_external_event_with_turn_context_for_attachment_and_member_residency(
        &self,
        witness: &RuntimeExecutorAttachmentWitness,
        input: Input,
        expected_member: Option<
            &meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
        >,
        turn_context: meerkat_core::lifecycle::run_primitive::TurnRequestContext,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        Self::require_queued_external_event(&input)?;
        if !witness.belongs_to(self) {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "input admission attachment witness belongs to another machine".to_string(),
            });
        }
        let member_residency = expected_member
            .map_or(MemberResidencyExpectation::PeerOnly, |expected| {
                MemberResidencyExpectation::Placed(expected.clone())
            });
        match self
            .execute_meerkat_machine_ingress_command_with_turn_context(
                MeerkatMachineCommand::AcceptWithCompletion {
                    session_id: witness.session_id().clone(),
                    input,
                    register_completion: true,
                    replay_policy: crate::accept::InputReplayPolicy::KeyOnly,
                    admission_requirement: crate::accept::AdmissionRequirement::Any,
                    member_residency,
                    expected_attachment: Some(witness.clone()),
                    // An external event is no peer message: it carries none.
                    peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                    operator_notice: None,
                },
                turn_context,
            )
            .await?
        {
            MeerkatMachineCommandResult::AcceptWithCompletion {
                outcome,
                handle,
                admission_signal: _,
            } => Ok((outcome, handle)),
            other => Err(RuntimeDriverError::Internal(format!(
                "unexpected exact-attachment accept result for a queued event with turn \
                 context: {other:?}"
            ))),
        }
    }

    /// The deduplicate-only admission of
    /// [`SessionServiceRuntimeExt::accept_existing_input_with_completion`]
    /// under the same attachment and member-residency fences as
    /// [`Self::accept_input_with_completion_for_attachment_and_member_residency`]:
    /// an input admitted earlier under the input's idempotency key answers
    /// `Deduplicated`; otherwise it refuses with
    /// [`RuntimeDriverError::NoExistingAdmission`] and admits nothing.
    pub async fn accept_existing_input_with_completion_for_attachment_and_member_residency(
        &self,
        witness: &RuntimeExecutorAttachmentWitness,
        input: Input,
        expected_member: Option<
            &meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
        >,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        self.accept_input_with_completion_for_attachment_and_member_residency_requiring(
            witness,
            input,
            expected_member,
            crate::accept::AdmissionRequirement::ExistingOnly,
        )
        .await
    }

    async fn accept_input_with_completion_for_attachment_and_member_residency_requiring(
        &self,
        witness: &RuntimeExecutorAttachmentWitness,
        input: Input,
        expected_member: Option<
            &meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
        >,
        admission_requirement: crate::accept::AdmissionRequirement,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        if !witness.belongs_to(self) {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "input admission attachment witness belongs to another machine".to_string(),
            });
        }
        let member_residency = expected_member
            .map_or(MemberResidencyExpectation::PeerOnly, |expected| {
                MemberResidencyExpectation::Placed(expected.clone())
            });
        match self
            .execute_meerkat_machine_ingress_command(MeerkatMachineCommand::AcceptWithCompletion {
                session_id: witness.session_id().clone(),
                input,
                register_completion: true,
                replay_policy: crate::accept::InputReplayPolicy::KeyOnly,
                admission_requirement,
                member_residency,
                expected_attachment: Some(witness.clone()),
                peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                operator_notice: None,
            })
            .await?
        {
            MeerkatMachineCommandResult::AcceptWithCompletion {
                outcome,
                handle,
                admission_signal: _,
            } => Ok((outcome, handle)),
            other => Err(RuntimeDriverError::Internal(format!(
                "unexpected exact-attachment member-residency accept result: {other:?}"
            ))),
        }
    }

    /// Accept one bridge/raw-peer input under an exact member-residency
    /// expectation. `None` means true PeerOnly (never VacantPlaced). The
    /// ingress command holds the stable slot and uses the session gate
    /// captured by that lease, so same-SessionId replacement cannot occur
    /// between fence validation and durable acceptance.
    pub async fn accept_input_with_completion_for_member_residency(
        &self,
        session_id: &SessionId,
        input: Input,
        expected_member: Option<
            &meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
        >,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        self.accept_input_end_for_member_residency(session_id, input, expected_member)
            .await
            .into_released()
    }

    /// The runtime row of the tracked delivery its payload input id names, as
    /// [`crate::service_ext::SessionServiceRuntimeExt::input_state`] reads it,
    /// live or from the store. A supervisor-bridge delivery keeps its payload
    /// input id as its input id and as the key it is submitted under, so the
    /// row is read by that id and is the delivery's only when it was admitted
    /// under that key
    /// ([`crate::input_state::StoredInputState::admitted_under_idempotency_key`]:
    /// the id itself, or a governed delivery's qualification of it). Another
    /// input that merely carries the id as its key is never it. `Ok(None)`
    /// when no such delivery was admitted.
    ///
    /// # Errors
    /// `ValidationFailed` when `payload_input_id` is not a canonical input
    /// id; otherwise the read's own errors.
    pub async fn tracked_delivery_input_state(
        &self,
        session_id: &SessionId,
        payload_input_id: &str,
    ) -> Result<Option<crate::input_state::StoredInputState>, RuntimeDriverError> {
        let input_id = crate::input_authority::tracked_delivery_input_id(payload_input_id)
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "tracked delivery input id '{payload_input_id}' is not a canonical input id"
                ),
            })?;
        let stored =
            crate::service_ext::SessionServiceRuntimeExt::input_state(self, session_id, &input_id)
                .await?;
        Ok(stored.filter(|stored| stored.admitted_under_idempotency_key(payload_input_id)))
    }

    /// Converge one exact durable tracked input to a runtime terminal under a
    /// full member-residency fence. Queued work is abandoned directly and
    /// persisted; staged/applied work is cancelled only through its exact run
    /// id so a retry can never interrupt a newer run.
    ///
    /// The host installs its durable `Cancelling` receipt before calling this
    /// method. Consequently a transient error is safe to retry and no delayed
    /// delivery can re-enter while runtime quiescence is incomplete.
    ///
    /// A tracked delivery is named by its payload input id, which is its input
    /// id: `idempotency_key` in canonical input id form names the delivery
    /// with that id, only when it was admitted under that key (a governed
    /// delivery under the key's qualification), and never another input that
    /// merely carries the id as its key. Any other key names the input its
    /// machine binding names.
    pub async fn cancel_tracked_input_for_member_incarnation(
        &self,
        session_id: &SessionId,
        idempotency_key: &str,
        expected_member: &meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
    ) -> Result<(), RuntimeDriverError> {
        use crate::input_state::{InputAbandonReason, InputLifecycleState};

        const SETTLE: std::time::Duration = std::time::Duration::from_secs(5);
        let deadline = Instant::now() + SETTLE;
        loop {
            enum Action {
                Done,
                PublishQueued {
                    driver: crate::meerkat_machine::driver::SharedDriver,
                    completions: crate::meerkat_machine::driver::SharedCompletionRegistry,
                    mutation_gate: SessionMutationGate,
                    publication_handle: Option<
                        std::sync::Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
                    >,
                    input_id: meerkat_core::lifecycle::InputId,
                    candidate_owner_input_id: Option<meerkat_core::lifecycle::InputId>,
                },
                CancelRun(meerkat_core::RunId),
                Retry,
            }

            // Bound before the member-effect authority so that it drops after
            // it: a committed cancellation is told once M is released, even
            // if a later step fails.
            let mut runless_terminal = self.runless_terminal_announcement();
            let authority = self
                .lock_member_effect_authority(session_id, expected_member)
                .await?;
            let (driver, completions, mutation_gate, publication_handle, durability_health) = {
                let sessions = self.sessions.read().await;
                let entry =
                    sessions
                        .get(session_id)
                        .ok_or_else(|| RuntimeDriverError::StaleAuthority {
                            reason: "tracked-input cancellation runtime session disappeared"
                                .to_string(),
                        })?;
                (
                    entry.driver.clone(),
                    entry.completions.clone(),
                    entry.mutation_gate.clone(),
                    entry.publication_handle(),
                    entry.durability_health.clone(),
                )
            };
            let (action, mut input_transitions) = {
                // The member authority above is not M, so a commit past its
                // deadline can still hold the driver: end typed once the
                // session degrades instead of waiting for the store.
                let mut driver_guard = super::lock_driver_live(&driver, durability_health.as_ref())
                    .await
                    .map_err(super::degraded_gate_wait_refusal)?;
                // Subscribed under the driver before the read: a lifecycle
                // step committed after it is a change on this receiver.
                let input_transitions = driver_guard.subscribe_input_transitions();
                let input_id = crate::input_authority::tracked_input_id_for_key(
                    driver_guard.as_driver(),
                    idempotency_key,
                );
                let action = match input_id {
                    None => Action::Done,
                    Some(input_id) => {
                        let stored = driver_guard.as_driver().stored_input_state(&input_id);
                        match stored {
                            None => Action::Done,
                            Some(stored) if stored.seed.terminal_outcome.is_some() => Action::Done,
                            Some(stored) if stored.seed.phase == InputLifecycleState::Queued => {
                                let reason = "tracked input cancelled before run".to_string();
                                let prepared = driver_guard
                                    .prepare_sole_runless_runtime_termination(&input_id, reason)?;
                                match driver_guard
                                    .abandon_queued_input(&input_id, InputAbandonReason::Cancelled)
                                    .await
                                {
                                    Ok(true) => {}
                                    // The machine decides: an input it says
                                    // is not queued is not cancelled here.
                                    Ok(false) => {
                                        driver_guard
                                            .rollback_prepared_sole_runless_termination(prepared);
                                        return Err(
                                            crate::meerkat_machine::driver::DriverEntry::queued_read_contradicted(
                                                &input_id,
                                            ),
                                        );
                                    }
                                    Err(error) => {
                                        driver_guard
                                            .rollback_prepared_sole_runless_termination(prepared);
                                        return Err(error);
                                    }
                                }
                                runless_terminal.owe();
                                let candidate_owner_input_id =
                                    crate::meerkat_machine::driver::DriverEntry::commit_prepared_sole_runless_termination(
                                        prepared,
                                    );
                                Action::PublishQueued {
                                    driver: driver.clone(),
                                    completions: completions.clone(),
                                    mutation_gate: mutation_gate.clone(),
                                    publication_handle: publication_handle.clone(),
                                    input_id,
                                    candidate_owner_input_id,
                                }
                            }
                            Some(stored) => stored
                                .seed
                                .last_run_id
                                .map_or(Action::Retry, Action::CancelRun),
                        }
                    }
                };
                (action, input_transitions)
            };
            match action {
                Action::Done => return Ok(()),
                Action::PublishQueued {
                    driver,
                    completions,
                    mutation_gate,
                    publication_handle,
                    input_id,
                    candidate_owner_input_id,
                } => {
                    let dispatch = match (
                        candidate_owner_input_id.as_ref(),
                        publication_handle.clone(),
                    ) {
                        (Some(_), Some(publication_handle)) => {
                            Some(self.prepare_runless_terminal_publication_dispatch(
                                &driver,
                                &completions,
                                &mutation_gate,
                                publication_handle,
                            )?)
                        }
                        _ => None,
                    };
                    // The terminal carrier is durable and any issued
                    // publication handle is actor-exact. Release both M and
                    // the member-residency slot before polling arbitrary
                    // publication IO so replacement is never pinned behind a
                    // wedged callback.
                    drop(authority);
                    // The abandoned input's terminal is durable and readable:
                    // tell the host before publication, whose failure leaves
                    // it terminal all the same.
                    runless_terminal.release();
                    let publication = if let Some((result_rx, start_tx)) = dispatch {
                        if let Some(start_tx) = start_tx {
                            let _ = start_tx.send(());
                        }
                        self.await_runless_terminal_publication_dispatch(
                            &LogicalRuntimeId::for_session(session_id),
                            result_rx,
                            Some(deadline),
                        )
                        .await
                    } else {
                        crate::control_plane::publish_and_resolve_runless_runtime_termination_before(
                            &driver,
                            Some(&completions),
                            publication_handle.as_deref(),
                            std::slice::from_ref(&input_id),
                            candidate_owner_input_id.as_ref(),
                            "tracked input cancelled before run",
                            Some(deadline),
                        )
                        .await
                    };
                    if let Err(error) = publication {
                        if candidate_owner_input_id.is_none() {
                            return Err(error);
                        }
                        crate::control_plane::converge_known_committed_runless_runtime_terminations_before(
                            &driver,
                            Some(&completions),
                            publication_handle.as_deref(),
                            Some(deadline),
                        )
                        .await?;
                    }
                    return Ok(());
                }
                Action::CancelRun(run_id) => {
                    drop(authority);
                    let _ = self
                        .hard_cancel_run_if_current_for_member_incarnation(
                            session_id,
                            &run_id,
                            expected_member,
                            "tracked input cancelled by supervisor".to_string(),
                        )
                        .await?;
                }
                Action::Retry => drop(authority),
            }
            // Only a read that still finds the input between steps reports
            // the settle bound: a wait that reaches it falls through to one
            // more read.
            if Instant::now() >= deadline {
                return Err(RuntimeDriverError::Internal(format!(
                    "tracked input '{idempotency_key}' did not reach a runtime terminal before the cancellation settle deadline"
                )));
            }
            // Park without the driver, so teardown can drop it and close the
            // step signal.
            drop(driver);
            Self::await_input_transition(&mut input_transitions, deadline).await;
        }
    }

    /// Converge one exact accepted input to a runtime terminal without ever
    /// falling back to the session's ambient current run.
    ///
    /// Request surfaces install this action only after admission has produced
    /// the input id. A delayed cancellation for input A therefore either
    /// abandons A while it is still queued or interrupts A's exact run id; it
    /// cannot interrupt a newer input B that has since become current. The
    /// captured driver pointer also turns same-`SessionId` replacement into a
    /// level-triggered no-op.
    ///
    /// Returns `true` when the exact input was observed (including already
    /// terminal) and `false` when its runtime attachment is gone or the input
    /// is absent. An observation carries across the passes of one call: a
    /// pass that finds no row for the input in the live ledger answers `true`
    /// when an earlier pass of the same call read the input there, since a
    /// row leaves that ledger only when its input's terminal is archived
    /// after its durable commit (an interrupted run can finalize and archive
    /// its input before the next pass reads). Both reads go through the
    /// driver captured at the start of the call, still the session's driver,
    /// under the session mutation gate. An input no pass of the call
    /// observed answers `false` when absent, as does a row the ledger keeps
    /// without its generated lifecycle state, and a missing, destroyed or
    /// replaced attachment answers `false` whatever an earlier pass observed.
    pub async fn cancel_input_if_present(
        &self,
        session_id: &SessionId,
        input_id: &meerkat_core::lifecycle::InputId,
        reason: impl Into<String>,
    ) -> Result<bool, RuntimeDriverError> {
        let machine = self.clone();
        let session_id = session_id.clone();
        let input_id = input_id.clone();
        let reason = reason.into();
        let cleanup_spawner = MachineCleanupTaskSpawner::acquire()?;
        let completion = cleanup_spawner.spawn(async move {
            machine
                .cancel_input_if_present_owned(&session_id, &input_id, reason)
                .await
        });
        completion.await.map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "owned exact-input cancellation ended without a result: {error}"
            ))
        })?
    }

    pub(super) async fn cancel_input_if_present_owned(
        &self,
        session_id: &SessionId,
        input_id: &meerkat_core::lifecycle::InputId,
        reason: String,
    ) -> Result<bool, RuntimeDriverError> {
        const SETTLE: std::time::Duration = std::time::Duration::from_secs(5);

        self.cancel_input_if_present_owned_before(
            session_id,
            input_id,
            reason,
            Instant::now() + SETTLE,
        )
        .await
    }

    pub(super) async fn cancel_input_if_present_owned_before(
        &self,
        session_id: &SessionId,
        input_id: &meerkat_core::lifecycle::InputId,
        reason: String,
        deadline: Instant,
    ) -> Result<bool, RuntimeDriverError> {
        use crate::input_state::{InputAbandonReason, InputLifecycleState};

        // Each pass holds the driver only while it reads and acts. A pass
        // that waits for the input's next lifecycle step parks without it,
        // so teardown can drop the driver and close the step signal.
        let attached_driver = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(false);
            };
            Arc::downgrade(&entry.driver)
        };
        // Whether a pass of this call has read the exact input in the live
        // ledger. A pass reads the ledger only while it holds the session
        // mutation gate for the captured driver, after finding that driver
        // still the session's, so only such a pass sets or consults it.
        let mut observed = false;
        let mut pass: u32 = 0;
        loop {
            enum Action {
                // `ledger_row`: the live ledger still holds the input's row,
                // whose generated lifecycle state is gone.
                Missing {
                    ledger_row: bool,
                },
                Settled,
                DrainTerminal {
                    completions: crate::meerkat_machine::driver::SharedCompletionRegistry,
                    publication_handle: Option<
                        std::sync::Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
                    >,
                },
                PublishQueued {
                    completions: crate::meerkat_machine::driver::SharedCompletionRegistry,
                    publication_handle: Option<
                        std::sync::Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
                    >,
                    candidate_owner_input_id: Option<meerkat_core::lifecycle::InputId>,
                },
                CancelRun(meerkat_core::RunId),
                Retry,
            }
            pass += 1;

            let Some(driver) = attached_driver.upgrade() else {
                return Ok(false);
            };
            // Bound before the driver gate so that it drops after it: a
            // committed cancellation is told once M is released, even if a
            // later step fails.
            let mut runless_terminal = self.runless_terminal_announcement();
            let authority = match self
                .lock_current_session_driver_gate(session_id, &driver)
                .await
            {
                Ok(authority) => authority,
                Err(
                    RuntimeDriverError::NotReady {
                        state: RuntimeState::Destroyed,
                    }
                    | RuntimeDriverError::Destroyed,
                ) => return Ok(false),
                Err(error) => return Err(error),
            };
            let (completions, publication_handle, mutation_gate) = {
                let sessions = self.sessions.read().await;
                let Some(entry) = sessions.get(session_id) else {
                    return Ok(false);
                };
                if !std::sync::Arc::ptr_eq(&entry.driver, &driver) {
                    return Ok(false);
                }
                (
                    entry.completions.clone(),
                    entry.publication_handle(),
                    entry.mutation_gate.clone(),
                )
            };
            let (action, mut input_transitions) = {
                let mut driver_guard = driver.lock().await;
                // Subscribed under the driver before the read: a lifecycle
                // step committed after it is a change on this receiver.
                let input_transitions = driver_guard.subscribe_input_transitions();
                let stored = driver_guard.as_driver().stored_input_state(input_id);
                observed |= stored.is_some();
                let action = match stored {
                    None => Action::Missing {
                        ledger_row: driver_guard.ledger().get(input_id).is_some(),
                    },
                    Some(stored) if stored.seed.terminal_outcome.is_some() => {
                        // A read that starts after the settle deadline (the
                        // one after a wait that reached it) waits for
                        // nothing, and a terminal input answers at once. A
                        // runless terminal still owed its publication keeps
                        // the drain, which at the spent deadline reports the
                        // publication outstanding instead of success.
                        if Instant::now() >= deadline
                            && !self.runless_terminal_publication_dispatch_pending(&driver)
                            && !Self::owes_runless_runtime_termination(&driver_guard).await?
                        {
                            Action::Settled
                        } else {
                            Action::DrainTerminal {
                                completions,
                                publication_handle,
                            }
                        }
                    }
                    Some(stored) if stored.seed.phase == InputLifecycleState::Queued => {
                        let prepared = driver_guard
                            .prepare_sole_runless_runtime_termination(input_id, reason.clone())?;
                        match driver_guard
                            .abandon_queued_input(input_id, InputAbandonReason::Cancelled)
                            .await
                        {
                            Ok(true) => {}
                            // The machine decides: an input it says is not
                            // queued is not cancelled here.
                            Ok(false) => {
                                driver_guard.rollback_prepared_sole_runless_termination(prepared);
                                return Err(
                                    crate::meerkat_machine::driver::DriverEntry::queued_read_contradicted(
                                        input_id,
                                    ),
                                );
                            }
                            Err(error) => {
                                driver_guard.rollback_prepared_sole_runless_termination(prepared);
                                return Err(error);
                            }
                        }
                        runless_terminal.owe();
                        let candidate_owner_input_id =
                            crate::meerkat_machine::driver::DriverEntry::commit_prepared_sole_runless_termination(
                                prepared,
                            );
                        Action::PublishQueued {
                            completions,
                            publication_handle,
                            candidate_owner_input_id,
                        }
                    }
                    Some(stored) => stored
                        .seed
                        .last_run_id
                        .map_or(Action::Retry, Action::CancelRun),
                };
                (action, input_transitions)
            };

            match action {
                Action::Missing { ledger_row } => {
                    // A row leaves the live ledger only when its input's
                    // terminal is archived after its durable commit. An
                    // input an earlier pass observed and whose row is gone
                    // therefore reached its terminal: the cancellation met
                    // its exact input. An input no pass observed is absent,
                    // and a row kept without its generated state was not
                    // archived.
                    let answer = observed && !ledger_row;
                    tracing::debug!(
                        %session_id,
                        %input_id,
                        pass,
                        observed,
                        ledger_row,
                        answer,
                        "exact-input cancellation found no live input state"
                    );
                    return Ok(answer);
                }
                Action::Settled => return Ok(true),
                Action::DrainTerminal {
                    completions,
                    publication_handle,
                } => {
                    // A prior attempt may have committed the runless terminal
                    // carrier and then lost publication. Terminal observation
                    // is not success until canonical recovery has published
                    // that carrier and resolved its waiter.
                    let dispatch =
                        match self.existing_runless_terminal_publication_dispatch(&driver) {
                            Some(result_rx) => Some((result_rx, None)),
                            None => publication_handle
                                .map(|publication_handle| {
                                    self.prepare_runless_terminal_publication_dispatch(
                                        &driver,
                                        &completions,
                                        &mutation_gate,
                                        publication_handle,
                                    )
                                })
                                .transpose()?,
                        };
                    drop(authority);
                    // The attempt that committed the carrier may have ended
                    // before it sent the answer its abandonment made owed:
                    // sent here as there, before the waiter is resolved.
                    let deadline = deadline
                        + self
                            .send_owed_peer_end_answers_before_an_exact_cancel_resolves_its_waiter(
                                session_id,
                            )
                            .await;
                    if let Some((result_rx, start_tx)) = dispatch {
                        if let Some(start_tx) = start_tx {
                            let _ = start_tx.send(());
                        }
                        self.await_runless_terminal_publication_dispatch(
                            &LogicalRuntimeId::for_session(session_id),
                            result_rx,
                            Some(deadline),
                        )
                        .await?;
                    } else {
                        crate::control_plane::converge_known_committed_runless_runtime_terminations_before(
                            &driver,
                            Some(&completions),
                            None,
                            Some(deadline),
                        )
                        .await?;
                    }
                    return Ok(true);
                }
                Action::PublishQueued {
                    completions,
                    publication_handle,
                    candidate_owner_input_id,
                } => {
                    let dispatch = match (
                        candidate_owner_input_id.as_ref(),
                        publication_handle.clone(),
                    ) {
                        (Some(_), Some(publication_handle)) => {
                            Some(self.prepare_runless_terminal_publication_dispatch(
                                &driver,
                                &completions,
                                &mutation_gate,
                                publication_handle,
                            )?)
                        }
                        _ => None,
                    };
                    drop(authority);
                    // The abandoned input's terminal is durable and readable:
                    // tell the host before publication, whose failure leaves
                    // it terminal all the same.
                    runless_terminal.release();
                    // An accepted peer input ended here, and its answer is
                    // owed from the abandonment. It is sent now, before the
                    // publication resolves the input's waiter: a caller that
                    // goes on to take the wire away must not race the
                    // completion bridge that resolution wakes.
                    let deadline = deadline
                        + self
                            .send_owed_peer_end_answers_before_an_exact_cancel_resolves_its_waiter(
                                session_id,
                            )
                            .await;
                    let publication = if let Some((result_rx, start_tx)) = dispatch {
                        if let Some(start_tx) = start_tx {
                            let _ = start_tx.send(());
                        }
                        self.await_runless_terminal_publication_dispatch(
                            &LogicalRuntimeId::for_session(session_id),
                            result_rx,
                            Some(deadline),
                        )
                        .await
                    } else {
                        crate::control_plane::publish_and_resolve_runless_runtime_termination_before(
                            &driver,
                            Some(&completions),
                            None,
                            std::slice::from_ref(input_id),
                            candidate_owner_input_id.as_ref(),
                            &reason,
                            Some(deadline),
                        )
                        .await
                    };
                    if let Err(error) = publication {
                        if candidate_owner_input_id.is_none() {
                            // Nondirected completion has no durable outbox to
                            // authorize replay. Its process-owned handoff
                            // either completed or returned the exact fatal
                            // error; an empty recovery scan is not success.
                            return Err(error);
                        }
                        tracing::warn!(
                            %session_id,
                            %input_id,
                            error = %error,
                            "exact queued-input cancellation committed its terminal carrier; retrying canonical publication recovery"
                        );
                        crate::control_plane::converge_known_committed_runless_runtime_terminations_before(
                            &driver,
                            Some(&completions),
                            publication_handle.as_deref(),
                            Some(deadline),
                        )
                        .await?;
                    }
                    return Ok(true);
                }
                Action::CancelRun(run_id) => {
                    drop(authority);
                    let _ = self
                        .hard_cancel_run_if_current(session_id, &run_id, reason.clone())
                        .await?;
                    // The run may have terminalized between the exact input
                    // read and the run-fenced interrupt. Re-read A instead of
                    // ever widening to the ambient current run.
                }
                Action::Retry => {
                    drop(authority);
                }
            }

            // Only a read that still finds the input between steps reports
            // the settle bound: a wait that reaches it falls through to one
            // more read.
            if Instant::now() >= deadline {
                return Err(RuntimeDriverError::Internal(format!(
                    "input '{input_id}' did not reach a runtime terminal before the cancellation settle deadline"
                )));
            }
            drop(driver);
            Self::await_input_transition(&mut input_transitions, deadline).await;
        }
    }

    /// Wait for the input lifecycle step committed after `input_transitions`
    /// was subscribed: that step, not a timer, orders the caller's next read
    /// of an input caught between steps. Callers subscribe under the driver
    /// lock before they read the input. The publisher bumps from
    /// `EphemeralRuntimeDriver::absorb_dsl_effects` while it holds that lock,
    /// so no bump can fall between the read and the subscribe. A closed
    /// signal (the driver was torn down or rebuilt) also ends the wait: the
    /// next read resolves the session again. So does `deadline`, and a wait
    /// that reaches it is no answer either: the caller reads once more and
    /// reports the settle bound only if that read still finds the input
    /// between steps. A step committed without the signal therefore costs at
    /// most the bound, never a false settle error.
    async fn await_input_transition(
        input_transitions: &mut crate::tokio::sync::watch::Receiver<u64>,
        deadline: Instant,
    ) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        // A step, a closed signal and the deadline all send the caller back
        // to read the input.
        let _ = crate::tokio::time::timeout(remaining, input_transitions.changed()).await;
    }

    /// Whether a committed runless runtime-termination carrier on this driver
    /// still waits for its publication: what the terminal drain of an exact
    /// cancellation publishes before it answers. The row predicate of
    /// `control_plane::has_committed_runless_recovery_carrier`, without its
    /// stop-only runtime phase gate, since a queued-input abandon commits its
    /// carrier while the runtime runs.
    async fn owes_runless_runtime_termination(
        driver: &crate::meerkat_machine::driver::DriverEntry,
    ) -> Result<bool, RuntimeDriverError> {
        Ok(driver
            .pending_terminal_input_states()
            .await?
            .iter()
            .any(crate::control_plane::carries_unpublished_runless_termination))
    }

    pub fn accept_input_with_completion_boxed<'a>(
        &'a self,
        session_id: &'a SessionId,
        input: Input,
    ) -> AcceptInputWithCompletionFuture<'a> {
        let input_id = input.id().clone();
        self.accept_boxed_input_with_completion(session_id, Box::new(input), input_id)
    }

    pub fn accept_boxed_input_with_completion<'a>(
        &'a self,
        session_id: &'a SessionId,
        input: Box<Input>,
        _input_id: InputId,
    ) -> AcceptInputWithCompletionFuture<'a> {
        self.accept_boxed_input_with_completion_requiring(
            session_id,
            input,
            crate::accept::AdmissionRequirement::Any,
        )
    }

    /// The deduplicate-only admission of
    /// [`SessionServiceRuntimeExt::accept_existing_input_with_completion`]:
    /// the ordinary ingress command with
    /// `AdmissionRequirement::ExistingOnly`, decided by the
    /// session's driver where it decides deduplication.
    pub fn accept_existing_input_with_completion_boxed<'a>(
        &'a self,
        session_id: &'a SessionId,
        input: Input,
    ) -> AcceptInputWithCompletionFuture<'a> {
        self.accept_boxed_input_with_completion_requiring(
            session_id,
            Box::new(input),
            crate::accept::AdmissionRequirement::ExistingOnly,
        )
    }

    fn accept_boxed_input_with_completion_requiring<'a>(
        &'a self,
        session_id: &'a SessionId,
        input: Box<Input>,
        admission_requirement: crate::accept::AdmissionRequirement,
    ) -> AcceptInputWithCompletionFuture<'a> {
        let session_id = session_id.clone();
        Box::pin(async move {
            let input = *input;
            match self
                .execute_meerkat_machine_ingress_command(
                    MeerkatMachineCommand::AcceptWithCompletion {
                        session_id: session_id.clone(),
                        input,
                        register_completion: true,
                        replay_policy: crate::accept::InputReplayPolicy::KeyOnly,
                        admission_requirement,
                        member_residency: MemberResidencyExpectation::Unfenced,
                        expected_attachment: None,
                        peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                        operator_notice: None,
                    },
                )
                .await?
            {
                MeerkatMachineCommandResult::AcceptWithCompletion {
                    outcome,
                    handle,
                    admission_signal: _,
                } => Ok((outcome, handle)),
                other => Err(RuntimeDriverError::Internal(format!(
                    "unexpected command result for accept_input_with_completion: {other:?}"
                ))),
            }
        })
    }

    /// Accept an input but intentionally do not wake the runtime loop.
    ///
    /// This is reserved for explicitly queued-only surface contracts that
    /// stage work for the next turn boundary instead of waking an idle session
    /// immediately.
    pub async fn accept_input_without_wake(
        &self,
        session_id: &SessionId,
        input: Input,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        match self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::AcceptWithoutWake {
                    session_id: session_id.clone(),
                    input,
                },
            )
            .await
            .map_err(MeerkatMachine::driver_error_from_command_error)?
        {
            MeerkatMachineCommandResult::AcceptOutcome(outcome) => Ok(outcome),
            other => Err(RuntimeDriverError::Internal(format!(
                "unexpected command result for accept_input_without_wake: {other:?}"
            ))),
        }
    }

    /// Get the shared ops lifecycle registry for a session/runtime instance.
    pub async fn ops_lifecycle_registry(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>> {
        match self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::OpsLifecycleRegistry {
                    session_id: session_id.clone(),
                },
            )
            .await
        {
            Ok(MeerkatMachineCommandResult::OpsLifecycleRegistry(registry)) => registry,
            Ok(_) => {
                tracing::error!("ops_lifecycle_registry: unexpected command result variant");
                None
            }
            Err(_) => None,
        }
    }

    /// Prepare canonical runtime bindings for a session.
    ///
    /// This is the single canonical helper that replaces the hand-rolled
    /// `register_session()` + `ops_lifecycle_registry()` + manual threading
    /// dance. All runtime-backed surfaces should call this instead.
    ///
    /// The method is idempotent: if the session is already registered, it
    /// returns bindings from the existing entry. The epoch_id is stable
    /// across repeated calls for the same session.
    pub async fn prepare_bindings(
        &self,
        session_id: SessionId,
    ) -> Result<meerkat_core::SessionRuntimeBindings, RuntimeBindingsError> {
        match self
            .prepare_idempotent_session_runtime_bindings(
                &session_id,
                super::dispatch_session::SessionBindingPreparation::AuthoritativeRuntimeBinding,
            )
            .await
        {
            Ok(MeerkatMachineCommandResult::Bindings(bindings)) => Ok(bindings),
            Ok(_) => {
                tracing::error!("prepare_bindings: unexpected command result variant");
                Err(RuntimeBindingsError::SessionNotFound(session_id))
            }
            Err(err) => Err(RuntimeBindingsError::from_preparation_error(
                session_id, &err,
            )),
        }
    }

    /// Install the exact runtime-placement tuple for a session whose local
    /// resources were created with [`Self::prepare_local_session_bindings`].
    ///
    /// Remote mob hosts cannot use [`Self::prepare_bindings`]: that helper
    /// derives a session-owned runtime id with fence/generation zero. The
    /// controller already supplied the canonical member incarnation, so the
    /// host must commit those exact facts through generated
    /// `PrepareBindings` authority before attaching an executor or accepting a
    /// turn. The placement is a mob member's, so the composition owns the
    /// registration's residency: an empty resume keeps it serving.
    pub async fn prepare_runtime_placement_binding(
        &self,
        session_id: SessionId,
        agent_runtime_id: crate::identifiers::LogicalRuntimeId,
        fence_token: u64,
        generation: u64,
    ) -> Result<(), RuntimeBindingsError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(&session_id)
            .await
            .map_err(|error| match error {
                RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                } => RuntimeBindingsError::SessionNotFound(session_id.clone()),
                error => RuntimeBindingsError::PrepareFailed(session_id.clone(), error.to_string()),
            })?;
        let (driver_handle, epoch_id) = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(&session_id)
                .ok_or_else(|| RuntimeBindingsError::SessionNotFound(session_id.clone()))?;
            (Arc::clone(&entry.driver), entry.epoch_id.clone())
        };
        self.commit_runtime_placement_binding(
            &session_id,
            &driver_handle,
            &epoch_id,
            agent_runtime_id,
            fence_token,
            generation,
            crate::meerkat_machine::dsl::SessionResidencyOwner::Composition,
        )
        .await
        .map_err(|error| RuntimeBindingsError::PrepareFailed(session_id, error.to_string()))
    }

    /// Prepare factory-consumable session runtime resources without emitting
    /// cross-machine binding signals.
    ///
    /// Mob provisioning uses this to pre-create the session-owned handle bundle
    /// before `MobMachine::Spawn` has committed the member runtime id. The
    /// authoritative mob binding is routed later through
    /// `RequestRuntimeBinding -> PrepareBindings`, which emits the typed
    /// `RuntimeBound` signal with the mob-owned `AgentRuntimeId` and fence.
    pub async fn prepare_local_session_bindings(
        &self,
        session_id: SessionId,
    ) -> Result<meerkat_core::SessionRuntimeBindings, RuntimeBindingsError> {
        match self
            .prepare_idempotent_session_runtime_bindings(
                &session_id,
                super::dispatch_session::SessionBindingPreparation::LocalSessionResources(
                    super::LocalSessionMaterializationMode::Ordinary,
                ),
            )
            .await
        {
            Ok(MeerkatMachineCommandResult::Bindings(bindings)) => Ok(bindings),
            Ok(_) => {
                tracing::error!(
                    "prepare_local_session_bindings: unexpected command result variant"
                );
                Err(RuntimeBindingsError::SessionNotFound(session_id))
            }
            // Never launder the real preparation failure into "session not
            // found": a typed machine rejection (e.g. a PrepareBindings
            // guard) must reach the caller verbatim — the field spent a
            // debugging cycle on "not found in runtime adapter after
            // registration" that was actually a binding guard rejection. A
            // hosting refusal keeps its typed session error.
            Err(err) => Err(RuntimeBindingsError::from_preparation_error(
                session_id, &err,
            )),
        }
    }

    /// [`Self::prepare_local_session_bindings`] for a caller that must not
    /// re-admit a stopped attachment's residue, such as a mob's start
    /// restoring a member whose runtime a host may stop at any moment.
    ///
    /// Registering a session whose registration is `Stopped` re-admits it
    /// and retires its completed stop record, while the stopped attachment's
    /// retained handles stay on the registration: no materialization can
    /// claim it afterwards, and
    /// [`Self::take_over_stopped_attachment_registration_if_current`] no
    /// longer admits it. This method decides and registers in one admission
    /// instead. Where the registration holds both the session's registration
    /// transaction and its mutation gate, and before any registration is
    /// staged, it reads whether the session's registration is the completed
    /// residue of a stopped attachment, by the take-over's own test. Such a
    /// registration is not re-admitted: it is taken over, and the answer is
    /// [`LocalBindingsOrStoppedResidue::TookOverStoppedResidue`]. A stop
    /// whose cleanup is still in flight is joined for at most
    /// `stop_cleanup_join_bound` and then decided on its result.
    ///
    /// Every other case answers as `prepare_local_session_bindings` does: a
    /// registration that is not such a residue is registered or refused as
    /// before, and a cleanup still running at the bound, a failed cleanup
    /// and a registration another owner holds keep their refusals. A
    /// registration that another party re-admits or unregisters between the
    /// read and the take-over is registered once more, as before.
    ///
    /// [`LocalBindingsOrStoppedResidue::TookOverStoppedResidue`]: super::LocalBindingsOrStoppedResidue::TookOverStoppedResidue
    pub async fn prepare_local_session_bindings_or_take_over_stopped_residue(
        &self,
        session_id: SessionId,
        stop_cleanup_join_bound: std::time::Duration,
    ) -> Result<super::LocalBindingsOrStoppedResidue, RuntimeBindingsError> {
        let met_stopped_residue = std::sync::atomic::AtomicBool::new(false);
        let refused = match self
            .prepare_idempotent_session_runtime_bindings_refusing_stopped_residue(
                &session_id,
                &met_stopped_residue,
            )
            .await
        {
            Ok(MeerkatMachineCommandResult::Bindings(bindings)) => {
                return Ok(super::LocalBindingsOrStoppedResidue::Bindings(bindings));
            }
            Ok(_) => {
                tracing::error!(
                    "prepare_local_session_bindings_or_take_over_stopped_residue: unexpected command result variant"
                );
                return Err(RuntimeBindingsError::SessionNotFound(session_id));
            }
            Err(error) => error,
        };
        let stop_observed = met_stopped_residue.load(std::sync::atomic::Ordering::Acquire)
            || matches!(refused, RuntimeDriverError::RuntimeStopInProgress { .. });
        if !stop_observed {
            return Err(RuntimeBindingsError::from_preparation_error(
                session_id, &refused,
            ));
        }
        let Some(registration) = self.current_session_registration_witness(&session_id).await
        else {
            // Another party unregistered the session meanwhile: register it
            // as before.
            return self
                .prepare_local_session_bindings(session_id)
                .await
                .map(super::LocalBindingsOrStoppedResidue::Bindings);
        };
        match self
            .take_over_stopped_attachment_registration_if_current(
                &registration,
                stop_cleanup_join_bound,
            )
            .await
        {
            Ok(super::StoppedRegistrationTakeover::Unregistered) => {
                Ok(super::LocalBindingsOrStoppedResidue::TookOverStoppedResidue)
            }
            // The cleanup is still running at the bound: the refusal the
            // registration gave stands, as before.
            Ok(super::StoppedRegistrationTakeover::StopCleanupPending) => Err(
                RuntimeBindingsError::from_preparation_error(session_id, &refused),
            ),
            // No longer the residue this method read (another party
            // registered or unregistered the session meanwhile, or the
            // joined cleanup failed): register as before, and let that
            // registration's own answer stand.
            Ok(_) => self
                .prepare_local_session_bindings(session_id)
                .await
                .map(super::LocalBindingsOrStoppedResidue::Bindings),
            Err(error) => Err(RuntimeBindingsError::from_preparation_error(
                session_id, &error,
            )),
        }
    }

    /// [`Self::prepare_idempotent_session_runtime_bindings`] of a session's
    /// local resources, refusing a stopped attachment's residue before
    /// anything is staged and reporting it through `met_stopped_residue`.
    async fn prepare_idempotent_session_runtime_bindings_refusing_stopped_residue(
        &self,
        session_id: &SessionId,
        met_stopped_residue: &std::sync::atomic::AtomicBool,
    ) -> Result<MeerkatMachineCommandResult, RuntimeDriverError> {
        let preparation = super::dispatch_session::SessionBindingPreparation::LocalSessionResources(
            super::LocalSessionMaterializationMode::Ordinary,
        );
        let mut attempt = super::session_management::IdempotentBindingPreparationAttempt::new();
        let first = crate::stack_relief::box_in_own_frame(|| {
            self.prepare_session_runtime_bindings_refusing_stopped_residue(
                session_id.clone(),
                preparation,
                Some(&mut attempt),
                met_stopped_residue,
            )
        })
        .await;
        let error = match first {
            Ok(result) => return Ok(result),
            Err(error) => error,
        };
        if met_stopped_residue.load(std::sync::atomic::Ordering::Acquire)
            || !attempt.wait_for_captured_unregister(session_id).await?
        {
            return Err(error);
        }
        crate::stack_relief::box_in_own_frame(|| {
            self.prepare_session_runtime_bindings_refusing_stopped_residue(
                session_id.clone(),
                preparation,
                Some(&mut attempt),
                met_stopped_residue,
            )
        })
        .await
    }

    pub(super) async fn prepare_idempotent_session_runtime_bindings(
        &self,
        session_id: &SessionId,
        preparation: super::dispatch_session::SessionBindingPreparation,
    ) -> Result<MeerkatMachineCommandResult, RuntimeDriverError> {
        let mut attempt = super::session_management::IdempotentBindingPreparationAttempt::new();
        let first = crate::stack_relief::box_in_own_frame(|| {
            self.prepare_session_runtime_bindings_with_attempt(
                session_id.clone(),
                preparation,
                Some(&mut attempt),
            )
        })
        .await;
        let error = match first {
            Ok(result) => return Ok(result),
            Err(error) => error,
        };
        if !attempt.wait_for_captured_unregister(session_id).await? {
            return Err(error);
        }
        crate::stack_relief::box_in_own_frame(|| {
            self.prepare_session_runtime_bindings_with_attempt(
                session_id.clone(),
                preparation,
                Some(&mut attempt),
            )
        })
        .await
    }
}
