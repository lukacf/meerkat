use super::*;
use crate::input_state::StoredInputState;
use crate::store::{RuntimeSessionAuthority, RuntimeSessionPersistenceProfile};

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl SessionServiceRuntimeExt for MeerkatMachine {
    async fn accept_input(
        &self,
        session_id: &SessionId,
        input: Input,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::AcceptWithCompletion {
                    session_id: session_id.clone(),
                    input,
                    register_completion: false,
                    replay_policy: crate::accept::InputReplayPolicy::KeyOnly,
                    admission_requirement: crate::accept::AdmissionRequirement::Any,
                    member_residency: MemberResidencyExpectation::Unfenced,
                    expected_attachment: None,
                    peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                    operator_notice: None,
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::accept_input",
            |result| match result {
                MeerkatMachineCommandResult::AcceptWithCompletion {
                    outcome,
                    handle: _,
                    admission_signal: _,
                } => Ok(outcome),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn accept_input_with_completion(
        &self,
        session_id: &SessionId,
        input: Input,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        tracing::debug!(
            session_id = %session_id,
            input_id = %input.id(),
            "SessionServiceRuntimeExt::accept_input_with_completion entered"
        );
        self.accept_input_with_completion_boxed(session_id, input)
            .await
    }

    async fn accept_existing_input_with_completion(
        &self,
        session_id: &SessionId,
        input: Input,
    ) -> Result<(AcceptOutcome, Option<crate::completion::CompletionHandle>), RuntimeDriverError>
    {
        tracing::debug!(
            session_id = %session_id,
            input_id = %input.id(),
            "SessionServiceRuntimeExt::accept_existing_input_with_completion entered"
        );
        self.accept_existing_input_with_completion_boxed(session_id, input)
            .await
    }

    async fn runtime_state(
        &self,
        session_id: &SessionId,
    ) -> Result<RuntimeState, RuntimeDriverError> {
        let runtime_id = MeerkatMachine::logical_runtime_id(session_id);
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::RuntimeState { runtime_id },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::runtime_state",
            |result| match result {
                MeerkatMachineCommandResult::RuntimeState(state) => Ok(state),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn retire_runtime(
        &self,
        session_id: &SessionId,
    ) -> Result<RetireReport, RuntimeDriverError> {
        let runtime_id = MeerkatMachine::logical_runtime_id(session_id);
        let result = self
            .execute_meerkat_machine_command(None, MeerkatMachineCommand::Retire { runtime_id })
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::retire_runtime",
            |result| match result {
                MeerkatMachineCommandResult::RetireReport(report) => Ok(report),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn reset_runtime(
        &self,
        session_id: &SessionId,
    ) -> Result<ResetReport, RuntimeDriverError> {
        let runtime_id = MeerkatMachine::logical_runtime_id(session_id);
        let result = self
            .execute_meerkat_machine_command(None, MeerkatMachineCommand::Reset { runtime_id })
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::reset_runtime",
            |result| match result {
                MeerkatMachineCommandResult::ResetReport(report) => Ok(report),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn input_state(
        &self,
        session_id: &SessionId,
        input_id: &InputId,
    ) -> Result<Option<StoredInputState>, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::InputState {
                    session_id: session_id.clone(),
                    input_id: input_id.clone(),
                },
            )
            .await;
        crate::stack_relief::box_in_own_frame(|| {
            self.input_state_command_result(
                session_id,
                "SessionServiceRuntimeExt::input_state",
                result,
            )
        })
        .await
    }

    async fn input_terminal_completion(
        &self,
        session_id: &SessionId,
        input_id: &InputId,
    ) -> Result<Option<crate::completion::CompletionOutcome>, RuntimeDriverError> {
        let target = {
            let sessions = self.sessions.read().await;
            sessions
                .get(session_id)
                .map(|entry| (entry.driver.clone(), entry.durability_health.clone()))
        };
        if let Some((driver, durability_health)) = target {
            // A degraded session whose driver a commit past its deadline
            // still holds cannot say yet whether the input is terminal. It
            // refuses with the retryable InputTerminalNotYetReadable: the
            // reload settles that commit, and a later read resolves it.
            let driver = super::lock_driver_live(&driver, durability_health.as_ref())
                .await
                .map_err(|required| RuntimeDriverError::InputTerminalNotYetReadable {
                    input_id: input_id.clone(),
                    reason: format!(
                        "the terminal of input {input_id} is not known yet: {required}; read it again after the session reloads"
                    ),
                })?;
            if let Some(row) = driver.as_driver().stored_input_state(input_id) {
                let outcome = driver.exact_input_terminal_completion_outcome(input_id)?;
                let permitted = super::scoped_context::disclosure_permitted_with(
                    Some(&driver.shared_dsl_authority()),
                    &row.state,
                    super::scoped_context::scoped_host_posture(
                        &self.native_work_authorization_host,
                    ),
                );
                return super::scoped_context::withhold_undisclosed(outcome, permitted, input_id);
            }
            // Completed inputs leave the hot machine after their durable
            // terminal receipt commits. An attached session must read that
            // receipt from its store just as an unregistered session does.
            if self.store.is_none() {
                return Ok(None);
            }
        }

        let Some(store) = self.store.as_ref() else {
            return Err(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            });
        };
        let runtime_id = Self::logical_runtime_id(session_id);
        let mut target_rows = store
            .load_input_states_by_ids(&runtime_id, std::slice::from_ref(input_id))
            .await
            .map_err(|error| Self::terminal_completion_store_error(&runtime_id, error))?;
        let Some(target) = target_rows.pop().ok_or_else(|| {
            RuntimeDriverError::Internal(
                "exact terminal completion target read returned the wrong cardinality".to_string(),
            )
        })?
        else {
            let lifecycle = store
                .load_machine_lifecycle_record(&runtime_id)
                .await
                .map_err(|error| Self::terminal_completion_store_error(&runtime_id, error))?;
            return if lifecycle.is_some() {
                Ok(None)
            } else {
                Err(RuntimeDriverError::NotFound {
                    runtime_id: runtime_id.clone(),
                })
            };
        };
        let row = target.state.clone();
        let witnesses =
            Self::load_durable_terminal_completion_rows(store.as_ref(), &runtime_id, target)
                .await?;
        let outcome =
            crate::input_state::input_terminal_completion_outcome(&witnesses, input_id)
                .map_err(crate::input_state::InputTerminalCompletionReadError::into_driver_error)?;
        // Decided after the last awaited load, immediately before release.
        let permitted = self
            .stored_result_disclosure_permitted(session_id, &row)
            .await;
        super::scoped_context::withhold_undisclosed(outcome, permitted, input_id)
    }

    async fn input_state_by_idempotency_key(
        &self,
        session_id: &SessionId,
        idempotency_key: &str,
    ) -> Result<Option<StoredInputState>, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::InputStateByIdempotencyKey {
                    session_id: session_id.clone(),
                    idempotency_key: idempotency_key.to_string(),
                },
            )
            .await;
        crate::stack_relief::box_in_own_frame(|| {
            self.input_state_command_result(
                session_id,
                "SessionServiceRuntimeExt::input_state_by_idempotency_key",
                result,
            )
        })
        .await
    }

    async fn durable_input_state_by_idempotency_key(
        &self,
        session_id: &SessionId,
        idempotency_key: &str,
    ) -> Result<Option<StoredInputState>, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::DurableInputStateByIdempotencyKey {
                    session_id: session_id.clone(),
                    idempotency_key: idempotency_key.to_string(),
                },
            )
            .await;
        crate::stack_relief::box_in_own_frame(|| {
            self.input_state_command_result(
                session_id,
                "SessionServiceRuntimeExt::durable_input_state_by_idempotency_key",
                result,
            )
        })
        .await
    }

    async fn durable_admitted_original(
        &self,
        session_id: &SessionId,
        expected: &Input,
    ) -> Result<DurableAdmittedOriginal, DurableAdmittedOriginalRefusal> {
        MeerkatMachine::durable_admitted_original(self, session_id, expected).await
    }

    async fn interaction_terminal_status(
        &self,
        session_id: &SessionId,
        selector: crate::terminal_status::InteractionSelector,
    ) -> Result<
        Option<crate::terminal_status::Sourced<crate::terminal_status::InteractionTerminalReport>>,
        RuntimeDriverError,
    > {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::InteractionTerminalStatus {
                    session_id: session_id.clone(),
                    selector,
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::interaction_terminal_status",
            |result| match result {
                MeerkatMachineCommandResult::InteractionTerminalStatus(report) => Ok(report),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn run_terminal_status(
        &self,
        session_id: &SessionId,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<
        crate::terminal_status::Sourced<crate::terminal_status::RunTerminalReport>,
        RuntimeDriverError,
    > {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::RunTerminalStatus {
                    session_id: session_id.clone(),
                    run_id: run_id.clone(),
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::run_terminal_status",
            |result| match result {
                MeerkatMachineCommandResult::RunTerminalStatus(report) => Ok(report),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn list_active_inputs(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::ListActiveInputs {
                    session_id: session_id.clone(),
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::list_active_inputs",
            |result| match result {
                MeerkatMachineCommandResult::ActiveInputs(inputs) => Ok(inputs),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn list_session_inputs(
        &self,
        session_id: &SessionId,
        ended_tail: usize,
    ) -> Result<crate::session_inputs::SessionInputsRead, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::ListSessionInputs {
                    session_id: session_id.clone(),
                    ended_tail,
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::list_session_inputs",
            |result| match result {
                MeerkatMachineCommandResult::SessionInputs(read) => Ok(read),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn reconfigure_session_llm_identity(
        &self,
        session_id: &SessionId,
        request: SessionLlmReconfigureRequest,
    ) -> Result<SessionLlmReconfigureReport, RuntimeDriverError> {
        let host = self.llm_reconfigure_host()?;
        let _turn_finalization_guard = host.acquire_turn_finalization_boundary(session_id).await?;
        self.reconfigure_session_llm_identity_under_turn_finalization_boundary(session_id, request)
            .await
    }

    async fn resolved_session_llm_capabilities(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<SessionLlmCapabilitySurface>, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::ResolvedSessionLlmCapabilities {
                    session_id: session_id.clone(),
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::resolved_session_llm_capabilities",
            |result| match result {
                MeerkatMachineCommandResult::ResolvedSessionLlmCapabilities(capabilities) => {
                    Ok(capabilities)
                }
                other => Err(Box::new(other)),
            },
        )
    }

    async fn configure_model_routing_baseline(
        &self,
        session_id: &SessionId,
        baseline_model: meerkat_core::lifecycle::run_primitive::ModelId,
        realtime_capable: bool,
    ) -> Result<(), RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::ConfigureModelRoutingBaseline {
                    session_id: session_id.clone(),
                    baseline_model,
                    realtime_capable,
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::configure_model_routing_baseline",
            |result| match result {
                MeerkatMachineCommandResult::Unit => Ok(()),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn session_model_routing_status(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::image_generation::SessionModelRoutingStatus, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::SessionModelRoutingStatus {
                    session_id: session_id.clone(),
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::session_model_routing_status",
            |result| match result {
                MeerkatMachineCommandResult::SessionModelRoutingStatus(status) => Ok(status),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn request_switch_turn(
        &self,
        session_id: &SessionId,
        request: crate::meerkat_machine_types::SwitchTurnRequest,
    ) -> Result<meerkat_core::image_generation::SwitchTurnControlResult, RuntimeDriverError> {
        // UntilChanged performs a live LLM reconfigure inside the generated
        // switch transaction. Enclose the complete routing + live mutation +
        // persistence sequence in the same stable service boundary as direct
        // reconfigure; the nested host methods deliberately acquire recovery
        // only while the machine mutation gate is held.
        let until_changed = matches!(
            &request.intent.duration,
            meerkat_core::image_generation::SwitchTurnDuration::UntilChanged
        );
        let host = if until_changed {
            Some(self.llm_reconfigure_host()?)
        } else {
            self.llm_reconfigure_host
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        };
        // A recorded denial is the request's answer, read before any wait
        // for the host: a retry of a denied request waits for no turn and
        // looks at no target.
        if let Some(denied) = self
            .recorded_switch_turn_result(session_id, request.request_id)
            .await
            .map_err(Self::driver_error_from_control_plane_error)?
        {
            return Ok(denied);
        }
        // The target is judged against the identity generated state holds
        // for the session, and the request is decided only while the session
        // still holds it. A session whose identity generated state does not
        // hold yet gives that check nothing to compare: only then a finite
        // request takes the turn-finalization boundary too, and the identity
        // is read from the host under it. A request whose wait for the
        // boundary is dropped has staged nothing.
        let identity_unknown = host.is_some()
            && self
                .current_session_llm_identity(session_id)
                .await
                .map_err(Self::driver_error_from_control_plane_error)?
                .is_none();
        let _turn_finalization_guard = match host.as_ref() {
            Some(host) if until_changed || identity_unknown => {
                Some(host.acquire_turn_finalization_boundary(session_id).await?)
            }
            _ => None,
        };
        if identity_unknown && let Some(host) = host.as_ref() {
            let _mutation_guard = self
                .lock_current_durability_ready_session_mutation_gate(session_id)
                .await?;
            let hydrated = host.hydrate_session_llm_state(session_id).await?;
            self.cache_hydrated_session_llm_state(session_id, &hydrated)
                .await?;
        }
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::RequestSwitchTurn {
                    session_id: session_id.clone(),
                    request: Box::new(request),
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::request_switch_turn",
            |result| match result {
                MeerkatMachineCommandResult::SwitchTurnControlResult(result) => Ok(result),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn committed_model_routing_handoffs_awaiting_decision(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<crate::meerkat_machine_types::CommittedModelRoutingHandoff>, RuntimeDriverError>
    {
        // No reconfigure host means this runtime has no durable session
        // surface at all: nothing can have committed a handoff, and nothing
        // could realize one. That is genuinely "nothing owed", not a failure —
        // and treating it as a failure tears down the runtime loop on every
        // lap for every host that never installs one.
        let Ok(host) = self.llm_reconfigure_host() else {
            return Ok(Vec::new());
        };
        let history = host
            .load_live_session_model_routing_control_history(session_id)
            .await?;
        Ok(history
            .awaiting_decision()
            .map(
                |record| crate::meerkat_machine_types::CommittedModelRoutingHandoff {
                    request_id: *record.request_id(),
                    originating_run_id: record.originating_run_id().clone(),
                    intent: record.intent().clone(),
                },
            )
            .collect())
    }

    async fn reconcile_and_list_committed_model_routing_handoffs(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<crate::meerkat_machine_types::CommittedModelRoutingHandoff>, RuntimeDriverError>
    {
        let Ok(host) = self.llm_reconfigure_host() else {
            return Ok(Vec::new());
        };
        let history = host
            .load_live_session_model_routing_control_history(session_id)
            .await?;
        // The overwhelmingly common answer is "nothing at all". Deriving both
        // facts from this one already-loaded log keeps that case to a single
        // read per lap.
        let settled: Vec<_> = history.settled_terminals().cloned().collect();
        if !settled.is_empty() {
            self.reconcile_committed_model_routing_terminals_inner(session_id, &settled)
                .await
                .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
        }
        Ok(history
            .awaiting_decision()
            .map(
                |record| crate::meerkat_machine_types::CommittedModelRoutingHandoff {
                    request_id: *record.request_id(),
                    originating_run_id: record.originating_run_id().clone(),
                    intent: record.intent().clone(),
                },
            )
            .collect())
    }

    async fn reconcile_committed_model_routing_terminals(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        let Ok(host) = self.llm_reconfigure_host() else {
            return Ok(());
        };
        let history = host
            .load_live_session_model_routing_control_history(session_id)
            .await?;
        let settled: Vec<_> = history.settled_terminals().cloned().collect();
        if settled.is_empty() {
            return Ok(());
        }
        self.reconcile_committed_model_routing_terminals_inner(session_id, &settled)
            .await
            .map_err(|error| RuntimeDriverError::Internal(error.to_string()))
    }

    async fn realize_committed_model_routing_handoff_under_turn_finalization_boundary(
        &self,
        session_id: &SessionId,
        handoff: crate::meerkat_machine_types::CommittedModelRoutingHandoff,
    ) -> Result<crate::meerkat_machine_types::ModelRoutingHandoffRealization, RuntimeDriverError>
    {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::RealizeCommittedModelRoutingHandoff {
                    session_id: session_id.clone(),
                    handoff: Box::new(handoff),
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::realize_committed_model_routing_handoff_under_turn_finalization_boundary",
            |result| match result {
                MeerkatMachineCommandResult::ModelRoutingHandoffRealization(realization) => {
                    Ok(*realization)
                }
                other => Err(Box::new(other)),
            },
        )
    }

    async fn admit_model_routing_assistant_turn(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::AdmitModelRoutingAssistantTurn {
                    session_id: session_id.clone(),
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::admit_model_routing_assistant_turn",
            |result| match result {
                MeerkatMachineCommandResult::Unit => Ok(()),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn begin_image_operation(
        &self,
        session_id: &SessionId,
        request: crate::meerkat_machine_types::ImageOperationRoutingRequest,
    ) -> Result<crate::meerkat_machine_types::ImageOperationRoutingResult, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::BeginImageOperation {
                    session_id: session_id.clone(),
                    request: Box::new(request),
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::begin_image_operation",
            |result| match result {
                MeerkatMachineCommandResult::ImageOperationRoutingResult(result) => Ok(result),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn deny_image_operation_plan(
        &self,
        session_id: &SessionId,
        operation_id: meerkat_core::image_generation::ImageOperationId,
        reason: meerkat_core::image_generation::ImageOperationDenialReason,
    ) -> Result<meerkat_core::image_generation::ImageOperationPhase, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::DenyImageOperationPlan {
                    session_id: session_id.clone(),
                    operation_id,
                    reason,
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::deny_image_operation_plan",
            |result| match result {
                MeerkatMachineCommandResult::ImageOperationPhase(phase) => Ok(phase),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn activate_image_operation_override(
        &self,
        session_id: &SessionId,
        operation_id: meerkat_core::image_generation::ImageOperationId,
    ) -> Result<meerkat_core::image_generation::ImageOperationPhase, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::ActivateImageOperationOverride {
                    session_id: session_id.clone(),
                    operation_id,
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::activate_image_operation_override",
            |result| match result {
                MeerkatMachineCommandResult::ImageOperationPhase(phase) => Ok(phase),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn complete_image_operation(
        &self,
        session_id: &SessionId,
        operation_id: meerkat_core::image_generation::ImageOperationId,
        terminal: meerkat_core::image_generation::ImageOperationTerminalClass,
    ) -> Result<meerkat_core::image_generation::ImageOperationPhase, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::CompleteImageOperation {
                    session_id: session_id.clone(),
                    operation_id,
                    terminal,
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::complete_image_operation",
            |result| match result {
                MeerkatMachineCommandResult::ImageOperationPhase(phase) => Ok(phase),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn classify_image_operation_terminal(
        &self,
        session_id: &SessionId,
        operation_id: meerkat_core::image_generation::ImageOperationId,
        observation: meerkat_core::image_generation::ImageProviderTerminalObservation,
        provider_text: meerkat_core::image_generation::ProviderTextDisposition,
    ) -> Result<meerkat_core::image_generation::ImageOperationTerminalClass, RuntimeDriverError>
    {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::ClassifyImageOperationTerminal {
                    session_id: session_id.clone(),
                    operation_id,
                    observation,
                    provider_text,
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::classify_image_operation_terminal",
            |result| match result {
                MeerkatMachineCommandResult::ImageOperationTerminalClass(terminal) => Ok(terminal),
                other => Err(Box::new(other)),
            },
        )
    }

    async fn restore_image_operation_override(
        &self,
        session_id: &SessionId,
        operation_id: meerkat_core::image_generation::ImageOperationId,
    ) -> Result<meerkat_core::image_generation::ImageOperationPhase, RuntimeDriverError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::RestoreImageOperationOverride {
                    session_id: session_id.clone(),
                    operation_id,
                },
            )
            .await;
        MeerkatMachine::driver_command_answer(
            result,
            "SessionServiceRuntimeExt::restore_image_operation_override",
            |result| match result {
                MeerkatMachineCommandResult::ImageOperationPhase(phase) => Ok(phase),
                other => Err(Box::new(other)),
            },
        )
    }
}

// ---------------------------------------------------------------------------
// RuntimeControlPlane implementation
// ---------------------------------------------------------------------------

impl MeerkatMachine {
    pub(crate) fn logical_runtime_id(session_id: &SessionId) -> LogicalRuntimeId {
        LogicalRuntimeId::for_session(session_id)
    }

    /// Install or join the process-owned convergence task for one exact
    /// driver incarnation. The returned start permit must be fired only after
    /// the caller has released M and every registration/member lease.
    pub(super) fn prepare_runless_terminal_publication_dispatch(
        &self,
        driver: &SharedDriver,
        completions: &SharedCompletionRegistry,
        mutation_gate: &SessionMutationGate,
        publication_handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
    ) -> Result<
        (
            crate::tokio::sync::watch::Receiver<Option<Result<(), RuntimeDriverError>>>,
            Option<crate::tokio::sync::oneshot::Sender<()>>,
        ),
        RuntimeDriverError,
    > {
        let driver_key = Arc::as_ptr(driver) as usize;
        let mut pending = self
            .pending_runless_terminal_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = pending.get_mut(&driver_key) {
            if !Arc::ptr_eq(&existing.driver, driver) {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: "runless terminal publication driver identity was reused while its prior dispatch remained pending"
                        .to_string(),
                });
            }
            if !existing.mutation_gate.same_gate(mutation_gate) {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: "runless terminal publication driver changed its mutation gate while a prior dispatch remained pending"
                        .to_string(),
                });
            }
            existing.requested_generation = existing
                .requested_generation
                .checked_add(1)
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "runless terminal publication request generation overflow".to_string(),
                    )
                })?;
            return Ok((existing.result_rx.clone(), None));
        }

        let cleanup_spawner = MachineCleanupTaskSpawner::acquire()?;
        let dispatch_id = uuid::Uuid::new_v4();
        let (result_tx, result_rx) = crate::tokio::sync::watch::channel(None);
        let (start_tx, start_rx) = crate::tokio::sync::oneshot::channel();
        pending.insert(
            driver_key,
            PendingRunlessTerminalPublicationDispatch {
                dispatch_id,
                driver: driver.clone(),
                mutation_gate: mutation_gate.clone(),
                requested_generation: 1,
                result_rx: result_rx.clone(),
            },
        );
        drop(pending);

        let machine = self.clone();
        let driver = driver.clone();
        let completions = completions.clone();
        let mutation_gate = mutation_gate.clone();
        cleanup_spawner.spawn(async move {
            let result = if start_rx.await.is_err() {
                Err(RuntimeDriverError::Internal(
                    "runless terminal publication dispatch lost its post-M start permit"
                        .to_string(),
                ))
            } else {
                loop {
                    let requested_generation = {
                        let pending = machine
                            .pending_runless_terminal_publications
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let Some(pending) = pending
                            .get(&driver_key)
                            .filter(|pending| pending.dispatch_id == dispatch_id)
                        else {
                            break Err(RuntimeDriverError::StaleAuthority {
                                reason: "runless terminal publication dispatch lost its exact process slot"
                                    .to_string(),
                            });
                        };
                        pending.requested_generation
                    };
                    let convergence = std::panic::AssertUnwindSafe(
                        crate::control_plane::converge_known_committed_runless_runtime_terminations_before(
                            &driver,
                            Some(&completions),
                            Some(publication_handle.as_ref()),
                            None,
                        ),
                    )
                    .catch_unwind()
                    .await;
                    let convergence = match convergence {
                        Ok(result) => result,
                        Err(payload) => Err(RuntimeDriverError::Internal(format!(
                            "runless terminal publication callback panicked: {}",
                            meerkat_core::panic_payload::panic_payload_detail(payload.as_ref())
                        ))),
                    };
                    if let Err(error) = convergence {
                        break Err(error);
                    }

                    // Every exact outbox commit for this driver holds this M.
                    // Reacquiring it closes the only gap between the durable
                    // scan and process-slot removal. A caller that committed a
                    // later carrier must first increment requested_generation,
                    // forcing this task to scan again before acknowledging it.
                    // A session that degrades while another holder keeps M
                    // ends the dispatch typed instead of waiting for it. The
                    // task holds the gate, not the session id, so this live
                    // waiter is deliberately not reported to the test wait
                    // observer.
                    let gate_guard = match mutation_gate.lock_live().await {
                        Ok(guard) => guard,
                        Err(required) => break Err(degraded_gate_wait_refusal(required)),
                    };
                    let mut pending = machine
                        .pending_runless_terminal_publications
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    match pending.get(&driver_key) {
                        Some(current)
                            if current.dispatch_id == dispatch_id
                                && current.requested_generation == requested_generation =>
                        {
                            pending.remove(&driver_key);
                            result_tx.send_replace(Some(Ok(())));
                            drop(pending);
                            drop(gate_guard);
                            return;
                        }
                        Some(current) if current.dispatch_id == dispatch_id => {
                            drop(pending);
                            drop(gate_guard);
                        }
                        _ => {
                            drop(pending);
                            drop(gate_guard);
                            break Err(RuntimeDriverError::StaleAuthority {
                                reason: "runless terminal publication dispatch lost its exact process slot during final reconciliation"
                                    .to_string(),
                            });
                        }
                    }
                }
            };

            // Without M once the session degrades while another holder keeps
            // it: a carrier that holder commits later finds no slot and starts
            // a dispatch of its own, which scans again. Not reported to the
            // test wait observer, like the dispatch's wait above.
            let gate_guard = mutation_gate.lock_live().await.ok();
            let mut pending = machine
                .pending_runless_terminal_publications
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if pending
                .get(&driver_key)
                .is_some_and(|pending| pending.dispatch_id == dispatch_id)
            {
                pending.remove(&driver_key);
            }
            result_tx.send_replace(Some(result));
            drop(pending);
            drop(gate_guard);
        });
        Ok((result_rx, Some(start_tx)))
    }

    pub(super) fn existing_runless_terminal_publication_dispatch(
        &self,
        driver: &SharedDriver,
    ) -> Option<crate::tokio::sync::watch::Receiver<Option<Result<(), RuntimeDriverError>>>> {
        let driver_key = Arc::as_ptr(driver) as usize;
        self.pending_runless_terminal_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&driver_key)
            .filter(|pending| Arc::ptr_eq(&pending.driver, driver))
            .map(|pending| pending.result_rx.clone())
    }

    pub(super) fn runless_terminal_publication_dispatch_pending(
        &self,
        driver: &SharedDriver,
    ) -> bool {
        self.existing_runless_terminal_publication_dispatch(driver)
            .is_some()
    }

    pub(super) async fn await_runless_terminal_publication_dispatch(
        &self,
        runtime_id: &LogicalRuntimeId,
        mut result_rx: crate::tokio::sync::watch::Receiver<Option<Result<(), RuntimeDriverError>>>,
        deadline: Option<meerkat_core::time_compat::Instant>,
    ) -> Result<(), RuntimeDriverError> {
        loop {
            if let Some(result) = result_rx.borrow().clone() {
                return result;
            }
            let changed = match deadline {
                Some(deadline) => {
                    let remaining = deadline
                        .saturating_duration_since(meerkat_core::time_compat::Instant::now());
                    if remaining.is_zero() {
                        return Err(RuntimeDriverError::RuntimeTerminalPublicationInProgress {
                            runtime_id: runtime_id.clone(),
                        });
                    }
                    match crate::tokio::time::timeout(remaining, result_rx.changed()).await {
                        Ok(changed) => changed,
                        Err(_) => {
                            return Err(RuntimeDriverError::RuntimeTerminalPublicationInProgress {
                                runtime_id: runtime_id.clone(),
                            });
                        }
                    }
                }
                None => result_rx.changed().await,
            };
            if changed.is_err() {
                return Err(RuntimeDriverError::Internal(
                    "process-owned runless terminal publication ended without a result".to_string(),
                ));
            }
        }
    }

    pub(super) fn post_admission_signal_from_effects(
        effects: &[crate::meerkat_machine::dsl::MeerkatMachineEffect],
    ) -> crate::driver::ephemeral::PostAdmissionSignal {
        effects
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::PostAdmissionSignal {
                    signal,
                } => Some(match signal {
                    crate::meerkat_machine::dsl::PostAdmissionSignalKind::WakeLoop => {
                        crate::driver::ephemeral::PostAdmissionSignal::WakeLoop
                    }
                    crate::meerkat_machine::dsl::PostAdmissionSignalKind::InterruptYielding => {
                        crate::driver::ephemeral::PostAdmissionSignal::InterruptYielding
                    }
                    crate::meerkat_machine::dsl::PostAdmissionSignalKind::RequestImmediateProcessing => {
                        crate::driver::ephemeral::PostAdmissionSignal::RequestImmediateProcessing
                    }
                }),
                _ => None,
            })
            .unwrap_or(crate::driver::ephemeral::PostAdmissionSignal::None)
    }

    pub(super) fn driver_error_from_command_error(
        err: MeerkatMachineCommandError,
    ) -> RuntimeDriverError {
        match err {
            MeerkatMachineCommandError::Driver(err) => err,
            MeerkatMachineCommandError::Control(err) => {
                Self::driver_error_from_control_plane_error(err)
            }
        }
    }

    /// The handling of an input-row command's result for the trait method
    /// `method` (`InputState`, `InputStateByIdempotencyKey` or
    /// `DurableInputStateByIdempotencyKey`), built in its own frame by the
    /// trait method that awaits the command: at opt-level 0 every move of
    /// the result and of its input row through `?`, the match and the row
    /// release reserved a slot of the row's full size in that poll frame,
    /// which sits beneath the whole command dispatch.
    async fn input_state_command_result(
        &self,
        session_id: &SessionId,
        method: &str,
        result: Result<MeerkatMachineCommandResult, MeerkatMachineCommandError>,
    ) -> Result<Option<StoredInputState>, RuntimeDriverError> {
        match result.map_err(Self::driver_error_from_command_error)? {
            // A public row read releases its result payload only to a reader
            // the input's scoped destination permits; lifecycle facts stay.
            MeerkatMachineCommandResult::InputState(state) => {
                Ok(self.release_public_row(session_id, state).await)
            }
            other => Err(RuntimeDriverError::Internal(format!(
                "unexpected MeerkatMachineCommandResult for {method}: {other:?}"
            ))),
        }
    }

    /// The answer of the `SessionServiceRuntimeExt` method `method` from its
    /// machine command's `result`: the command's error, `answer`'s value for
    /// the expected result, or an internal error naming any other result
    /// (which `answer` hands back boxed).
    /// A plain function the trait method calls after its one await: at
    /// opt-level 0 every move of the result through `?` and the match
    /// reserved a slot of the result's full size in the trait method's poll
    /// frame, which sits beneath the whole command dispatch.
    fn driver_command_answer<T>(
        result: Result<MeerkatMachineCommandResult, MeerkatMachineCommandError>,
        method: &str,
        answer: impl FnOnce(MeerkatMachineCommandResult) -> Result<T, Box<MeerkatMachineCommandResult>>,
    ) -> Result<T, RuntimeDriverError> {
        answer(result.map_err(Self::driver_error_from_command_error)?).map_err(|other| {
            RuntimeDriverError::Internal(format!(
                "unexpected MeerkatMachineCommandResult for {method}: {other:?}"
            ))
        })
    }

    /// [`Self::driver_command_answer`] for the `RuntimeControlPlane` method
    /// `method`.
    fn control_command_answer<T>(
        result: Result<MeerkatMachineCommandResult, MeerkatMachineCommandError>,
        method: &str,
        answer: impl FnOnce(MeerkatMachineCommandResult) -> Result<T, Box<MeerkatMachineCommandResult>>,
    ) -> Result<T, RuntimeControlPlaneError> {
        answer(result.map_err(Self::control_plane_error_from_command_error)?).map_err(|other| {
            RuntimeControlPlaneError::Internal(format!(
                "unexpected MeerkatMachineCommandResult for {method}: {other:?}"
            ))
        })
    }

    pub(super) fn control_plane_error_from_command_error(
        err: MeerkatMachineCommandError,
    ) -> RuntimeControlPlaneError {
        match err {
            MeerkatMachineCommandError::Control(err) => err,
            MeerkatMachineCommandError::Driver(err) => {
                Self::control_plane_error_from_driver_error(err)
            }
        }
    }

    pub(super) fn control_plane_error_from_driver_error(
        err: RuntimeDriverError,
    ) -> RuntimeControlPlaneError {
        match err {
            RuntimeDriverError::InputRefused { refusal } => {
                RuntimeControlPlaneError::InputRefused { refusal }
            }
            RuntimeDriverError::ControllerReadinessUnavailable { reason } => {
                RuntimeControlPlaneError::ControllerReadinessUnavailable { reason }
            }
            RuntimeDriverError::ConsentOwnerLossUnsettled { session_id } => {
                RuntimeControlPlaneError::ConsentOwnerLossUnsettled { session_id }
            }
            error => RuntimeControlPlaneError::Internal(error.to_string()),
        }
    }

    pub(super) fn driver_error_from_control_plane_error(
        err: RuntimeControlPlaneError,
    ) -> RuntimeDriverError {
        match err {
            RuntimeControlPlaneError::InputRefused { refusal } => {
                RuntimeDriverError::InputRefused { refusal }
            }
            RuntimeControlPlaneError::ControllerReadinessUnavailable { reason } => {
                RuntimeDriverError::ControllerReadinessUnavailable { reason }
            }
            RuntimeControlPlaneError::NotFound(runtime_id) => {
                RuntimeDriverError::NotFound { runtime_id }
            }
            RuntimeControlPlaneError::InvalidState { state } => {
                RuntimeDriverError::NotReady { state }
            }
            RuntimeControlPlaneError::RetirementInProgress { runtime_id, .. } => {
                RuntimeDriverError::RuntimeTerminalPublicationInProgress { runtime_id }
            }
            RuntimeControlPlaneError::ConsentOwnerLossUnsettled { session_id } => {
                RuntimeDriverError::ConsentOwnerLossUnsettled { session_id }
            }
            RuntimeControlPlaneError::StoreError(message)
            | RuntimeControlPlaneError::Internal(message) => RuntimeDriverError::Internal(message),
        }
    }

    /// Resolve a LogicalRuntimeId to a registered SessionId for internal lookup.
    pub(super) async fn resolve_session_id(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<SessionId, RuntimeControlPlaneError> {
        let sessions = self.sessions.read().await;
        sessions
            .iter()
            .find_map(|(session_id, entry)| {
                (&entry.runtime_id == runtime_id).then(|| session_id.clone())
            })
            .ok_or_else(|| RuntimeControlPlaneError::NotFound(runtime_id.clone()))
    }

    pub(crate) async fn existing_session_runtime_state(
        &self,
        session_id: &SessionId,
    ) -> Option<RuntimeState> {
        let sessions = self.sessions.read().await;
        let entry = sessions.get(session_id)?;
        // DSL remains the transition authority for live, non-terminal states.
        // Persistent drivers use the published control projection as the
        // visibility barrier when DSL has crossed a run-return or terminal
        // lifecycle boundary before the durable commit has published it.
        let control = entry.control_snapshot();
        let authority = entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dsl_phase = dsl_authority::runtime_phase_from_authority(&authority);
        let dsl_pre_run_phase = dsl_authority::pre_run_phase_from_authority(&authority);
        // The visible-phase arbitration verdict is machine-owned: mirror the
        // generated `selected_raw_phase` (the chosen phase without the
        // visibility rewrite). The classifier is total over the pure
        // observations, so a failure is structurally unreachable; if it ever
        // arises we fail closed to the most-terminal phase rather than re-derive
        // a disposition in the shell.
        match crate::meerkat_machine::resolve_visible_runtime_phase(
            dsl_phase,
            dsl_pre_run_phase,
            control.phase,
            control.pre_run_phase,
            self.has_runtime_persistence(),
        ) {
            Ok(plan) => Some(plan.selected_raw_phase),
            Err(reason) => {
                tracing::error!(%session_id, %reason, "MeerkatMachine visible runtime phase resolution failed; failing closed to Destroyed");
                Some(RuntimeState::Destroyed)
            }
        }
    }

    pub(super) async fn existing_session_visible_runtime_state(
        &self,
        session_id: &SessionId,
    ) -> Option<RuntimeState> {
        let sessions = self.sessions.read().await;
        let entry = sessions.get(session_id)?;
        let control = entry.control_snapshot();
        let authority = entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dsl_phase = dsl_authority::runtime_phase_from_authority(&authority);
        let dsl_pre_run_phase = dsl_authority::pre_run_phase_from_authority(&authority);
        // Mirror the machine-owned `visible_phase` verdict (the externally-
        // visible phase after the Running+pre_run(Retired)->Retired rewrite).
        // The classifier is total; a failure is structurally unreachable and
        // fails closed to the most-terminal phase rather than re-deriving in the
        // shell.
        match crate::meerkat_machine::resolve_visible_runtime_phase(
            dsl_phase,
            dsl_pre_run_phase,
            control.phase,
            control.pre_run_phase,
            self.has_runtime_persistence(),
        ) {
            Ok(plan) => Some(plan.visible_phase),
            Err(reason) => {
                tracing::error!(%session_id, %reason, "MeerkatMachine visible runtime phase resolution failed; failing closed to Destroyed");
                Some(RuntimeState::Destroyed)
            }
        }
    }

    /// Look up the session entry for a runtime ID, returning a control-plane error
    /// if not found.
    pub(super) async fn lookup_entry(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<
        (
            SessionId,
            SharedDriver,
            SharedCompletionRegistry,
            Option<mpsc::Sender<()>>,
        ),
        RuntimeControlPlaneError,
    > {
        let sessions = self.sessions.read().await;
        let (session_id, entry) = sessions
            .iter()
            .find(|(_, entry)| &entry.runtime_id == runtime_id)
            .ok_or_else(|| RuntimeControlPlaneError::NotFound(runtime_id.clone()))?;
        Ok((
            session_id.clone(),
            entry.driver.clone(),
            entry.completions.clone(),
            entry.wake_sender(),
        ))
    }

    /// Re-capture every archive/retire handle only after the exact current
    /// session mutation gate is held. A pending executor attachment can become
    /// attached while a lifecycle command waits for M; in particular, its wake
    /// sender must not remain the pre-M `None` snapshot.
    async fn capture_archive_lease_entry_under_mutation_guard(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_id: &SessionId,
        expected_driver: &SharedDriver,
        _mutation_guard: &crate::tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<
        (
            SharedDriver,
            SharedCompletionRegistry,
            Option<mpsc::Sender<()>>,
            Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>>,
            bool,
            bool,
        ),
        RuntimeControlPlaneError,
    > {
        let sessions = self.sessions.read().await;
        let entry = sessions.get(session_id).ok_or_else(|| {
            RuntimeControlPlaneError::Internal(format!(
                "runtime {runtime_id} disappeared while its archive/retire mutation gate was held"
            ))
        })?;
        if &entry.runtime_id != runtime_id || !Arc::ptr_eq(&entry.driver, expected_driver) {
            return Err(RuntimeControlPlaneError::Internal(format!(
                "runtime {runtime_id} changed authority while its archive/retire mutation gate was held"
            )));
        }
        Ok((
            Arc::clone(&entry.driver),
            Arc::clone(&entry.completions),
            entry.wake_sender(),
            entry.publication_handle(),
            matches!(
                entry.mechanical_registration,
                Some(super::MechanicalRegistration::Archive { .. })
            ),
            matches!(
                entry.mechanical_registration,
                Some(super::MechanicalRegistration::Archive {
                    from_quiescent: true
                })
            ),
        ))
    }

    /// Fail a lifecycle operation before it attempts the live/mutation gates
    /// when this session is already inside exact unregister convergence.
    ///
    /// Callers own the stable registration transaction. A recovered Draining
    /// retry anchor may have no process-local coordinator after restart; in
    /// that case transfer retry to the process-lifetime cleanup executor and
    /// still return immediately. Archive owns the outer turn-finalization
    /// boundary here, so waiting for unregister would invert that boundary
    /// with the unregister worker's post-stop callback.
    async fn reject_unregister_overlap_under_registration_transaction(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeControlPlaneError> {
        let (blocked, coordinator_present, pending_finalization, runtime_state) = {
            let sessions = self.sessions.read().await;
            let entry = sessions.get(session_id).ok_or_else(|| {
                RuntimeControlPlaneError::NotFound(LogicalRuntimeId::for_session(session_id))
            })?;
            let registration_phase = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .registration_phase;
            let coordinator_present = entry.unregister_coordinator.is_some();
            let pending_finalization = entry.pending_unregister_finalization.is_some();
            (
                coordinator_present
                    || pending_finalization
                    || registration_phase
                        == crate::meerkat_machine::dsl::RegistrationPhase::Draining,
                coordinator_present,
                pending_finalization,
                entry.control_snapshot().phase,
            )
        };
        if !blocked {
            return Ok(());
        }
        if !coordinator_present && !pending_finalization {
            let cleanup_spawner = super::MachineCleanupTaskSpawner::acquire()
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
            let machine = self.clone();
            let retry_session_id = session_id.clone();
            drop(cleanup_spawner.spawn(async move {
                // Detached, so join the teardown until terminal: the plain
                // unregister's caller grace would log a saga that is still
                // completing as a failed retry.
                if let Err(error) = machine
                    .unregister_current_session_registration_until_terminal(&retry_session_id)
                    .await
                {
                    tracing::warn!(
                        session_id = %retry_session_id,
                        %error,
                        "cold unregister retry started by lifecycle overlap failed"
                    );
                }
            }));
        }
        if pending_finalization {
            return Err(RuntimeControlPlaneError::Internal(
                RuntimeDriverError::UnregisterFinalizationOutcomeUnknown {
                    reason: format!(
                        "session {session_id} retains an ambiguous unregister finalization; retry unregister before applying any other lifecycle mutation"
                    ),
                }
                .to_string(),
            ));
        }
        Err(RuntimeControlPlaneError::InvalidState {
            state: runtime_state,
        })
    }

    /// Acquire the current session mutation authority for an archive before
    /// the session layer takes its recovery/checkpointer gates.
    pub async fn prepare_session_archive_lease(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<super::MachineSessionArchiveLease>, RuntimeControlPlaneError> {
        self.prepare_session_archive_lease_owned(session_id).await
    }

    /// Process-owned archive preparation bounded only at the caller's
    /// acknowledgement edge. Injected RuntimeStore reads and recovery cannot
    /// be cancelled by deadline expiry, and no M is acquired by the caller
    /// while that arbitrary storage future remains pending.
    pub async fn prepare_session_archive_lease_before(
        &self,
        session_id: &SessionId,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<Option<super::MachineSessionArchiveLease>, RuntimeControlPlaneError> {
        let runtime_id = LogicalRuntimeId::for_session(session_id);
        loop {
            if deadline <= meerkat_core::time_compat::Instant::now() {
                return Err(RuntimeControlPlaneError::RetirementInProgress {
                    runtime_id,
                    stage: "archive_lease_preparation".to_string(),
                });
            }
            let existing = self
                .pending_session_archive_lease_preparations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(session_id)
                .map(|pending| pending.completion_rx.clone());
            if let Some(mut completion_rx) = existing {
                let remaining = deadline
                    .checked_duration_since(meerkat_core::time_compat::Instant::now())
                    .ok_or_else(|| RuntimeControlPlaneError::RetirementInProgress {
                        runtime_id: runtime_id.clone(),
                        stage: "archive_lease_preparation".to_string(),
                    })?;
                let completion = crate::tokio::time::timeout(remaining, async {
                    loop {
                        if let Some(result) = completion_rx.borrow().clone() {
                            break result;
                        }
                        completion_rx.changed().await.map_err(|error| {
                            format!("archive lease preparation leader dropped completion: {error}")
                        })?;
                    }
                })
                .await
                .map_err(|_| RuntimeControlPlaneError::RetirementInProgress {
                    runtime_id: runtime_id.clone(),
                    stage: "archive_lease_preparation".to_string(),
                })?
                .map_err(RuntimeControlPlaneError::Internal);
                completion?;
                // The leader's unique lease went to its live caller or was
                // safely dropped after caller timeout. Reissue only after the
                // exact slot has completed and been removed; repeated retries
                // never accumulate behind its registration transaction.
                continue;
            }

            let cleanup_spawner = MachineCleanupTaskSpawner::acquire()
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
            let preparation_id = uuid::Uuid::new_v4();
            let (completion_tx, completion_rx) = crate::tokio::sync::watch::channel(None);
            let (result_tx, mut result_rx) = crate::tokio::sync::oneshot::channel();
            {
                let mut pending = self
                    .pending_session_archive_lease_preparations
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if pending.contains_key(session_id) {
                    continue;
                }
                pending.insert(
                    session_id.clone(),
                    super::PendingSessionArchiveLeasePreparation {
                        preparation_id,
                        completion_rx,
                    },
                );
            }
            let machine = self.clone();
            let owned_session_id = session_id.clone();
            cleanup_spawner.spawn(async move {
                let result = std::panic::AssertUnwindSafe(
                    machine.prepare_session_archive_lease_owned(&owned_session_id),
                )
                .catch_unwind()
                .await
                .unwrap_or_else(|payload| {
                    Err(RuntimeControlPlaneError::Internal(format!(
                        "archive lease preparation panicked: {}",
                        meerkat_core::panic_payload::panic_payload_detail(payload.as_ref())
                    )))
                });
                completion_tx.send_replace(Some(
                    result
                        .as_ref()
                        .map(|_| ())
                        .map_err(std::string::ToString::to_string),
                ));
                {
                    let mut pending = machine
                        .pending_session_archive_lease_preparations
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if pending
                        .get(&owned_session_id)
                        .is_some_and(|pending| pending.preparation_id == preparation_id)
                    {
                        pending.remove(&owned_session_id);
                    }
                }
                // A timed-out caller loses only its acknowledgement. Dropping
                // the undelivered completed lease releases in-process guards;
                // durable runtime/outbox authority remains canonical.
                let _ = result_tx.send(result);
            });
            let remaining = deadline
                .checked_duration_since(meerkat_core::time_compat::Instant::now())
                .ok_or_else(|| RuntimeControlPlaneError::RetirementInProgress {
                    runtime_id: runtime_id.clone(),
                    stage: "archive_lease_preparation".to_string(),
                })?;
            return match crate::tokio::time::timeout(remaining, &mut result_rx).await {
                Ok(Ok(result)) => result,
                Ok(Err(error)) => Err(RuntimeControlPlaneError::Internal(format!(
                    "archive lease preparation task ended without an outcome: {error}"
                ))),
                Err(_) => Err(RuntimeControlPlaneError::RetirementInProgress {
                    runtime_id,
                    stage: "archive_lease_preparation".to_string(),
                }),
            };
        }
    }

    async fn prepare_session_archive_lease_owned(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<super::MachineSessionArchiveLease>, RuntimeControlPlaneError> {
        let runtime_id = LogicalRuntimeId::for_session(session_id);
        // Durable observation and recovery invoke the injected RuntimeStore,
        // so they must complete before T is acquired. The exact preparation
        // single-flight is already published for this session. After recovery
        // we acquire T, recheck the map, and either publish this exact candidate
        // or discard it in favor of the concurrent registration that won T.
        // No arbitrary store callback can therefore retain T indefinitely.
        let (registration_transaction_guard, entry_parts) = loop {
            let prepared_registration = match self.lookup_entry(&runtime_id).await {
                Ok(_) => None,
                Err(RuntimeControlPlaneError::NotFound(_)) => {
                    // A process restart can leave unfinished runtime realization
                    // without a live session entry. Runtime lifecycle residue
                    // requires recovery so archive can finish process cleanup. A
                    // store-issued session-boundary authority independently
                    // requires recovery so archive can establish the singular
                    // Retired lifecycle terminal even when the old process left a
                    // clean Idle row. This is a bounded authority-row read, never
                    // a Session body parse.
                    let Some(store) = self.store.as_ref() else {
                        return Ok(None);
                    };
                    let durable_lifecycle =
                        crate::store::load_machine_lifecycle(store.as_ref(), &runtime_id)
                            .await
                            .map_err(|error| {
                                RuntimeControlPlaneError::Internal(error.to_string())
                            })?;
                    let lifecycle_requires_archive = durable_lifecycle.as_ref().is_some_and(
                        super::session_management::machine_lifecycle_has_runtime_archive_residue,
                    );
                    let lifecycle_is_quiescent =
                        durable_lifecycle.as_ref().is_some_and(|lifecycle| {
                            matches!(
                                lifecycle.runtime_state(),
                                RuntimeState::Retired | RuntimeState::Destroyed
                            )
                        });
                    // Retired does not prove terminal publication converged. The
                    // durable outbox is committed before arbitrary publisher IO,
                    // and the caller may time out after archive releases its
                    // recovered registration. The store-owned pending-owner index
                    // is the canonical cold retry authority in that state.
                    let pending_terminal_authority = if lifecycle_is_quiescent {
                        !store
                            .load_pending_terminal_owner_ids_page(&runtime_id, None, 1)
                            .await
                            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?
                            .is_empty()
                    } else {
                        false
                    };
                    let durable_session_authority = if lifecycle_is_quiescent {
                        None
                    } else {
                        match store.session_persistence_profile() {
                            RuntimeSessionPersistenceProfile::WholeBlobV1 => store
                                .load_whole_blob_store_authority(&runtime_id)
                                .await
                                .map(|authority| authority.map(RuntimeSessionAuthority::WholeBlob))
                                .map_err(|error| {
                                    RuntimeControlPlaneError::Internal(error.to_string())
                                })?,
                            RuntimeSessionPersistenceProfile::HeadCanonicalV1 => store
                                .load_session_boundary_authority(&runtime_id)
                                .await
                                .map_err(|error| {
                                    RuntimeControlPlaneError::Internal(error.to_string())
                                })?,
                        }
                    };
                    if let Some(authority) = durable_session_authority.as_ref()
                        && (authority.session_id() != session_id
                            || authority.profile() != store.session_persistence_profile())
                    {
                        return Err(RuntimeControlPlaneError::Internal(format!(
                            "runtime {runtime_id} returned mismatched session-boundary authority while archiving {session_id}"
                        )));
                    }
                    if !lifecycle_requires_archive
                        && durable_session_authority.is_none()
                        && !pending_terminal_authority
                    {
                        return Ok(None);
                    }
                    // Archive recovery must preserve the durable lifecycle
                    // authority exactly long enough to drain terminal outboxes
                    // and/or install the Retired terminal for the committed
                    // session body. The public RegisterSession command
                    // intentionally revives Stopped to Idle and clears that epoch
                    // tuple; doing so here would destroy the witness required for
                    // exact outbox adoption. Recover the entry mechanically,
                    // without applying the user-facing revival transition.
                    Some(
                        self.prepare_archive_session_registration(
                            session_id.clone(),
                            lifecycle_is_quiescent,
                            None,
                        )
                        .await
                        .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?,
                    )
                }
                Err(error) => return Err(error),
            };

            let registration_transaction_guard =
                self.lock_session_registration_transaction(session_id).await;
            match self.lookup_entry(&runtime_id).await {
                Ok(parts) => break (registration_transaction_guard, parts),
                Err(RuntimeControlPlaneError::NotFound(_)) => {
                    let Some(prepared_registration) = prepared_registration else {
                        // The optimistic live entry disappeared before T.
                        // Release T before any durable observation and retry.
                        drop(registration_transaction_guard);
                        continue;
                    };
                    self.commit_prepared_archive_session_registration_under_transaction(
                        prepared_registration,
                    )
                    .await
                    .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
                    let parts = self.lookup_entry(&runtime_id).await?;
                    break (registration_transaction_guard, parts);
                }
                Err(error) => return Err(error),
            }
        };
        let (resolved_session_id, driver, _, _) = entry_parts;
        if &resolved_session_id != session_id {
            return Err(RuntimeControlPlaneError::Internal(format!(
                "runtime {runtime_id} resolved to unexpected session {resolved_session_id} while archiving {session_id}"
            )));
        }
        self.reject_unregister_overlap_under_registration_transaction(&resolved_session_id)
            .await?;
        #[cfg(test)]
        self.run_control_command_after_logical_lookup_test_hook(
            ControlCommandLookupTestKind::Retire,
            &resolved_session_id,
        )
        .await;
        #[cfg(feature = "live")]
        let live_lifecycle_lease = Some(
            self.acquire_member_live_disposal_lease(&resolved_session_id)
                .await
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?,
        );
        #[cfg(not(feature = "live"))]
        let live_lifecycle_lease = None;
        let mutation_guard = self
            .lock_current_session_driver_gate(&resolved_session_id, &driver)
            .await
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        let (
            driver,
            completions,
            wake_tx,
            publication_handle,
            recovered_registration_for_archive,
            recovered_from_quiescent_archive,
        ) = self
            .capture_archive_lease_entry_under_mutation_guard(
                &runtime_id,
                &resolved_session_id,
                &driver,
                &mutation_guard,
            )
            .await?;
        Ok(Some(super::MachineSessionArchiveLease {
            session_id: resolved_session_id,
            runtime_id,
            driver,
            completions,
            wake_tx,
            publication_handle,
            recovered_registration_for_archive,
            recovered_from_quiescent_archive,
            _registration_transaction_guard: registration_transaction_guard,
            _live_lifecycle_lease: live_lifecycle_lease,
            _mutation_guard: mutation_guard,
        }))
    }

    /// Capture the exact runtime entry before a direct SessionService turn.
    /// The identity carries no lock; the session layer separately owns its
    /// stable turn-finalization boundary while the actor executes.
    pub async fn capture_service_turn_identity(
        &self,
        session_id: &SessionId,
    ) -> Result<super::MachineServiceTurnIdentity, RuntimeDriverError> {
        // Identity capture admits a fresh direct prompt. Its session turn
        // boundary stays held through execution, while M orders this one
        // decision against the edit. A captured turn keeps its terminal
        // commit lease even if the owner edits the build as it runs.
        let _held = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (driver, gate) = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(session_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            if !entry.generated_service_turn_binding_open(session_id) {
                return Err(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                });
            }
            (Arc::clone(&entry.driver), entry.mutation_gate.clone())
        };
        if gate.build_release_requires_replay_for(
            dsl::AdmissionInputKind::Prompt,
            dsl::AdmissionInputOriginKind::Operator,
            false,
            dsl::AdmissionContinuationKind::Ordinary,
        )? {
            return Err(RuntimeDriverError::BuildReleasePending {
                state: driver.lock().await.runtime_state(),
            });
        }
        Ok(super::MachineServiceTurnIdentity {
            session_id: session_id.clone(),
            driver,
        })
    }

    /// Acquire exact mutation authority for the terminal commit of a direct
    /// SessionService turn.
    ///
    /// Callers must not hold the session recovery gate while awaiting this
    /// lease. Once acquired, they may take recovery and commit/checkpoint in
    /// the global machine-mutation -> recovery order.
    pub async fn prepare_service_turn_commit_lease(
        &self,
        turn_identity: &super::MachineServiceTurnIdentity,
    ) -> Result<super::MachineServiceTurnCommitLease, RuntimeDriverError> {
        let session_id = &turn_identity.session_id;
        let driver = Arc::clone(&turn_identity.driver);
        let mutation_guard = self
            .lock_current_session_driver_gate(session_id, &driver)
            .await?;
        let registration_open = {
            let sessions = self.sessions.read().await;
            sessions.get(session_id).is_some_and(|entry| {
                Arc::ptr_eq(&entry.driver, &driver)
                    && entry.generated_service_turn_binding_open(session_id)
            })
        };
        if !registration_open {
            return Err(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            });
        }
        let run_id = driver.lock().await.current_run_id().ok_or_else(|| {
            RuntimeDriverError::Internal(
                "service-turn terminal commit lease requires a machine-owned current_run_id"
                    .to_string(),
            )
        })?;
        Ok(super::MachineServiceTurnCommitLease {
            session_id: session_id.clone(),
            run_id,
            driver,
            _mutation_guard: mutation_guard,
        })
    }

    /// Commit a direct service-turn terminal through an already-held exact
    /// mutation lease. The lease remains live so the caller can publish any
    /// profile-specific downstream projection while retaining the same authority
    /// interval.
    pub async fn commit_service_turn_terminal_receipt_with_lease(
        &self,
        lease: &mut super::MachineServiceTurnCommitLease,
        session: meerkat_core::lifecycle::core_executor::BoundSessionCommit,
    ) -> Result<Option<crate::store::PreparedRuntimeSessionCommitResult>, RuntimeDriverError> {
        // The session's operation registry and cursor projection, read with
        // the binding check: the registry whose machine holds which run's
        // requests carry job ends no completed run has taken.
        let completion_carry = {
            let sessions = self.sessions.read().await;
            sessions
                .get(&lease.session_id)
                .filter(|entry| {
                    Arc::ptr_eq(&entry.driver, &lease.driver)
                        && entry.generated_service_turn_binding_open(&lease.session_id)
                })
                .map(|entry| {
                    (
                        Arc::clone(&entry.ops_lifecycle),
                        Arc::clone(&entry.cursor_state),
                    )
                })
        };
        let Some((ops_lifecycle, cursor_state)) = completion_carry else {
            return Err(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            });
        };
        let (receipt_result, completed_run) = {
            let mut driver = lease.driver.lock().await;
            let completed_run =
                super::driver::service_turn_terminal_is_a_completed_run(&driver, &lease.run_id);
            (
                machine_commit_service_turn_terminal_receipt(&mut driver, session).await,
                completed_run,
            )
        };
        match receipt_result {
            Ok(result) => {
                // A direct service turn is committed here, not by the
                // runtime loop: when it commits as a completed run, the job
                // ends its boundaries placed in a request are taken now,
                // under the commit's lease, before another turn of the
                // session can start. A hard-failure terminal committed here
                // is a failed run and takes nothing. A refusal takes nothing
                // either: the ends are then told again, never lost.
                if completed_run
                    && let Err(error) = meerkat_core::ops_lifecycle::take_carried_completions(
                        ops_lifecycle.as_ref(),
                        &lease.run_id,
                        Some(cursor_state.as_ref()),
                    )
                    .await
                {
                    tracing::warn!(
                        session_id = %lease.session_id,
                        run_id = %lease.run_id,
                        %error,
                        "the job ends a completed service turn carried were not taken; the next run is told them again"
                    );
                }
                Ok(result)
            }
            Err(error) => Err(self
                .classify_session_driver_rejection(&lease.session_id, error)
                .await),
        }
    }

    /// Stop and suspend the run of a direct SessionService turn that a store
    /// fence gap met: the session store's writer stayed stopped through the
    /// run's whole dispatch wait (or a round commit's), no other writer was
    /// found, and the session task dropped the turn there, with no terminal
    /// and no closing write. The stop is recorded on the run
    /// (`StopCurrentRunForRun`) and the machine suspends it for the gap
    /// (`SuspendRunForStop` with the `FenceGap` cause), which keeps that stop:
    /// the run stops being current and is marked resumable, it never resumes,
    /// and the runtime loop, woken here, settles it as cancelled once the
    /// store's fence is restored. Until then no direct run starts beside it.
    /// Nothing is written: a write would meet the gap.
    ///
    /// `false`, with the stop possibly recorded, when the machine refuses
    /// the suspension: a registration that drains for its unregister
    /// suspends only for its stop, and a run with a published live-boundary
    /// join, or one that is no longer current, is not suspended.
    pub async fn stop_and_suspend_service_turn_for_fence_gap(
        &self,
        turn_identity: &super::MachineServiceTurnIdentity,
        run_id: &RunId,
    ) -> Result<bool, RuntimeDriverError> {
        let session_id = &turn_identity.session_id;
        let driver = Arc::clone(&turn_identity.driver);
        let _mutation_guard = self
            .lock_current_session_driver_gate(session_id, &driver)
            .await?;
        let wake_tx = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id).filter(|entry| {
                Arc::ptr_eq(&entry.driver, &driver)
                    && entry.generated_service_turn_binding_open(session_id)
            }) else {
                return Err(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                });
            };
            entry.wake_sender()
        };
        let suspended = {
            let mut d = driver.lock().await;
            if Self::stage_dsl_transition_on_authority(
                &d.shared_dsl_authority(),
                &d.quiescence_counter(),
                crate::meerkat_machine::dsl::MeerkatMachineInput::StopCurrentRunForRun {
                    run_id: crate::meerkat_machine::dsl::RunId::from_domain(run_id),
                },
                "StopCurrentRunForRun",
            )
            .is_err()
            {
                return Ok(false);
            }
            let durable_session = matches!(&*d, DriverEntry::Persistent(_));
            crate::meerkat_machine::driver::machine_suspend_run_for_stop(
                &mut d,
                run_id,
                durable_session,
                crate::meerkat_machine::dsl::RunSuspensionCause::FenceGap,
            )?
        };
        if suspended && let Some(wake_tx) = wake_tx {
            // The loop's resumable lap waits for the fence, then settles the
            // stopped run. A full buffer already holds a wake.
            let _ = wake_tx.try_send(());
        }
        Ok(suspended)
    }

    /// Compare-and-remove the reconstructable in-memory registration inserted
    /// by archive preparation itself.
    ///
    /// This is intentionally not the generated `UnregisterSession` path: the
    /// durable runtime is already `Retired` or `Destroyed`, and archive cleanup
    /// must not rewrite that terminal truth. The exact runtime and driver
    /// identity prevent cleanup from removing a registration that predated the
    /// archive or replaced its recovered incarnation.
    ///
    /// The registration leaves no writer behind. Its operations registry is
    /// sealed before the entry goes, so a caller that was handed the
    /// registry is refused every change from then on and can replace no
    /// stored row; and its persistence worker is joined while T is held, so
    /// it has ended before the session can register again.
    ///
    /// An archive's retire runs this in a task of its own. The release of a
    /// quiescent lease and the convergence of a lease's terminals run it in
    /// the caller's future, so the caller can drop it during the join. What
    /// the removed registration is owed is therefore done before the join,
    /// in one stretch with the removal. A call dropped during the join lets
    /// T go before the join is seen to end: the worker has neither a
    /// producer nor a queued write by then, and ends with nothing written.
    async fn remove_archive_recovered_registration_exact(
        &self,
        session_id: &SessionId,
        runtime_id: &LogicalRuntimeId,
        driver: &SharedDriver,
    ) -> Result<(), RuntimeControlPlaneError> {
        let _registration_transaction_guard =
            self.lock_session_registration_transaction(session_id).await;
        let _mutation_guard = self
            .lock_current_session_driver_gate(session_id, driver)
            .await
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        let state = driver.lock().await.runtime_state();
        if !matches!(state, RuntimeState::Retired | RuntimeState::Destroyed) {
            return Err(RuntimeControlPlaneError::InvalidState { state });
        }

        let removed = {
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get(session_id) else {
                // Another terminal cleanup already removed the reconstructable
                // entry. Durable truth remains untouched, so this is converged.
                return Ok(());
            };
            if &entry.runtime_id != runtime_id || !Arc::ptr_eq(&entry.driver, driver) {
                return Err(RuntimeControlPlaneError::Internal(format!(
                    "archive-recovered runtime {runtime_id} was replaced before quiescent cleanup"
                )));
            }
            if !matches!(
                entry.mechanical_registration,
                Some(super::MechanicalRegistration::Archive { .. })
            ) {
                return Err(RuntimeControlPlaneError::Internal(format!(
                    "runtime {runtime_id} no longer carries its exact archive-recovered registration marker"
                )));
            }
            let raw_state = crate::meerkat_machine::dsl_authority::runtime_phase_from_authority(
                &entry
                    .dsl_authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            if !matches!(raw_state, RuntimeState::Retired | RuntimeState::Destroyed) {
                return Err(RuntimeControlPlaneError::InvalidState { state: raw_state });
            }
            if entry.wake_sender().is_some() || entry.publication_handle().is_some() {
                return Err(RuntimeControlPlaneError::Internal(format!(
                    "archive-recovered quiescent runtime {runtime_id} acquired a live attachment before cleanup"
                )));
            }
            // The entry goes next. Seal its operations registry first, under
            // this lock: whoever kept the registry meets the seal, never a
            // registry that still takes a change for a registration the
            // session no longer has.
            super::session_management::seal_ops_lifecycle_for_registration_removal(
                entry, session_id,
            )
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
            sessions.remove(session_id)
        };
        if let Some(mut entry) = removed {
            // What the removed registration is owed comes first and waits
            // for nothing, in one stretch with the removal: a caller that
            // drops this call during the join below leaves no removed
            // entry whose binding and gates still answer as current, whose
            // waiters were not woken or whose session still has a grant
            // deadline armed.
            entry.post_commit_hooks.shutdown();
            entry.notify_registration_removed();
            // The session is no longer served here.
            self.tool_grant_deadlines.disarm(session_id);
            let joined =
                super::session_management::join_removed_registration_ops_persistence(&mut entry)
                    .await;
            drop(entry);
            joined.map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        }
        Ok(())
    }

    /// Release a quiescent archive lease and discard only the reconstructable
    /// in-memory registration inserted by archive preparation itself.
    pub async fn release_quiescent_session_archive_lease(
        &self,
        lease: super::MachineSessionArchiveLease,
    ) -> Result<(), RuntimeControlPlaneError> {
        let super::MachineSessionArchiveLease {
            session_id,
            runtime_id,
            driver,
            completions: _,
            wake_tx,
            publication_handle,
            recovered_registration_for_archive,
            recovered_from_quiescent_archive: _,
            _registration_transaction_guard,
            _live_lifecycle_lease,
            _mutation_guard,
        } = lease;

        if !recovered_registration_for_archive {
            return Ok(());
        }

        if wake_tx.is_some() || publication_handle.is_some() {
            return Err(RuntimeControlPlaneError::Internal(format!(
                "archive-recovered quiescent runtime {runtime_id} acquired a live attachment before cleanup"
            )));
        }
        drop(_mutation_guard);
        #[cfg(feature = "live")]
        drop(_live_lifecycle_lease);
        #[cfg(not(feature = "live"))]
        let _ = _live_lifecycle_lease;
        drop(_registration_transaction_guard);
        self.remove_archive_recovered_registration_exact(&session_id, &runtime_id, &driver)
            .await
    }

    /// Realize Retire using a previously acquired archive lease without
    /// reacquiring the per-session mutation gate.
    pub async fn retire_session_with_archive_lease(
        &self,
        lease: super::MachineSessionArchiveLease,
    ) -> Result<RetireReport, RuntimeControlPlaneError> {
        self.realize_retire_with_archive_lease(lease, None, None, None, &[])
            .await
            .map(|(report, _)| report)
    }

    /// Deadline-aware archive sibling. The absolute caller deadline is
    /// preserved through process-owned terminal publication.
    pub async fn retire_session_with_archive_lease_before(
        &self,
        lease: super::MachineSessionArchiveLease,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<RetireReport, RuntimeControlPlaneError> {
        self.realize_retire_with_archive_lease(lease, None, Some(deadline), None, &[])
            .await
            .map(|(report, _)| report)
    }

    pub async fn retire_session_with_archive_lease_and_post_commit_hook_before(
        &self,
        lease: super::MachineSessionArchiveLease,
        post_commit_hook: Arc<dyn super::MachineSessionArchivePostCommitHook>,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<RetireReport, RuntimeControlPlaneError> {
        self.realize_retire_with_archive_lease(
            lease,
            None,
            Some(deadline),
            Some(post_commit_hook),
            &[],
        )
        .await
        .map(|(report, _)| report)
    }

    /// Retire under an archive lease and, in the same commit, terminalize
    /// every committed model-routing handoff the durable log still owes.
    ///
    /// This is the single seam the session-archive chokepoint uses. Generated
    /// authority runs strictly after the durable runtime terminal commits, so
    /// a retire that fails leaves every owed handoff exactly as actionable as
    /// it was. The returned identities are the ones generated authority moved
    /// to the archived terminal; the caller owes one durable archive record
    /// per identity and must write nothing for the rest.
    pub async fn retire_session_with_archive_lease_terminalizing_model_routing_handoffs_before(
        &self,
        lease: super::MachineSessionArchiveLease,
        publication_handle: Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>>,
        post_commit_hook: Option<Arc<dyn super::MachineSessionArchivePostCommitHook>>,
        archive_handoffs: &[crate::meerkat_machine_types::CommittedModelRoutingHandoff],
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<
        (
            RetireReport,
            Vec<meerkat_core::image_generation::SwitchTurnRequestId>,
        ),
        RuntimeControlPlaneError,
    > {
        self.realize_retire_with_archive_lease(
            lease,
            publication_handle,
            Some(deadline),
            post_commit_hook,
            archive_handoffs,
        )
        .await
    }

    /// Archive sibling combining an owned stored-session publisher with a
    /// post-commit hook. A recovered quiescent registration has no attached
    /// executor, so its runless terminal publication needs the supplied
    /// handle while the hook still owes its terminalization under the exact
    /// retire commit. The lease-retained live publisher always wins when
    /// present.
    pub async fn retire_session_with_archive_lease_publication_handle_and_post_commit_hook_before(
        &self,
        lease: super::MachineSessionArchiveLease,
        publication_handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
        post_commit_hook: Arc<dyn super::MachineSessionArchivePostCommitHook>,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<RetireReport, RuntimeControlPlaneError> {
        self.realize_retire_with_archive_lease(
            lease,
            Some(publication_handle),
            Some(deadline),
            Some(post_commit_hook),
            &[],
        )
        .await
        .map(|(report, _)| report)
    }

    /// Observe whether an archive lease owns a committed runless terminal
    /// carrier that must cross publication before the document verdict.
    ///
    /// This is an observation under the lease's exact M that writes nothing.
    /// It never invokes a publication callback while authority is retained.
    /// It first adopts, in memory, the terminals a store-owned recovery wrote
    /// for inputs the lease's driver still holds (the archive's own tail
    /// settle runs after the lease's registration recovered its inputs), as
    /// every recovered-terminal drain does, so its scan finds each pending
    /// owner the store names in the live shell.
    pub async fn session_archive_lease_has_pending_terminals(
        &self,
        lease: &super::MachineSessionArchiveLease,
    ) -> Result<bool, RuntimeControlPlaneError> {
        lease
            .driver
            .lock()
            .await
            .adopt_durable_consumed_inputs(Some(&lease.completions))
            .await
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        crate::control_plane::has_committed_runless_recovery_carrier(&lease.driver)
            .await
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))
    }

    /// Whether this exact archive lease's driver already has a process-owned
    /// publication dispatch. This observation never locks the driver or polls
    /// custom RuntimeStore IO, so archive can join it before scanning a carrier
    /// whose receipt CAS may currently retain the driver lock.
    pub fn session_archive_lease_has_pending_terminal_dispatch(
        &self,
        lease: &super::MachineSessionArchiveLease,
    ) -> bool {
        self.existing_runless_terminal_publication_dispatch(&lease.driver)
            .is_some()
    }

    /// Consume an archive lease and converge its already-committed terminal
    /// carrier through the process-owned single-flight after releasing M and
    /// every registration/live lease.
    ///
    /// The archive caller must restart its observation after this returns:
    /// publication deliberately releases the exact lease rather than carrying
    /// a pre-publication document verdict across arbitrary callback IO.
    pub async fn converge_session_archive_lease_terminals_before(
        &self,
        lease: super::MachineSessionArchiveLease,
        archive_publication_handle: Option<
            Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
        >,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<bool, RuntimeControlPlaneError> {
        let super::MachineSessionArchiveLease {
            session_id,
            runtime_id,
            driver,
            completions,
            wake_tx: _,
            publication_handle,
            recovered_registration_for_archive,
            recovered_from_quiescent_archive,
            _registration_transaction_guard: registration_transaction_guard,
            _live_lifecycle_lease: live_lifecycle_lease,
            _mutation_guard: mutation_guard,
        } = lease;
        // Clone an existing exact slot before releasing M. Its owner cannot
        // remove the slot while this lease retains M because successful
        // compare-remove itself reacquires the same gate. This path therefore
        // never waits on the driver lock held across receipt persistence.
        let existing_dispatch = self.existing_runless_terminal_publication_dispatch(&driver);
        let (result_rx, start_tx) = match existing_dispatch {
            Some(result_rx) => (result_rx, None),
            None => {
                let publication_handle = publication_handle
                    .or(archive_publication_handle)
                    .ok_or_else(|| {
                        RuntimeControlPlaneError::Internal(format!(
                            "archive terminal carrier for {runtime_id} has no exact publication capability"
                        ))
                    })?;
                let mutation_gate_identity = self
                    .session_mutation_gate(&session_id)
                    .await
                    .ok_or_else(|| RuntimeControlPlaneError::NotFound(runtime_id.clone()))?;
                self.prepare_runless_terminal_publication_dispatch(
                    &driver,
                    &completions,
                    &mutation_gate_identity,
                    publication_handle,
                )
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?
            }
        };

        drop(mutation_guard);
        #[cfg(feature = "live")]
        drop(live_lifecycle_lease);
        #[cfg(not(feature = "live"))]
        let _ = live_lifecycle_lease;
        drop(registration_transaction_guard);
        if let Some(start_tx) = start_tx {
            let _ = start_tx.send(());
        }
        self.await_runless_terminal_publication_dispatch(&runtime_id, result_rx, Some(deadline))
            .await
            .map_err(|error| match error {
                RuntimeDriverError::RuntimeTerminalPublicationInProgress { .. } => {
                    RuntimeControlPlaneError::RetirementInProgress {
                        runtime_id: runtime_id.clone(),
                        stage: "terminal_publication".to_string(),
                    }
                }
                other => RuntimeControlPlaneError::Internal(other.to_string()),
            })?;
        if recovered_registration_for_archive {
            self.remove_archive_recovered_registration_exact(&session_id, &runtime_id, &driver)
                .await?;
        }
        Ok(recovered_from_quiescent_archive)
    }

    /// End, under `lease`, the work this session's runtime still keeps for a
    /// later start, when the session's archive met a durable tail that its
    /// recovery held beside that work; the archive then runs its recovery
    /// once more. Returns the inputs it ended.
    ///
    /// The archive can run before any start registers the session's runtime
    /// again: after a graceful stop that kept a durable run and requeued its
    /// queued inputs, or after a crash. No live retire's quiesce has ended that
    /// work then, so this ends it as the runtime ends work nothing resumes:
    /// - the run the registration keeps resumable is settled as a stop
    ///   settles a marked run: its bound inputs are abandoned as cancelled and
    ///   their completion waiters failed;
    /// - every queued input is cancelled as an exact cancellation cancels a
    ///   queued input (the live retire's quiesce): abandoned as cancelled, with
    ///   the interaction terminal outbox a runless cancellation records. A
    ///   nondirected input's terminal batch is finalized and its waiters
    ///   answered here; a directed input's publication is the archive's to
    ///   converge, after it releases the lease.
    ///
    /// Every input commits through the lease's own driver. The recovery the
    /// archive runs next finds them terminal, so its commit terminalizes
    /// nothing this driver still holds, and the retire under the same lease
    /// does not write over them. The runless-terminal hint is told when this returns,
    /// while the archive still holds M: it is a pure signal to a delivery
    /// owner, which waits for M if it needs it, and the terminals it
    /// announces are durable by then.
    pub async fn end_unresumed_work_with_archive_lease_before(
        &self,
        lease: &super::MachineSessionArchiveLease,
        reason: &str,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<Vec<meerkat_core::lifecycle::InputId>, RuntimeControlPlaneError> {
        use crate::input_state::{InputAbandonReason, InputLifecycleState};

        let internal =
            |error: RuntimeDriverError| RuntimeControlPlaneError::Internal(error.to_string());
        // Owed after each committed terminal and told when this returns,
        // a committed prefix included.
        let mut runless_terminal = self.runless_terminal_announcement();
        let mut ended = Vec::new();

        // The kept run's inputs get the runtime-termination carrier in the
        // same commit, as the queued inputs below do: a nondirected batch is
        // finalized here, a directed one is the archive's to converge from
        // its durable outbox after it releases the lease. The run's own
        // terminal is not published: the archive serves no live actor to
        // publish it through, and the session's stream ends with it.
        let (settled, settled_batches) = {
            let mut driver = lease.driver.lock().await;
            match driver.resumable_run_id() {
                Some(run_id) => {
                    let settled = driver
                        .settle_resumable_run_with_terminals(
                            &run_id,
                            InputAbandonReason::Cancelled,
                            reason,
                        )
                        .await
                        .map_err(internal)?;
                    (settled.abandoned, settled.batches)
                }
                None => (Vec::new(), Vec::new()),
            }
        };
        if !settled.is_empty() {
            runless_terminal.owe();
            lease.completions.lock().await.fail_inputs(
                settled.iter().cloned(),
                crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
                    "the run these inputs were bound to ended with the archive of its session \
                     before it resumed: {reason}"
                )),
            );
            ended.extend(settled);
        }
        // After the waiters got their answer above: this finalizes each
        // nondirected batch and resolves no waiter twice.
        for batch in settled_batches.iter().filter(|batch| !batch.is_directed()) {
            crate::control_plane::publish_and_resolve_runless_runtime_termination_before(
                &lease.driver,
                Some(&lease.completions),
                None,
                batch.input_ids(),
                None,
                reason,
                Some(deadline),
            )
            .await
            .map_err(internal)?;
        }

        let queued: Vec<meerkat_core::lifecycle::InputId> = {
            let driver = lease.driver.lock().await;
            let runtime = driver.as_driver();
            runtime
                .active_input_ids()
                .into_iter()
                .filter(|input_id| {
                    runtime
                        .stored_input_state(input_id)
                        .is_some_and(|stored| stored.seed.phase == InputLifecycleState::Queued)
                })
                .collect()
        };
        for input_id in queued {
            let candidate_owner_input_id = {
                let mut driver = lease.driver.lock().await;
                let still_queued = driver
                    .as_driver()
                    .stored_input_state(&input_id)
                    .is_some_and(|stored| stored.seed.phase == InputLifecycleState::Queued);
                if !still_queued {
                    continue;
                }
                let prepared = driver
                    .prepare_sole_runless_runtime_termination(&input_id, reason.to_string())
                    .map_err(internal)?;
                match driver
                    .abandon_queued_input(&input_id, InputAbandonReason::Cancelled)
                    .await
                {
                    Ok(true) => {}
                    // The machine decides: an input it says is not queued is
                    // not ended here, and is not reported as ended.
                    Ok(false) => {
                        driver.rollback_prepared_sole_runless_termination(prepared);
                        return Err(internal(
                            crate::meerkat_machine::driver::DriverEntry::queued_read_contradicted(
                                &input_id,
                            ),
                        ));
                    }
                    Err(error) => {
                        driver.rollback_prepared_sole_runless_termination(prepared);
                        return Err(internal(error));
                    }
                }
                runless_terminal.owe();
                crate::meerkat_machine::driver::DriverEntry::commit_prepared_sole_runless_termination(
                    prepared,
                )
            };
            if candidate_owner_input_id.is_none() {
                crate::control_plane::publish_and_resolve_runless_runtime_termination_before(
                    &lease.driver,
                    Some(&lease.completions),
                    None,
                    std::slice::from_ref(&input_id),
                    None,
                    reason,
                    Some(deadline),
                )
                .await
                .map_err(internal)?;
            }
            ended.push(input_id);
        }
        Ok(ended)
    }

    /// Archive-only sibling that supplies an owned, quiescent stored-session
    /// publisher when the restarted runtime has no attached executor. The
    /// lease-retained live publisher always wins when present.
    pub async fn retire_session_with_archive_lease_and_publication_handle(
        &self,
        lease: super::MachineSessionArchiveLease,
        publication_handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
    ) -> Result<RetireReport, RuntimeControlPlaneError> {
        self.realize_retire_with_archive_lease(lease, Some(publication_handle), None, None, &[])
            .await
            .map(|(report, _)| report)
    }

    /// Deadline-aware archive-only sibling for a provably stored-only
    /// publisher. The callback runs only after the archive lease releases M.
    pub async fn retire_session_with_archive_lease_and_publication_handle_before(
        &self,
        lease: super::MachineSessionArchiveLease,
        publication_handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<RetireReport, RuntimeControlPlaneError> {
        self.realize_retire_with_archive_lease(
            lease,
            Some(publication_handle),
            Some(deadline),
            None,
            &[],
        )
        .await
        .map(|(report, _)| report)
    }

    /// Retire while consuming the caller's single absolute acknowledgement
    /// deadline. The deadline is never extended or converted into a fresh
    /// relative budget inside the runtime.
    pub async fn retire_runtime_control_plane_before(
        &self,
        runtime_id: &LogicalRuntimeId,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<RetireReport, RuntimeControlPlaneError> {
        self.retire_runtime_control_plane_inner(runtime_id, Some(deadline), None)
            .await
            .map_err(|error| match error {
                super::DirectMemberRetireError::Runtime(error) => error,
                super::DirectMemberRetireError::Stale { .. } => RuntimeControlPlaneError::Internal(
                    "ordinary retirement unexpectedly entered direct-member fencing".to_string(),
                ),
            })
    }

    pub async fn retire_runtime_control_plane(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RetireReport, RuntimeControlPlaneError> {
        self.retire_runtime_control_plane_inner(runtime_id, None, None)
            .await
            .map_err(|error| match error {
                super::DirectMemberRetireError::Runtime(error) => error,
                super::DirectMemberRetireError::Stale { .. } => RuntimeControlPlaneError::Internal(
                    "ordinary retirement unexpectedly entered direct-member fencing".to_string(),
                ),
            })
    }

    /// Retire only while the exact V5 peer-only controller-member fence is
    /// still current. Validation and current-evidence capture occur under the
    /// stable member slot and the session registration transaction immediately
    /// before the canonical retire lease is captured.
    pub(crate) async fn retire_direct_member_runtime(
        &self,
        session_id: &SessionId,
        expected: &meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberFence,
    ) -> Result<RetireReport, super::DirectMemberRetireError> {
        if expected.member_session_id != session_id.to_string() {
            return Err(super::DirectMemberRetireError::Stale { current: None });
        }
        let runtime_id = MeerkatMachine::logical_runtime_id(session_id);
        self.retire_runtime_control_plane_inner(&runtime_id, None, Some(expected))
            .await
    }

    async fn retire_runtime_control_plane_inner(
        &self,
        runtime_id: &LogicalRuntimeId,
        deadline: Option<meerkat_core::time_compat::Instant>,
        expected_direct_member: Option<
            &meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberFence,
        >,
    ) -> Result<RetireReport, super::DirectMemberRetireError> {
        // Bound before every guard of this retirement, the member slot's
        // included, so that the inputs it abandons are told after them.
        let mut runless_terminal = self.runless_terminal_announcement();
        // Resolve only the transaction key optimistically. The authoritative
        // entry capture happens after the stable registration transaction is
        // held, so an old entry can never dispose a replacement's live state.
        let (session_id, _, _, _) = self.lookup_entry(runtime_id).await?;
        let direct_member_slot =
            expected_direct_member.map(|_| self.member_incarnation_slot(&session_id));
        let direct_member_slot_guard = match direct_member_slot.as_ref() {
            Some(slot) => Some(Arc::clone(&slot.gate).lock_owned().await),
            None => None,
        };
        let registration_transaction_guard = self
            .lock_session_registration_transaction(&session_id)
            .await;
        let (resolved_session_id, driver, _, _) = self.lookup_entry(runtime_id).await?;
        if resolved_session_id != session_id {
            return Err(RuntimeControlPlaneError::Internal(format!(
                "runtime {runtime_id} changed session identity from {session_id} to {resolved_session_id} during retirement"
            )).into());
        }
        if let (Some(expected), Some(slot)) = (expected_direct_member, direct_member_slot.as_ref())
        {
            let (runtime_epoch_id, session_mutation_gate) = {
                let sessions = self.sessions.read().await;
                let Some(entry) = sessions.get(&resolved_session_id) else {
                    return Err(super::DirectMemberRetireError::Stale { current: None });
                };
                (entry.epoch_id.clone(), entry.mutation_gate.clone())
            };
            let current = {
                let state = slot
                    .state
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match &*state {
                    MemberResidencyState::PeerOnly {
                        direct_member: Some(registration),
                    } if registration.runtime_epoch_id == runtime_epoch_id
                        && registration
                            .session_mutation_gate
                            .same_gate(&session_mutation_gate) =>
                    {
                        Some(registration.fence.clone())
                    }
                    MemberResidencyState::PeerOnly { .. }
                    | MemberResidencyState::VacantPlaced
                    | MemberResidencyState::Placed(_) => None,
                }
            };
            if current.as_ref() != Some(expected) {
                return Err(super::DirectMemberRetireError::Stale {
                    current: current.map(|fence| fence.evidence()),
                });
            }
        }
        self.reject_unregister_overlap_under_registration_transaction(&resolved_session_id)
            .await?;
        #[cfg(test)]
        self.run_control_command_after_logical_lookup_test_hook(
            ControlCommandLookupTestKind::Retire,
            &resolved_session_id,
        )
        .await;
        #[cfg(feature = "live")]
        let live_lifecycle_lease = Some(
            self.acquire_member_live_disposal_lease(&session_id)
                .await
                .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?,
        );
        #[cfg(not(feature = "live"))]
        let live_lifecycle_lease = None;
        let mutation_guard = self
            .lock_current_session_driver_gate(&session_id, &driver)
            .await
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        let (driver, completions, wake_tx, publication_handle, _, _) = self
            .capture_archive_lease_entry_under_mutation_guard(
                runtime_id,
                &resolved_session_id,
                &driver,
                &mutation_guard,
            )
            .await?;
        let lease = super::MachineSessionArchiveLease {
            session_id: resolved_session_id,
            runtime_id: runtime_id.clone(),
            driver,
            completions,
            wake_tx,
            publication_handle,
            recovered_registration_for_archive: false,
            recovered_from_quiescent_archive: false,
            _registration_transaction_guard: registration_transaction_guard,
            _live_lifecycle_lease: live_lifecycle_lease,
            _mutation_guard: mutation_guard,
        };
        self.realize_retire_with_archive_lease_announcing(
            lease,
            None,
            deadline,
            None,
            &[],
            &mut runless_terminal,
            direct_member_slot_guard,
        )
        .await
        .map(|(report, _)| report)
        .map_err(super::DirectMemberRetireError::Runtime)
    }

    /// [`Self::realize_retire_with_archive_lease_announcing`] that tells the
    /// inputs the retirement abandons once it returns, after the lease's
    /// guards are released, however the realization ends.
    async fn realize_retire_with_archive_lease(
        &self,
        lease: super::MachineSessionArchiveLease,
        archive_publication_handle: Option<
            Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
        >,
        deadline: Option<meerkat_core::time_compat::Instant>,
        post_commit_hook: Option<Arc<dyn super::MachineSessionArchivePostCommitHook>>,
        archive_handoffs: &[crate::meerkat_machine_types::CommittedModelRoutingHandoff],
    ) -> Result<
        (
            RetireReport,
            Vec<meerkat_core::image_generation::SwitchTurnRequestId>,
        ),
        RuntimeControlPlaneError,
    > {
        let mut runless_terminal = self.runless_terminal_announcement();
        self.realize_retire_with_archive_lease_announcing(
            lease,
            archive_publication_handle,
            deadline,
            post_commit_hook,
            archive_handoffs,
            &mut runless_terminal,
            None,
        )
        .await
    }

    /// Realize Retire under `lease`, owing `runless_terminal` the inputs it
    /// abandons. The caller took the announcement before every guard it holds
    /// around this realization, so that it is told after them.
    ///
    /// The lease holds M, the registration transaction and the live lifecycle
    /// lease, so from here the retire changes the session: it runs in one
    /// task that owns the lease, `retained_guard` (a guard the caller holds
    /// around the whole retire) and the announcement, so a caller dropped
    /// mid-await only detaches it, and the retire commits and publishes, or
    /// fails typed, as a whole. The task hands the announcement back to a
    /// caller that still waits, so it is told after the caller's guards; a
    /// dropped caller's is told once the task ends, after M is released.
    #[allow(clippy::too_many_arguments)]
    async fn realize_retire_with_archive_lease_announcing(
        &self,
        lease: super::MachineSessionArchiveLease,
        archive_publication_handle: Option<
            Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
        >,
        deadline: Option<meerkat_core::time_compat::Instant>,
        post_commit_hook: Option<Arc<dyn super::MachineSessionArchivePostCommitHook>>,
        archive_handoffs: &[crate::meerkat_machine_types::CommittedModelRoutingHandoff],
        runless_terminal: &mut super::RunlessTerminalAnnouncement,
        retained_guard: Option<crate::tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<
        (
            RetireReport,
            Vec<meerkat_core::image_generation::SwitchTurnRequestId>,
        ),
        RuntimeControlPlaneError,
    > {
        let machine = self.clone();
        let archive_handoffs = archive_handoffs.to_vec();
        let announcement = std::mem::take(runless_terminal);
        let retirement = crate::tokio::spawn(async move {
            let mut announcement = announcement;
            let result = machine
                .realize_retire_owning_lease(
                    lease,
                    archive_publication_handle,
                    deadline,
                    post_commit_hook,
                    &archive_handoffs,
                    &mut announcement,
                )
                .await;
            drop(retained_guard);
            (result, announcement)
        });
        let (result, announcement) = retirement.await.map_err(|error| {
            RuntimeControlPlaneError::Internal(format!(
                "the runtime retire task ended before it answered: {error}"
            ))
        })?;
        *runless_terminal = announcement;
        result
    }

    /// The body of [`Self::realize_retire_with_archive_lease_announcing`], in
    /// the task that owns the lease.
    async fn realize_retire_owning_lease(
        &self,
        lease: super::MachineSessionArchiveLease,
        archive_publication_handle: Option<
            Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
        >,
        deadline: Option<meerkat_core::time_compat::Instant>,
        post_commit_hook: Option<Arc<dyn super::MachineSessionArchivePostCommitHook>>,
        archive_handoffs: &[crate::meerkat_machine_types::CommittedModelRoutingHandoff],
        runless_terminal: &mut super::RunlessTerminalAnnouncement,
    ) -> Result<
        (
            RetireReport,
            Vec<meerkat_core::image_generation::SwitchTurnRequestId>,
        ),
        RuntimeControlPlaneError,
    > {
        let super::MachineSessionArchiveLease {
            session_id,
            runtime_id,
            driver,
            completions,
            wake_tx,
            publication_handle,
            recovered_registration_for_archive,
            recovered_from_quiescent_archive: _,
            _registration_transaction_guard: registration_transaction_guard,
            _live_lifecycle_lease: live_lifecycle_lease,
            _mutation_guard: mutation_guard,
        } = lease;
        let retained_publication_handle = publication_handle.or(archive_publication_handle);
        let mutation_gate_identity = self
            .session_mutation_gate(&session_id)
            .await
            .ok_or_else(|| RuntimeControlPlaneError::NotFound(runtime_id.clone()))?;
        tracing::info!(
            runtime_id = %runtime_id,
            "MeerkatMachine::retire_runtime_control_plane start"
        );

        // An input that a store-owned durable-tail recovery consumed outside
        // this driver is not pending work. Adopt that terminal before the
        // retire counts what is pending, so neither a runtime loop's drain
        // nor the sweep below abandons it over the consumed row.
        driver
            .lock()
            .await
            .adopt_durable_consumed_inputs(Some(&completions))
            .await
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;

        let staged_dsl = self
            .stage_session_dsl_transition(
                &session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::Retire {
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                },
                "Retire",
            )
            .await
            .map_err(RuntimeControlPlaneError::Internal)?;

        let mut drv = driver.lock().await;
        // A run the session left open never resumes past a retire: its mark
        // ends with the retire, and the retire's sweep settles its bound
        // inputs with the rest. A failed retire restores the staged state,
        // the mark with it.
        let ended_run = drv.resumable_run_id();
        let retire_result = match ended_run.as_ref() {
            Some(run_id) => {
                match drv
                    .end_resumable_run(run_id, &crate::input_state::InputAbandonReason::Retired)
                {
                    Ok(()) => Box::pin(machine_retire(&mut drv)).await,
                    Err(error) => Err(error),
                }
            }
            None => Box::pin(machine_retire(&mut drv)).await,
        };
        let mut report = match retire_result {
            Ok(report) => report,
            Err(err) => {
                drop(drv);
                let restored = self
                    .restore_session_dsl_state_if_current(
                        &session_id,
                        staged_dsl.committed_snapshot.clone(),
                        staged_dsl.previous_snapshot.clone(),
                    )
                    .await;
                driver
                    .lock()
                    .await
                    .sync_control_projection_from_dsl_authority();
                let detail = if restored {
                    err.to_string()
                } else {
                    format!(
                        "{err}; archive retire realization failed to restore the staged runtime authority"
                    )
                };
                return Err(RuntimeControlPlaneError::Internal(detail));
            }
        };
        drop(drv);

        let mut commit_error = None;
        if let Err(reason) = self
            .commit_session_dsl_transition_preserving_committed_state(
                &session_id,
                staged_dsl,
                "Retire",
            )
            .await
        {
            driver
                .lock()
                .await
                .sync_control_projection_from_dsl_authority();
            commit_error = Some(reason);
        }

        // The inputs the run this retire ended still holds (staged for it, or
        // applied by one of its committed rounds) never finish: the run does
        // not resume past the retire, and the retired drain runs only queued
        // inputs. They end here, as one runless runtime termination, the way
        // a retire without a runtime loop ends its pending inputs; queued
        // inputs keep the drain.
        //
        // They are the inputs the run's agreeing cursor binds. A run is kept
        // resumable only from a tail the classifier reads as continuable,
        // which needs the run cursor to agree with the tail, and its
        // registration kept bound only the inputs that cursor binds; any other
        // input that names the run recovered as for a run nothing resumes
        // (requeued, or consumed by its committed receipt). A tail whose
        // cursor disagrees or is unreadable keeps no run resumable, so the
        // retire ends nothing here and takes its path as before.
        // From the durable retire on, a failed step is recorded, not
        // returned: the inputs this retire durably ends are published from
        // that durable outcome whatever a later step does, and the first
        // error is the retire's answer once they are. A failed step skips
        // the steps that would change the session after it, as returning
        // did.
        let mut step_error: Option<RuntimeControlPlaneError> = None;
        let mut ended_run_batch = None;
        if let Some(run_id) = ended_run.as_ref() {
            let reason = "retired with the resumable run it ended";
            let mut drv = driver.lock().await;
            let held = drv.ended_resumable_run_kept_inputs(run_id);
            if !held.is_empty() {
                match drv.prepare_runless_runtime_terminated_interaction_outboxes(
                    &held,
                    reason.to_string(),
                ) {
                    Err(error) => {
                        step_error = Some(RuntimeControlPlaneError::Internal(error.to_string()));
                    }
                    Ok(prepared) => match drv
                        .abandon_inputs(&held, crate::input_state::InputAbandonReason::Retired)
                        .await
                    {
                        Err(error) => {
                            drv.rollback_prepared_runless_interaction_terminal_outboxes(prepared);
                            step_error =
                                Some(RuntimeControlPlaneError::Internal(error.to_string()));
                        }
                        Ok(abandoned) => {
                            if abandoned > 0 {
                                runless_terminal.owe();
                            }
                            let terminal_batches = crate::meerkat_machine::driver::DriverEntry::commit_prepared_runless_interaction_terminal_outboxes(prepared);
                            report.inputs_abandoned += abandoned;
                            report.inputs_pending_drain =
                                report.inputs_pending_drain.saturating_sub(abandoned);
                            ended_run_batch = Some((terminal_batches, reason));
                        }
                    },
                }
            }
        }

        let mut abandoned_batch = None;
        if step_error.is_none() && report.inputs_pending_drain > 0 {
            // Retire holds M here, and the runtime loop takes M to process
            // each wake, so it never waits for room on the loop's bounded
            // wake channel: a full channel already holds a wake the loop will
            // run the drain on. Only a closed channel means no loop.
            let woke_runtime = wake_tx.as_ref().is_some_and(|tx| {
                matches!(
                    tx.try_send(()),
                    Ok(()) | Err(mpsc::error::TrySendError::Full(()))
                )
            });
            if !woke_runtime {
                let reason = "retired without runtime loop";
                let mut drv = driver.lock().await;
                let completion_input_ids = drv.as_driver().active_input_ids();
                match drv.prepare_runless_runtime_terminated_interaction_outboxes(
                    &completion_input_ids,
                    reason.to_string(),
                ) {
                    Err(error) => {
                        step_error = Some(RuntimeControlPlaneError::Internal(error.to_string()));
                    }
                    Ok(prepared) => match drv
                        .abandon_pending_inputs(crate::input_state::InputAbandonReason::Retired)
                        .await
                    {
                        Err(error) => {
                            drv.rollback_prepared_runless_interaction_terminal_outboxes(prepared);
                            step_error =
                                Some(RuntimeControlPlaneError::Internal(error.to_string()));
                        }
                        Ok(abandoned) => {
                            if abandoned > 0 {
                                runless_terminal.owe();
                            }
                            let terminal_batches = crate::meerkat_machine::driver::DriverEntry::commit_prepared_runless_interaction_terminal_outboxes(prepared);
                            report.inputs_abandoned += abandoned;
                            report.inputs_pending_drain = 0;
                            abandoned_batch = Some((terminal_batches, reason));
                        }
                    },
                }
            }
        }

        let dispatch = match retained_publication_handle {
            Some(publication_handle) => match self.prepare_runless_terminal_publication_dispatch(
                &driver,
                &completions,
                &mutation_gate_identity,
                publication_handle,
            ) {
                Ok(dispatch) => Some(dispatch),
                Err(error) => {
                    step_error.get_or_insert(RuntimeControlPlaneError::Internal(error.to_string()));
                    None
                }
            },
            None => None,
        };

        let mut first_error =
            step_error.or_else(|| commit_error.map(RuntimeControlPlaneError::Internal));

        // The durable runtime terminal is committed. Only now may generated
        // authority terminalize an unresolved committed handoff: running it
        // earlier would leave a still-live session holding a half-terminal
        // request if any later archive step failed. The registration is still
        // present here (it is removed below), so generated authority is
        // reachable for exactly this window.
        let mut archived_model_routing_handoffs = Vec::new();
        if first_error.is_none() && !archive_handoffs.is_empty() {
            match self
                .archive_unresolved_model_routing_handoffs_inner(&session_id, archive_handoffs)
                .await
            {
                Ok(archived) => archived_model_routing_handoffs = archived,
                Err(error) => first_error = Some(error),
            }
        }

        if first_error.is_none()
            && let Some(hook) = post_commit_hook
            && let Err(error) = hook.after_runtime_retire_commit().await
        {
            first_error = Some(error);
        }

        drop(mutation_guard);
        #[cfg(feature = "live")]
        drop(live_lifecycle_lease);
        #[cfg(not(feature = "live"))]
        let _ = live_lifecycle_lease;
        drop(registration_transaction_guard);
        if first_error.is_none()
            && recovered_registration_for_archive
            && let Err(error) = self
                .remove_archive_recovered_registration_exact(&session_id, &runtime_id, &driver)
                .await
        {
            first_error = Some(error);
        }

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
        let mut nondirected_result: Result<(), RuntimeDriverError> = Ok(());
        for (terminal_batches, reason) in [ended_run_batch, abandoned_batch].into_iter().flatten() {
            let nondirected = terminal_batches
                .into_iter()
                .filter(|batch| !batch.is_directed())
                .collect::<Vec<_>>();
            let published =
                crate::control_plane::publish_and_resolve_runless_runtime_terminations_before(
                    &driver,
                    Some(&completions),
                    None,
                    &nondirected,
                    reason,
                    deadline,
                )
                .await;
            nondirected_result = nondirected_result.and(published);
        }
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
        // The retire ended the session for the peer records the machine
        // held marked: what it made owed is sent now, while the wire the
        // input came over may still stand. It is sent before the retire's
        // own answer: a step that failed after the durable retire (the
        // first error below) does not undo the retirement, and nothing else
        // would send what it made owed. A registration that the archive
        // itself loaded from the store has been removed above when no step
        // failed: the pass then finds no registration and sends nothing.
        // Such a registration holds no peer record, so nothing was owed
        // for it.
        self.send_owed_peer_end_answers_through_drain_runtime(&session_id)
            .await;
        // The pass went on at its bound and nothing was cut: a claimed
        // answer's send may still be with its transport, in work the
        // runtime owns. The retire does not wait for it: a retire always
        // answers. A caller that takes the wire to the session's peers away
        // next waits for the session's sends in flight first, with a bound
        // of its own (`wait_owed_peer_end_answer_sends`).
        if let Some(error) = first_error {
            return Err(error);
        }
        directed_result.map_err(|error| match error {
            RuntimeDriverError::RuntimeTerminalPublicationInProgress { .. } => {
                RuntimeControlPlaneError::RetirementInProgress {
                    runtime_id: runtime_id.clone(),
                    stage: "terminal_publication".to_string(),
                }
            }
            other => RuntimeControlPlaneError::Internal(other.to_string()),
        })?;
        nondirected_result
            .map_err(|error| RuntimeControlPlaneError::Internal(error.to_string()))?;
        Ok((report, archived_model_routing_handoffs))
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl crate::traits::RuntimeControlPlane for MeerkatMachine {
    async fn ingest(
        &self,
        runtime_id: &LogicalRuntimeId,
        input: Input,
    ) -> Result<AcceptOutcome, RuntimeControlPlaneError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::Ingest {
                    runtime_id: runtime_id.clone(),
                    input,
                },
            )
            .await;
        MeerkatMachine::control_command_answer(result, "ingest", |result| match result {
            MeerkatMachineCommandResult::AcceptOutcome(outcome) => Ok(outcome),
            other => Err(Box::new(other)),
        })
    }

    async fn publish_event(
        &self,
        event: crate::runtime_event::RuntimeEventEnvelope,
    ) -> Result<(), RuntimeControlPlaneError> {
        let result = self
            .execute_meerkat_machine_command(None, MeerkatMachineCommand::PublishEvent { event })
            .await;
        MeerkatMachine::control_command_answer(result, "publish_event", |result| match result {
            MeerkatMachineCommandResult::Unit => Ok(()),
            other => Err(Box::new(other)),
        })
    }

    async fn retire(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RetireReport, RuntimeControlPlaneError> {
        self.retire_runtime_control_plane(runtime_id).await
    }

    async fn recycle(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RecycleReport, RuntimeControlPlaneError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::Recycle {
                    runtime_id: runtime_id.clone(),
                },
            )
            .await;
        MeerkatMachine::control_command_answer(result, "recycle", |result| match result {
            MeerkatMachineCommandResult::RecycleReport(report) => Ok(report),
            other => Err(Box::new(other)),
        })
    }

    async fn reset(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<crate::traits::ResetReport, RuntimeControlPlaneError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::Reset {
                    runtime_id: runtime_id.clone(),
                },
            )
            .await;
        MeerkatMachine::control_command_answer(result, "reset", |result| match result {
            MeerkatMachineCommandResult::ResetReport(report) => Ok(report),
            other => Err(Box::new(other)),
        })
    }

    async fn recover(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RecoveryReport, RuntimeControlPlaneError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::Recover {
                    runtime_id: runtime_id.clone(),
                },
            )
            .await;
        MeerkatMachine::control_command_answer(result, "recover", |result| match result {
            MeerkatMachineCommandResult::RecoveryReport(report) => Ok(report),
            other => Err(Box::new(other)),
        })
    }

    async fn destroy(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<DestroyReport, RuntimeControlPlaneError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::Destroy {
                    runtime_id: runtime_id.clone(),
                },
            )
            .await;
        MeerkatMachine::control_command_answer(result, "destroy", |result| match result {
            MeerkatMachineCommandResult::DestroyReport(report) => Ok(report),
            other => Err(Box::new(other)),
        })
    }

    async fn runtime_state(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RuntimeState, RuntimeControlPlaneError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::RuntimeState {
                    runtime_id: runtime_id.clone(),
                },
            )
            .await;
        MeerkatMachine::control_command_answer(result, "runtime_state", |result| match result {
            MeerkatMachineCommandResult::RuntimeState(state) => Ok(state),
            other => Err(Box::new(other)),
        })
    }

    async fn load_boundary_receipt(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
        sequence: u64,
    ) -> Result<Option<meerkat_core::lifecycle::RunBoundaryReceipt>, RuntimeControlPlaneError> {
        let result = self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::LoadBoundaryReceipt {
                    runtime_id: runtime_id.clone(),
                    run_id: run_id.clone(),
                    sequence,
                },
            )
            .await;
        MeerkatMachine::control_command_answer(result, "load_boundary_receipt", |result| {
            match result {
                MeerkatMachineCommandResult::BoundaryReceipt(receipt) => Ok(receipt),
                other => Err(Box::new(other)),
            }
        })
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::driver::ephemeral::EphemeralRuntimeDriver;
    use crate::input_state::InteractionTerminalOutboxPhase;
    use crate::meerkat_machine::driver::DriverEntry;
    use crate::traits::RuntimeDriver as _;
    use meerkat_core::lifecycle::core_executor::{
        CoreExecutorError, CoreInteractionTerminalPublicationReceipt,
    };
    use meerkat_core::types::ContentInput;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex as StdMutex};

    struct GatedDispatchPublisher {
        calls: AtomicUsize,
        batches: StdMutex<Vec<Vec<meerkat_core::event::AgentEvent>>>,
        first_entered: Arc<crate::tokio::sync::Notify>,
        release_first: Arc<crate::tokio::sync::Notify>,
        first_returning: Arc<crate::tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutorPublicationHandle for GatedDispatchPublisher {
        async fn publish_interaction_terminals(
            &self,
            events: &[meerkat_core::event::AgentEvent],
        ) -> Result<Vec<CoreInteractionTerminalPublicationReceipt>, CoreExecutorError> {
            // Register for the release before the call counter moves: the
            // tests release the first call with `notify_waiters()` once they
            // see `calls == 1`, and it reaches only an existing `Notified`.
            let released = self.release_first.notified();
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if call == 1 {
                self.first_entered.notify_one();
                released.await;
                self.first_returning.notify_one();
            }
            self.batches
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(events.to_vec());
            events
                .iter()
                .enumerate()
                .map(|(index, event)| {
                    CoreInteractionTerminalPublicationReceipt::try_new(
                        event,
                        call as u64 * 100 + index as u64,
                    )
                })
                .collect()
        }
    }

    struct PanicOnceDispatchPublisher {
        calls: AtomicUsize,
    }

    struct CountingDispatchPublisher {
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutorPublicationHandle for CountingDispatchPublisher {
        async fn publish_interaction_terminals(
            &self,
            events: &[meerkat_core::event::AgentEvent],
        ) -> Result<Vec<CoreInteractionTerminalPublicationReceipt>, CoreExecutorError> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            events
                .iter()
                .enumerate()
                .map(|(index, event)| {
                    CoreInteractionTerminalPublicationReceipt::try_new(
                        event,
                        call as u64 * 100 + index as u64,
                    )
                })
                .collect()
        }
    }

    struct PublicationHandleExecutor {
        publication_handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>,
    }

    struct NoPublicationHandleExecutor;

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::core_executor::CoreExecutor for NoPublicationHandleExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
        ) -> Result<meerkat_core::lifecycle::core_executor::CoreApplyOutput, CoreExecutorError>
        {
            Err(CoreExecutorError::Internal(
                "stored-only publication fixture received work".to_string(),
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

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::core_executor::CoreExecutor for PublicationHandleExecutor {
        fn publication_handle(
            &self,
        ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>> {
            Some(Arc::clone(&self.publication_handle))
        }

        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
        ) -> Result<meerkat_core::lifecycle::core_executor::CoreApplyOutput, CoreExecutorError>
        {
            Err(CoreExecutorError::Internal(
                "publication-handle recovery fixture received work".to_string(),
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

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutorPublicationHandle for PanicOnceDispatchPublisher {
        async fn publish_interaction_terminals(
            &self,
            events: &[meerkat_core::event::AgentEvent],
        ) -> Result<Vec<CoreInteractionTerminalPublicationReceipt>, CoreExecutorError> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            assert_ne!(call, 1, "synthetic public publication callback panic");
            events
                .iter()
                .enumerate()
                .map(|(index, event)| {
                    CoreInteractionTerminalPublicationReceipt::try_new(
                        event,
                        call as u64 * 100 + index as u64,
                    )
                })
                .collect()
        }
    }

    fn seed_dispatch_attached_authority(
        driver: &mut DriverEntry,
        session_id: &SessionId,
        runtime_id: &LogicalRuntimeId,
    ) {
        let epoch_id =
            crate::meerkat_machine::dsl::RuntimeEpochId::from("dispatch-test-epoch".to_string());
        let mut authority = crate::meerkat_machine::dsl_authority::new_registered_authority_id(
            crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
            epoch_id.clone(),
        )
        .expect("register dispatch test authority");
        crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
            &mut authority,
            crate::meerkat_machine::dsl::MeerkatMachineInput::PrepareBindings {
                agent_runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from(
                    runtime_id.to_string(),
                ),
                fence_token: crate::meerkat_machine::dsl::FenceToken::from(31),
                generation: Some(crate::meerkat_machine::dsl::Generation::from(7)),
                runtime_epoch_id: Some(epoch_id),
                session_id: crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
                residency_owner: crate::meerkat_machine::dsl::SessionResidencyOwner::Session,
            },
        )
        .expect("attach dispatch test authority");
        *driver
            .shared_dsl_authority()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = authority;
        driver.set_control_projection(crate::RuntimeState::Attached, None, None);
    }

    async fn dispatch_test_driver(
        runtime_id: &LogicalRuntimeId,
        session_id: &SessionId,
        labels: &[&str],
    ) -> (SharedDriver, Vec<InputId>) {
        let mut driver = DriverEntry::Ephemeral(EphemeralRuntimeDriver::new(runtime_id.clone()));
        seed_dispatch_attached_authority(&mut driver, session_id, runtime_id);
        let mut input_ids = Vec::with_capacity(labels.len());
        for label in labels {
            let interaction_uuid = meerkat_core::time_compat::new_uuid_v7();
            let input = crate::mob_adapter::create_tracked_flow_step_input(
                label,
                ContentInput::Text((*label).to_string()),
                "dispatch-liveness-flow",
                None,
                &interaction_uuid.to_string(),
            )
            .expect("construct directed dispatch input");
            input_ids.push(input.id().clone());
            assert!(
                driver
                    .as_driver_mut()
                    .accept_input(input)
                    .await
                    .expect("accept directed dispatch input")
                    .is_accepted()
            );
        }
        {
            let authority_handle = driver.shared_dsl_authority();
            let mut authority = authority_handle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                &mut *authority,
                crate::meerkat_machine::dsl::MeerkatMachineInput::Retire {
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
                },
            )
            .expect("retire dispatch test authority after input admission");
        }
        driver.set_control_projection(crate::RuntimeState::Retired, None, None);
        (Arc::new(crate::tokio::sync::Mutex::new(driver)), input_ids)
    }

    async fn commit_dispatch_outbox(
        driver: &SharedDriver,
        input_id: &InputId,
        reason: &str,
        abandon_active_inputs: bool,
    ) {
        let mut driver = driver.lock().await;
        let prepared = driver
            .prepare_sole_runless_runtime_termination(input_id, reason.to_string())
            .expect("prepare exact dispatch outbox");
        if abandon_active_inputs {
            driver
                .abandon_pending_inputs(crate::input_state::InputAbandonReason::Retired)
                .await
                .expect("abandon dispatch inputs before committing terminal outbox");
        }
        assert_eq!(
            DriverEntry::commit_prepared_sole_runless_termination(prepared),
            Some(input_id.clone())
        );
    }

    async fn seed_durable_attached_archive_authority(
        store: &dyn crate::store::RuntimeStore,
        session_id: &SessionId,
    ) {
        let runtime_id = LogicalRuntimeId::for_session(session_id);
        store
            .commit_machine_lifecycle(
                &runtime_id,
                crate::store::MachineLifecycleCommit::new_with_binding(
                    RuntimeState::Attached,
                    crate::store::MachineLifecycleBindingFacts::new(
                        Some(runtime_id.0.clone()),
                        Some(1),
                        Some(1),
                        Some("archive-fixture-epoch".to_string()),
                    ),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                &[],
            )
            .await
            .expect("seed durable attached archive authority");
    }

    fn assert_dispatch_outboxes_published(driver: &DriverEntry, expected: usize) {
        let published = driver
            .as_driver()
            .stored_input_states_snapshot()
            .expect("snapshot dispatch test outboxes")
            .into_iter()
            .filter_map(|stored| stored.state.interaction_terminal_outbox)
            .filter(|outbox| {
                matches!(
                    outbox.phase,
                    InteractionTerminalOutboxPhase::Published { .. }
                )
            })
            .count();
        assert_eq!(published, expected);
    }

    #[tokio::test]
    async fn runless_publication_generation_covers_commit_before_slot_removal() {
        let machine = MeerkatMachine::ephemeral();
        let runtime_id = LogicalRuntimeId::new("runless-publication-high-water");
        let session_id = SessionId::new();
        let (driver, input_ids) =
            dispatch_test_driver(&runtime_id, &session_id, &["first", "second"]).await;
        let completions = Arc::new(crate::tokio::sync::Mutex::new(
            crate::completion::CompletionRegistry::new(),
        ));
        let mutation_gate = SessionMutationGate::new(None);
        let first_entered = Arc::new(crate::tokio::sync::Notify::new());
        let release_first = Arc::new(crate::tokio::sync::Notify::new());
        let first_returning = Arc::new(crate::tokio::sync::Notify::new());
        let publisher = Arc::new(GatedDispatchPublisher {
            calls: AtomicUsize::new(0),
            batches: StdMutex::new(Vec::new()),
            first_entered: Arc::clone(&first_entered),
            release_first: Arc::clone(&release_first),
            first_returning: Arc::clone(&first_returning),
        });

        let first_guard = mutation_gate
            .lock_settled(SettledGateWait::TestFixture)
            .await;
        commit_dispatch_outbox(&driver, &input_ids[0], "first generation", true).await;
        let (first_result, start) = machine
            .prepare_runless_terminal_publication_dispatch(
                &driver,
                &completions,
                &mutation_gate,
                publisher.clone(),
            )
            .expect("install first exact dispatch");
        drop(first_guard);
        start
            .expect("new dispatch returns a post-M start permit")
            .send(())
            .expect("start exact dispatch");
        crate::tokio::time::timeout(std::time::Duration::from_secs(5), first_entered.notified())
            .await
            .expect("first callback enters after M is released");

        let second_guard = crate::tokio::time::timeout(
            std::time::Duration::from_secs(1),
            mutation_gate.lock_settled(SettledGateWait::TestFixture),
        )
        .await
        .expect("wedged public callback must not retain M");
        let timed_out = machine
            .await_runless_terminal_publication_dispatch(
                &runtime_id,
                first_result,
                Some(
                    meerkat_core::time_compat::Instant::now()
                        + std::time::Duration::from_millis(10),
                ),
            )
            .await;
        assert!(matches!(
            timed_out,
            Err(RuntimeDriverError::RuntimeTerminalPublicationInProgress { .. })
        ));

        release_first.notify_one();
        crate::tokio::time::timeout(
            std::time::Duration::from_secs(1),
            first_returning.notified(),
        )
        .await
        .expect("first callback returns while final M reconciliation is fenced");
        commit_dispatch_outbox(&driver, &input_ids[1], "second generation", false).await;
        let (joined_result, joined_start) = machine
            .prepare_runless_terminal_publication_dispatch(
                &driver,
                &completions,
                &mutation_gate,
                publisher.clone(),
            )
            .expect("second commit joins exact dispatch and advances high-water");
        assert!(joined_start.is_none());
        assert_eq!(
            publisher.calls.load(Ordering::SeqCst),
            1,
            "join must not mint a second callback authority while the first is pending"
        );
        drop(second_guard);

        machine
            .await_runless_terminal_publication_dispatch(&runtime_id, joined_result, None)
            .await
            .expect("generation loop must publish the post-scan commit before success");
        assert_eq!(publisher.calls.load(Ordering::SeqCst), 2);
        {
            let driver = driver.lock().await;
            assert_dispatch_outboxes_published(&driver, 2);
        }
    }

    #[tokio::test]
    async fn runless_publication_panic_clears_slot_and_cold_authority_reissues() {
        let machine = MeerkatMachine::ephemeral();
        let runtime_id = LogicalRuntimeId::new("runless-publication-panic-retry");
        let session_id = SessionId::new();
        let (driver, input_ids) =
            dispatch_test_driver(&runtime_id, &session_id, &["panic-retry"]).await;
        let completions = Arc::new(crate::tokio::sync::Mutex::new(
            crate::completion::CompletionRegistry::new(),
        ));
        let mutation_gate = SessionMutationGate::new(None);
        let publisher = Arc::new(PanicOnceDispatchPublisher {
            calls: AtomicUsize::new(0),
        });

        let guard = mutation_gate
            .lock_settled(SettledGateWait::TestFixture)
            .await;
        commit_dispatch_outbox(&driver, &input_ids[0], "panic remains durable", true).await;
        let (first_result, start) = machine
            .prepare_runless_terminal_publication_dispatch(
                &driver,
                &completions,
                &mutation_gate,
                publisher.clone(),
            )
            .expect("install panic dispatch");
        drop(guard);
        start
            .expect("first start permit")
            .send(())
            .expect("start panic dispatch");
        let first = machine
            .await_runless_terminal_publication_dispatch(&runtime_id, first_result, None)
            .await
            .expect_err("panic must surface as a typed internal failure");
        assert!(
            first.to_string().contains("callback panicked"),
            "unexpected first dispatch error: {first:?}"
        );
        {
            let driver = driver.lock().await;
            assert_dispatch_outboxes_published(&driver, 0);
        }

        let cold_machine = MeerkatMachine::ephemeral();
        let retry_guard = mutation_gate
            .lock_settled(SettledGateWait::TestFixture)
            .await;
        let (retry_result, retry_start) = cold_machine
            .prepare_runless_terminal_publication_dispatch(
                &driver,
                &completions,
                &mutation_gate,
                publisher.clone(),
            )
            .expect("panic cleanup must remove the poisoned process slot");
        drop(retry_guard);
        retry_start
            .expect("cold authority must install its own process dispatch")
            .send(())
            .expect("start durable retry");
        cold_machine
            .await_runless_terminal_publication_dispatch(&runtime_id, retry_result, None)
            .await
            .expect("cold authority reissues the durable outbox after panic");
        assert_eq!(publisher.calls.load(Ordering::SeqCst), 2);
        {
            let driver = driver.lock().await;
            assert_dispatch_outboxes_published(&driver, 1);
        }

        let cleanup_probe_guard = mutation_gate
            .lock_settled(SettledGateWait::TestFixture)
            .await;
        let (cleanup_probe, cleanup_probe_start) = machine
            .prepare_runless_terminal_publication_dispatch(
                &driver,
                &completions,
                &mutation_gate,
                publisher.clone(),
            )
            .expect("panicking process dispatch must remove its poisoned slot");
        drop(cleanup_probe_guard);
        cleanup_probe_start
            .expect("original machine must install a fresh slot after panic cleanup")
            .send(())
            .expect("start panic cleanup probe");
        machine
            .await_runless_terminal_publication_dispatch(&runtime_id, cleanup_probe, None)
            .await
            .expect("published durable authority makes the fresh probe a no-op");
        assert_eq!(
            publisher.calls.load(Ordering::SeqCst),
            2,
            "already-published durable authority must not duplicate the callback"
        );
    }

    #[tokio::test]
    async fn attached_archive_publication_releases_m_and_retries_join_exact_dispatch() {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        let entered = Arc::new(crate::tokio::sync::Notify::new());
        let release = Arc::new(crate::tokio::sync::Notify::new());
        let returning = Arc::new(crate::tokio::sync::Notify::new());
        let publisher = Arc::new(GatedDispatchPublisher {
            calls: AtomicUsize::new(0),
            batches: StdMutex::new(Vec::new()),
            first_entered: Arc::clone(&entered),
            release_first: Arc::clone(&release),
            first_returning: Arc::clone(&returning),
        });
        let publisher_handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle> =
            publisher.clone();
        let mut prepared = machine
            .prepare_session_materialization(session_id.clone())
            .await
            .expect("prepare attached archive fixture");
        crate::begin_session_runtime_actor_materialization(prepared.bindings())
            .expect("claim attached archive actor construction")
            .commit()
            .expect("record attached archive actor materialization");
        let executor_publication = Arc::clone(&publisher_handle);
        let pending = match prepared
            .ensure_executor_attachment(move |_witness| {
                Box::new(PublicationHandleExecutor {
                    publication_handle: Arc::clone(&executor_publication),
                })
            })
            .await
            .expect("attach public archive publication capability")
        {
            super::super::EnsureRuntimeExecutorAttachment::Pending(pending) => pending,
            super::super::EnsureRuntimeExecutorAttachment::Existing(witness) => {
                panic!("fresh archive fixture reused {witness:?}")
            }
        };
        pending
            .commit()
            .await
            .expect("commit attached archive executor");

        let interaction_uuid = meerkat_core::time_compat::new_uuid_v7();
        let input = crate::mob_adapter::create_tracked_flow_step_input(
            "attached-archive-publication",
            ContentInput::Text("pending attached archive work".to_string()),
            "attached-archive-flow",
            None,
            &interaction_uuid.to_string(),
        )
        .expect("construct attached archive directed input");
        let input_id = input.id().clone();
        assert!(
            machine
                .accept_input_without_wake(&session_id, input)
                .await
                .expect("admit attached archive directed input")
                .is_accepted()
        );
        let driver = machine
            .sessions
            .read()
            .await
            .get(&session_id)
            .map(|entry| Arc::clone(&entry.driver))
            .expect("attached archive driver remains registered");
        commit_dispatch_outbox(&driver, &input_id, "attached archive", true).await;

        let first_lease = machine
            .prepare_session_archive_lease(&session_id)
            .await
            .expect("prepare first attached archive lease")
            .expect("attached archive lease must exist");
        let first_started = meerkat_core::time_compat::Instant::now();
        let first_error = machine
            .retire_session_with_archive_lease_before(
                first_lease,
                first_started + meerkat_core::time_compat::Duration::from_millis(150),
            )
            .await
            .expect_err("wedged attached publication must respect the caller deadline");
        assert!(
            matches!(
                first_error,
                RuntimeControlPlaneError::RetirementInProgress {
                    ref runtime_id,
                    ref stage,
                } if runtime_id == &LogicalRuntimeId::for_session(&session_id)
                    && stage == "terminal_publication"
            ),
            "unexpected first archive error: {first_error:?}"
        );
        assert!(
            first_started.elapsed() < meerkat_core::time_compat::Duration::from_secs(1),
            "archive caller must not wait for a wedged custom publisher"
        );
        assert_eq!(publisher.calls.load(Ordering::SeqCst), 1);

        let probe = crate::tokio::time::timeout(
            std::time::Duration::from_secs(1),
            machine.prepare_session_archive_lease(&session_id),
        )
        .await
        .expect("publication wait must release the machine mutation lease")
        .expect("archive lease probe should remain valid")
        .expect("runtime remains registered while publication is pending");
        drop(probe);

        let retry_lease = machine
            .prepare_session_archive_lease(&session_id)
            .await
            .expect("prepare retry attached archive lease")
            .expect("retry archive lease must exist");
        let retry_error = machine
            .retire_session_with_archive_lease_before(
                retry_lease,
                meerkat_core::time_compat::Instant::now()
                    + meerkat_core::time_compat::Duration::from_millis(150),
            )
            .await
            .expect_err("same-process retry must join the retained publication dispatch");
        assert!(matches!(
            retry_error,
            RuntimeControlPlaneError::RetirementInProgress { ref stage, .. }
                if stage == "terminal_publication"
        ));
        assert_eq!(
            publisher.calls.load(Ordering::SeqCst),
            1,
            "retry must not invoke the exact publication capability twice"
        );

        release.notify_waiters();
        let final_lease = machine
            .prepare_session_archive_lease(&session_id)
            .await
            .expect("prepare converging attached archive lease")
            .expect("converging archive lease must exist");
        machine
            .retire_session_with_archive_lease_before(
                final_lease,
                meerkat_core::time_compat::Instant::now()
                    + meerkat_core::time_compat::Duration::from_secs(2),
            )
            .await
            .expect("released attached publication must converge archive retirement");
        assert_eq!(
            publisher.calls.load(Ordering::SeqCst),
            1,
            "successful retry must preserve one exact callback"
        );
        let driver = driver.lock().await;
        assert_dispatch_outboxes_published(&driver, 1);
        assert_eq!(
            driver.runtime_id(),
            &runtime_id,
            "archive must retain the exact runtime identity"
        );
    }

    #[tokio::test]
    async fn stored_only_archive_publication_releases_m_and_retries_join_exact_dispatch() {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        let runtime_id = LogicalRuntimeId::for_session(&session_id);
        let entered = Arc::new(crate::tokio::sync::Notify::new());
        let release = Arc::new(crate::tokio::sync::Notify::new());
        let returning = Arc::new(crate::tokio::sync::Notify::new());
        let publisher = Arc::new(GatedDispatchPublisher {
            calls: AtomicUsize::new(0),
            batches: StdMutex::new(Vec::new()),
            first_entered: Arc::clone(&entered),
            release_first: Arc::clone(&release),
            first_returning: Arc::clone(&returning),
        });
        let publisher_handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle> =
            publisher.clone();

        let mut prepared = machine
            .prepare_session_materialization(session_id.clone())
            .await
            .expect("prepare stored-only archive fixture");
        crate::begin_session_runtime_actor_materialization(prepared.bindings())
            .expect("claim stored-only archive actor construction")
            .commit()
            .expect("record stored-only archive actor materialization");
        let pending = match prepared
            .ensure_executor_attachment(|_witness| Box::new(NoPublicationHandleExecutor))
            .await
            .expect("attach executor without a publication capability")
        {
            super::super::EnsureRuntimeExecutorAttachment::Pending(pending) => pending,
            super::super::EnsureRuntimeExecutorAttachment::Existing(witness) => {
                panic!("fresh stored-only archive fixture reused {witness:?}")
            }
        };
        pending
            .commit()
            .await
            .expect("commit stored-only archive executor");
        drop(prepared);

        let interaction_uuid = meerkat_core::time_compat::new_uuid_v7();
        let input = crate::mob_adapter::create_tracked_flow_step_input(
            "stored-only-archive-publication",
            ContentInput::Text("pending stored-only archive work".to_string()),
            "stored-only-archive-flow",
            None,
            &interaction_uuid.to_string(),
        )
        .expect("construct stored-only archive directed input");
        let input_id = input.id().clone();
        let driver = machine
            .sessions
            .read()
            .await
            .get(&session_id)
            .map(|entry| Arc::clone(&entry.driver))
            .expect("stored-only archive driver remains registered");
        assert!(
            driver
                .lock()
                .await
                .as_driver_mut()
                .accept_input(input)
                .await
                .expect("restore previously admitted stored-only archive input")
                .is_accepted()
        );
        {
            let mut driver = driver.lock().await;
            let authority_handle = driver.shared_dsl_authority();
            let mut authority = authority_handle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                &mut *authority,
                crate::meerkat_machine::dsl::MeerkatMachineInput::Retire {
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                },
            )
            .expect("restore committed retired lifecycle for stored-only archive");
            drop(authority);
            driver.set_control_projection(crate::RuntimeState::Retired, None, None);
        }
        commit_dispatch_outbox(&driver, &input_id, "stored-only archive", true).await;

        let first_lease = machine
            .prepare_session_archive_lease(&session_id)
            .await
            .expect("prepare first stored-only archive lease")
            .expect("stored-only archive lease must exist");
        assert!(
            machine
                .session_archive_lease_has_pending_terminals(&first_lease)
                .await
                .expect("observe committed stored-only terminal carrier")
        );
        let first_started = meerkat_core::time_compat::Instant::now();
        let first_error = machine
            .converge_session_archive_lease_terminals_before(
                first_lease,
                Some(Arc::clone(&publisher_handle)),
                first_started + meerkat_core::time_compat::Duration::from_millis(150),
            )
            .await
            .expect_err("wedged stored-only publication must respect the caller deadline");
        assert!(
            matches!(
                first_error,
                RuntimeControlPlaneError::RetirementInProgress {
                    ref runtime_id,
                    ref stage,
                } if runtime_id == &LogicalRuntimeId::for_session(&session_id)
                    && stage == "terminal_publication"
            ),
            "unexpected first stored-only archive error: {first_error:?}"
        );
        assert!(
            first_started.elapsed() < meerkat_core::time_compat::Duration::from_secs(1),
            "stored-only archive caller must not wait for a wedged custom publisher"
        );
        assert_eq!(publisher.calls.load(Ordering::SeqCst), 1);

        let probe = crate::tokio::time::timeout(
            std::time::Duration::from_secs(1),
            machine.prepare_session_archive_lease(&session_id),
        )
        .await
        .expect("stored-only publication wait must release the machine mutation lease")
        .expect("stored-only archive lease probe should remain valid")
        .expect("stored-only runtime remains registered while publication is pending");
        drop(probe);

        let retry_lease = machine
            .prepare_session_archive_lease(&session_id)
            .await
            .expect("prepare retry stored-only archive lease")
            .expect("retry stored-only archive lease must exist");
        let retry_error = machine
            .converge_session_archive_lease_terminals_before(
                retry_lease,
                Some(Arc::clone(&publisher_handle)),
                meerkat_core::time_compat::Instant::now()
                    + meerkat_core::time_compat::Duration::from_millis(150),
            )
            .await
            .expect_err("same-process retry must join the retained stored-only dispatch");
        assert!(matches!(
            retry_error,
            RuntimeControlPlaneError::RetirementInProgress { ref stage, .. }
                if stage == "terminal_publication"
        ));
        assert_eq!(
            publisher.calls.load(Ordering::SeqCst),
            1,
            "stored-only retry must not invoke the exact publication capability twice"
        );

        release.notify_waiters();
        let final_lease = machine
            .prepare_session_archive_lease(&session_id)
            .await
            .expect("prepare converging stored-only archive lease")
            .expect("converging stored-only archive lease must exist");
        machine
            .converge_session_archive_lease_terminals_before(
                final_lease,
                Some(publisher_handle),
                meerkat_core::time_compat::Instant::now()
                    + meerkat_core::time_compat::Duration::from_secs(2),
            )
            .await
            .expect("released stored-only publication must converge");
        assert_eq!(
            publisher.calls.load(Ordering::SeqCst),
            1,
            "successful stored-only retry must preserve one exact callback"
        );
        let driver = driver.lock().await;
        assert_dispatch_outboxes_published(&driver, 1);
        assert_eq!(
            driver.runtime_id(),
            &runtime_id,
            "stored-only archive must retain the exact runtime identity"
        );
    }

    #[tokio::test]
    async fn archive_lease_preparation_deadline_does_not_cancel_wedged_store_read() {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let session_id = SessionId::new();
        seed_durable_attached_archive_authority(store.as_ref(), &session_id).await;

        let entered = Arc::new(crate::tokio::sync::Notify::new());
        let release = Arc::new(crate::tokio::sync::Notify::new());
        let baseline_load_calls = store.machine_lifecycle_load_calls();
        let expired = MeerkatMachine::persistent(
            store.clone(),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine");
        let expired_error = match expired
            .prepare_session_archive_lease_before(
                &session_id,
                meerkat_core::time_compat::Instant::now(),
            )
            .await
        {
            Ok(_) => panic!("an expired archive budget must fail before spawning preparation"),
            Err(error) => error,
        };
        assert!(matches!(
            expired_error,
            RuntimeControlPlaneError::RetirementInProgress { ref stage, .. }
                if stage == "archive_lease_preparation"
        ));
        assert_eq!(
            store.machine_lifecycle_load_calls(),
            baseline_load_calls,
            "zero-budget retry must not issue or queue mutable RuntimeStore work"
        );
        drop(expired);
        store.block_next_machine_lifecycle_load(Arc::clone(&entered), Arc::clone(&release));
        let restarted = Arc::new(
            MeerkatMachine::persistent(
                store.clone(),
                Arc::new(meerkat_store::MemoryBlobStore::new()),
            )
            .expect("persistent machine"),
        );
        let first_machine = Arc::clone(&restarted);
        let first_session_id = session_id.clone();
        let first_prepare = crate::tokio::spawn(async move {
            first_machine
                .prepare_session_archive_lease_before(
                    &first_session_id,
                    meerkat_core::time_compat::Instant::now()
                        + meerkat_core::time_compat::Duration::from_millis(100),
                )
                .await
        });
        crate::tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
            .await
            .expect("the wedged RuntimeStore read should start");
        let registration_probe = crate::tokio::time::timeout(
            std::time::Duration::from_secs(1),
            restarted.lock_session_registration_transaction(&session_id),
        )
        .await
        .expect("wedged RuntimeStore preparation must not retain registration transaction T");
        drop(registration_probe);
        let mut followers = Vec::new();
        for _ in 0..4 {
            let follower_machine = Arc::clone(&restarted);
            let follower_session_id = session_id.clone();
            followers.push(crate::tokio::spawn(async move {
                follower_machine
                    .prepare_session_archive_lease_before(
                        &follower_session_id,
                        meerkat_core::time_compat::Instant::now()
                            + meerkat_core::time_compat::Duration::from_millis(100),
                    )
                    .await
            }));
        }
        let first_error = match first_prepare
            .await
            .expect("deadline-aware archive preparation task must join")
        {
            Ok(_) => panic!("wedged RuntimeStore read must return typed pending"),
            Err(error) => error,
        };
        assert!(matches!(
            first_error,
            RuntimeControlPlaneError::RetirementInProgress { ref stage, .. }
                if stage == "archive_lease_preparation"
        ));
        for follower in followers {
            let follower_error = match follower
                .await
                .expect("archive preparation follower task must join")
            {
                Ok(_) => panic!("followers must share the wedged leader deadline outcome"),
                Err(error) => error,
            };
            assert!(matches!(
                follower_error,
                RuntimeControlPlaneError::RetirementInProgress { ref stage, .. }
                    if stage == "archive_lease_preparation"
            ));
        }
        assert_eq!(
            store.machine_lifecycle_load_calls(),
            baseline_load_calls + 1,
            "bounded retries must join one exact process-owned RuntimeStore read"
        );

        release.notify_waiters();
        let lease = restarted
            .prepare_session_archive_lease_before(
                &session_id,
                meerkat_core::time_compat::Instant::now()
                    + meerkat_core::time_compat::Duration::from_secs(2),
            )
            .await
            .expect("retry must proceed after the process-owned store read completes")
            .expect("durable runtime authority must still yield an archive lease");
        drop(lease);
    }

    #[tokio::test]
    async fn archive_lease_preparation_panic_clears_singleflight_for_retry() {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let session_id = SessionId::new();
        seed_durable_attached_archive_authority(store.as_ref(), &session_id).await;

        let restarted = MeerkatMachine::persistent(
            store.clone(),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine");
        let baseline_load_calls = store.machine_lifecycle_load_calls();
        store.panic_next_machine_lifecycle_load();
        let panic_error = match restarted
            .prepare_session_archive_lease_before(
                &session_id,
                meerkat_core::time_compat::Instant::now()
                    + meerkat_core::time_compat::Duration::from_secs(2),
            )
            .await
        {
            Ok(_) => panic!("panicking RuntimeStore preparation must return a typed error"),
            Err(error) => error,
        };
        assert!(
            matches!(
                panic_error,
                RuntimeControlPlaneError::Internal(ref detail)
                    if detail.contains("archive lease preparation panicked")
            ),
            "unexpected archive preparation panic result: {panic_error:?}"
        );
        assert!(
            !restarted
                .pending_session_archive_lease_preparations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains_key(&session_id),
            "panicking preparation must remove its exact single-flight slot"
        );
        assert_eq!(
            store.machine_lifecycle_load_calls(),
            baseline_load_calls + 1,
            "the panicking leader must issue exactly one lifecycle load"
        );

        let lease = restarted
            .prepare_session_archive_lease_before(
                &session_id,
                meerkat_core::time_compat::Instant::now()
                    + meerkat_core::time_compat::Duration::from_secs(2),
            )
            .await
            .expect("retry must reissue after panic cleanup")
            .expect("durable runtime authority must survive preparation panic");
        assert_eq!(
            store.machine_lifecycle_load_calls(),
            baseline_load_calls + 2,
            "retry must issue one fresh lifecycle load after exact slot cleanup"
        );
        drop(lease);
    }

    #[tokio::test]
    async fn archive_retry_joins_before_wedged_publication_receipt_cas() {
        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let machine = Arc::new(
            MeerkatMachine::persistent(
                store.clone(),
                Arc::new(meerkat_store::MemoryBlobStore::new()),
            )
            .expect("persistent machine"),
        );
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register receipt-CAS archive fixture");
        let driver = machine
            .sessions
            .read()
            .await
            .get(&session_id)
            .map(|entry| Arc::clone(&entry.driver))
            .expect("receipt-CAS driver remains registered");
        let input = crate::mob_adapter::create_tracked_flow_step_input(
            "archive-receipt-cas",
            ContentInput::Text("terminal awaiting durable receipt CAS".to_string()),
            "archive-receipt-cas-flow",
            None,
            &meerkat_core::time_compat::new_uuid_v7().to_string(),
        )
        .expect("construct receipt-CAS directed input");
        let input_id = input.id().clone();
        {
            let mut driver = driver.lock().await;
            seed_dispatch_attached_authority(
                &mut driver,
                &session_id,
                &LogicalRuntimeId::for_session(&session_id),
            );
        }
        assert!(
            driver
                .lock()
                .await
                .as_driver_mut()
                .accept_input(input)
                .await
                .expect("admit receipt-CAS directed input")
                .is_accepted()
        );
        {
            let mut driver = driver.lock().await;
            let authority_handle = driver.shared_dsl_authority();
            let mut authority = authority_handle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                &mut *authority,
                crate::meerkat_machine::dsl::MeerkatMachineInput::Retire {
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                },
            )
            .expect("restore retired receipt-CAS lifecycle");
            drop(authority);
            driver.set_control_projection(crate::RuntimeState::Retired, None, None);
        }
        commit_dispatch_outbox(&driver, &input_id, "archive receipt CAS", true).await;

        let entered = Arc::new(crate::tokio::sync::Notify::new());
        let release = Arc::new(crate::tokio::sync::Notify::new());
        store.block_next_input_state_batch_cas_before_mutation(
            Arc::clone(&entered),
            Arc::clone(&release),
        );
        let publisher = Arc::new(CountingDispatchPublisher {
            calls: AtomicUsize::new(0),
        });
        let first_lease = machine
            .prepare_session_archive_lease(&session_id)
            .await
            .expect("prepare first receipt-CAS archive lease")
            .expect("receipt-CAS archive lease must exist");
        let first_machine = Arc::clone(&machine);
        let first_publisher = publisher.clone();
        let first = crate::tokio::spawn(async move {
            first_machine
                .converge_session_archive_lease_terminals_before(
                    first_lease,
                    Some(first_publisher),
                    meerkat_core::time_compat::Instant::now()
                        + meerkat_core::time_compat::Duration::from_secs(5),
                )
                .await
        });
        crate::tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
            .await
            .expect("the publication receipt CAS should start and wedge");

        let retry_lease = machine
            .prepare_session_archive_lease(&session_id)
            .await
            .expect("prepare retry while receipt CAS is wedged")
            .expect("receipt-CAS retry lease must exist");
        assert!(
            machine.session_archive_lease_has_pending_terminal_dispatch(&retry_lease),
            "retry must observe the exact process slot without locking the wedged driver"
        );
        let retry_error = machine
            .converge_session_archive_lease_terminals_before(
                retry_lease,
                None,
                meerkat_core::time_compat::Instant::now()
                    + meerkat_core::time_compat::Duration::from_millis(100),
            )
            .await
            .expect_err("retry acknowledgement must remain bounded while receipt CAS is wedged");
        assert!(matches!(
            retry_error,
            RuntimeControlPlaneError::RetirementInProgress { ref stage, .. }
                if stage == "terminal_publication"
        ));
        let probe = crate::tokio::time::timeout(
            std::time::Duration::from_secs(1),
            machine.prepare_session_archive_lease(&session_id),
        )
        .await
        .expect("wedged receipt CAS retry must not retain M")
        .expect("archive lease probe must remain valid")
        .expect("receipt-CAS runtime remains registered");
        drop(probe);

        release.notify_waiters();
        crate::tokio::time::timeout(std::time::Duration::from_secs(10), first)
            .await
            .expect("receipt-CAS convergence task must finish after its release")
            .expect("receipt-CAS convergence task must join")
            .expect("released receipt CAS must converge");
        assert_eq!(publisher.calls.load(Ordering::SeqCst), 1);
        let stored = crate::store::RuntimeStore::load_input_state(
            store.as_ref(),
            &LogicalRuntimeId::for_session(&session_id),
            &input_id,
        )
        .await
        .expect("load durably published receipt-CAS input")
        .expect("receipt-CAS input must remain durably addressable");
        assert!(matches!(
            stored
                .state
                .interaction_terminal_outbox
                .map(|outbox| outbox.phase),
            Some(InteractionTerminalOutboxPhase::Published { .. })
        ));
    }

    #[tokio::test]
    async fn pending_stored_only_terminal_fences_successor_actor_materialization() {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register cold stored-only runtime fixture");
        let driver = machine
            .sessions
            .read()
            .await
            .get(&session_id)
            .map(|entry| Arc::clone(&entry.driver))
            .expect("cold stored-only driver remains registered");
        let input = crate::mob_adapter::create_tracked_flow_step_input(
            "stored-only-successor-fence",
            ContentInput::Text("terminal pending before successor revival".to_string()),
            "stored-only-successor-flow",
            None,
            &meerkat_core::time_compat::new_uuid_v7().to_string(),
        )
        .expect("construct stored-only successor-fence input");
        let input_id = input.id().clone();
        {
            let mut driver = driver.lock().await;
            seed_dispatch_attached_authority(
                &mut driver,
                &session_id,
                &LogicalRuntimeId::for_session(&session_id),
            );
        }
        assert!(
            driver
                .lock()
                .await
                .as_driver_mut()
                .accept_input(input)
                .await
                .expect("admit stored-only successor-fence input")
                .is_accepted()
        );
        {
            let mut driver = driver.lock().await;
            let authority_handle = driver.shared_dsl_authority();
            let mut authority = authority_handle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                &mut *authority,
                crate::meerkat_machine::dsl::MeerkatMachineInput::Retire {
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                },
            )
            .expect("restore retired stored-only successor-fence lifecycle");
            drop(authority);
            driver.set_control_projection(crate::RuntimeState::Retired, None, None);
        }
        commit_dispatch_outbox(&driver, &input_id, "stored-only successor fence", true).await;

        let error = machine
            .prepare_session_materialization(session_id.clone())
            .await
            .expect_err("pending predecessor terminal must fence actor B materialization");
        assert!(
            error
                .to_string()
                .to_ascii_lowercase()
                .contains("runtime terminal publication remains in progress"),
            "unexpected successor-fence error: {error:?}"
        );

        let publisher = Arc::new(CountingDispatchPublisher {
            calls: AtomicUsize::new(0),
        });
        let lease = machine
            .prepare_session_archive_lease(&session_id)
            .await
            .expect("prepare exact stored-only convergence lease")
            .expect("stored-only successor-fence lease remains present");
        machine
            .converge_session_archive_lease_terminals_before(
                lease,
                Some(publisher.clone()),
                meerkat_core::time_compat::Instant::now()
                    + meerkat_core::time_compat::Duration::from_secs(2),
            )
            .await
            .expect("predecessor terminal must converge before successor materialization");
        assert_eq!(publisher.calls.load(Ordering::SeqCst), 1);

        machine
            .unregister_session(&session_id)
            .await
            .expect("remove the retired predecessor only after exact receipt convergence");
        let mut prepared = machine
            .prepare_session_materialization(session_id)
            .await
            .expect("actor B materialization may proceed after exact receipt convergence");
        prepared
            .rollback_now()
            .await
            .expect("rollback successor-fence test materialization");
    }

    #[tokio::test]
    async fn attached_actor_recovery_replaces_machine_retained_publication_handle_exactly() {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        let actor_a = Arc::new(CountingDispatchPublisher {
            calls: AtomicUsize::new(0),
        });
        let actor_b = Arc::new(CountingDispatchPublisher {
            calls: AtomicUsize::new(0),
        });
        let mut prepared = machine
            .prepare_session_materialization(session_id.clone())
            .await
            .expect("prepare actor A materialization");
        crate::begin_session_runtime_actor_materialization(prepared.bindings())
            .expect("claim actor A construction")
            .commit()
            .expect("record actor A materialization");
        let actor_a_handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle> =
            actor_a.clone();
        let actor_a_factory_handle = Arc::clone(&actor_a_handle);
        let pending = match prepared
            .ensure_executor_attachment(move |_witness| {
                Box::new(PublicationHandleExecutor {
                    publication_handle: Arc::clone(&actor_a_factory_handle),
                })
            })
            .await
            .expect("attach actor A executor")
        {
            super::super::EnsureRuntimeExecutorAttachment::Pending(pending) => pending,
            super::super::EnsureRuntimeExecutorAttachment::Existing(witness) => {
                panic!("fresh publication fixture reused {witness:?}")
            }
        };
        let attachment = pending.commit().await.expect("commit actor A attachment");

        let mut recovery = machine
            .prepare_attached_session_actor_recovery(&attachment)
            .await
            .expect("open actor B recovery under exact attachment M");
        crate::begin_session_runtime_actor_materialization(recovery.bindings())
            .expect("claim actor B construction")
            .commit()
            .expect("record actor B materialization");
        let actor_b_handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle> =
            actor_b.clone();
        recovery
            .replace_publication_handle_for_recovered_actor(actor_b_handle)
            .await
            .expect("replace retained publication capability before releasing M");
        recovery
            .commit_actor()
            .expect("commit actor B under the unchanged executor attachment");

        let retained = machine
            .sessions
            .read()
            .await
            .get(&session_id)
            .and_then(RuntimeSessionEntry::publication_handle)
            .expect("machine retains actor B publication handle");
        let event = meerkat_core::event::AgentEvent::InteractionComplete {
            interaction_id: meerkat_core::interaction::InteractionId(
                meerkat_core::time_compat::new_uuid_v7(),
            ),
            result: "actor B exact retained handle".to_string(),
            structured_output: None,
        };
        retained
            .publish_interaction_terminals(std::slice::from_ref(&event))
            .await
            .expect("machine-retained actor B capability publishes");
        assert_eq!(actor_a.calls.load(Ordering::SeqCst), 0);
        assert_eq!(actor_b.calls.load(Ordering::SeqCst), 1);

        actor_a_handle
            .publish_interaction_terminals(std::slice::from_ref(&event))
            .await
            .expect("detached actor A fixture remains a distinct capability");
        assert_eq!(actor_a.calls.load(Ordering::SeqCst), 1);
        assert_eq!(actor_b.calls.load(Ordering::SeqCst), 1);
    }

    /// Row #45 gate: control-plane not-found must map to the dedicated
    /// `RuntimeDriverError::NotFound` carrying the runtime id, NOT to
    /// `NotReady { state: Destroyed }` (which conflates never-existed/absent
    /// with a torn-down lifecycle).
    #[test]
    fn control_plane_not_found_maps_to_driver_not_found() {
        let runtime_id = LogicalRuntimeId("missing-runtime".to_string());
        let mapped = MeerkatMachine::driver_error_from_control_plane_error(
            RuntimeControlPlaneError::NotFound(runtime_id.clone()),
        );

        match mapped {
            RuntimeDriverError::NotFound {
                runtime_id: mapped_id,
            } => assert_eq!(mapped_id, runtime_id),
            other => panic!(
                "expected RuntimeDriverError::NotFound, got {other:?} (must not collapse absence into NotReady/Destroyed)"
            ),
        }
    }

    /// Guard the negative half explicitly: the not-found mapping must never
    /// surface as `NotReady { state: Destroyed }`.
    #[test]
    fn control_plane_not_found_is_not_destroyed_not_ready() {
        let mapped = MeerkatMachine::driver_error_from_control_plane_error(
            RuntimeControlPlaneError::NotFound(LogicalRuntimeId("missing-runtime".to_string())),
        );

        assert!(
            !matches!(
                mapped,
                RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed
                }
            ),
            "not-found must not be laundered into NotReady{{Destroyed}}"
        );
    }

    /// How long an archive row gives a call that is meant to answer.
    const ARCHIVE_ROW_BOUND: std::time::Duration = std::time::Duration::from_secs(30);

    fn archive_row_deadline() -> meerkat_core::time_compat::Instant {
        meerkat_core::time_compat::Instant::now()
            + meerkat_core::time_compat::Duration::from_secs(30)
    }

    /// The store holds what a predecessor left of `session_id` for an archive
    /// to find: a runtime that is attached and bound, and an operations row
    /// with one wait on a detached job that still runs. Answers the wait.
    async fn leave_a_running_job_wait_for_an_archive(
        store: &dyn crate::store::RuntimeStore,
        session_id: &SessionId,
    ) -> meerkat_core::ops::OperationId {
        use meerkat_core::ops_lifecycle::{
            OperationKind, OperationSource, OperationSpec, OpsLifecycleRegistry,
        };

        seed_durable_attached_archive_authority(store, session_id).await;
        let awaited = meerkat_core::ops::OperationId::for_detached_job_wait(
            session_id,
            "archived-realm",
            "job",
        );
        let (registry, epoch_id, cursor_state) = MeerkatMachine::fresh_ops_state();
        registry
            .register_operation(OperationSpec {
                id: awaited.clone(),
                kind: OperationKind::DetachedJobWait,
                owner_session_id: session_id.clone(),
                display_name: "await detached job".into(),
                source_label: "await_job".into(),
                operation_source: Some(OperationSource::detached_job("archived-realm", "job")),
                child_session_id: None,
                expect_peer_channel: false,
            })
            .expect("the wait is registered");
        registry
            .provisioning_succeeded(&awaited)
            .expect("the wait runs");
        let snapshot = registry
            .capture_persistence_snapshot(epoch_id, cursor_state.as_ref())
            .expect("the predecessor's registry is captured");
        crate::store::RuntimeStore::persist_ops_lifecycle(
            store,
            &LogicalRuntimeId::for_session(session_id),
            &snapshot,
        )
        .await
        .expect("the predecessor's operations row is written");
        awaited
    }

    /// The ends the session's stored operations row holds, as operation ids.
    async fn stored_ends_of(
        store: &dyn crate::store::RuntimeStore,
        session_id: &SessionId,
    ) -> Vec<String> {
        crate::store::RuntimeStore::load_ops_lifecycle(
            store,
            &LogicalRuntimeId::for_session(session_id),
        )
        .await
        .expect("the operations row is read")
        .expect("the session has an operations row")
        .completion_entries
        .iter()
        .map(|entry| entry.operation_id.to_string())
        .collect()
    }

    /// What a delivery routed now is handed: the operations registry of the
    /// registration the archive recovered, which holds the wait the
    /// predecessor left, still running.
    async fn registry_of_the_archives_registration(
        machine: &MeerkatMachine,
        session_id: &SessionId,
        awaited: &meerkat_core::ops::OperationId,
    ) -> Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry> {
        use meerkat_core::ops_lifecycle::{OperationStatus, OpsLifecycleRegistry};

        let routed = machine
            .sessions
            .read()
            .await
            .get(session_id)
            .map(|entry| Arc::clone(&entry.ops_lifecycle))
            .expect("the archive recovered a registration");
        assert_eq!(
            routed
                .snapshot(awaited)
                .expect("the registry answers")
                .map(|wait| wait.status),
            Some(OperationStatus::Running),
            "the recovered registry holds the wait the predecessor left, still running"
        );
        routed
    }

    /// The end a delivery tells a wait whose job succeeded.
    fn the_job_succeeded(
        awaited: &meerkat_core::ops::OperationId,
    ) -> meerkat_core::ops::OperationResult {
        meerkat_core::ops::OperationResult {
            id: awaited.clone(),
            content: "the job succeeded".into(),
            is_error: false,
            duration_ms: 1,
            tokens_used: 0,
        }
    }

    /// An archive that finds no registration recovers one from the stored
    /// state, retires the runtime under its lease and removes that
    /// registration again. A caller that was handed the registration's
    /// operations registry meanwhile (a job's delivery is, when it is routed)
    /// still holds it after the removal. The registry is then no longer the
    /// session's: it is sealed, a change told to it is refused, and the
    /// session's stored operations row is as the archive left it.
    ///
    /// The rows below run this over each store. On a store that fences a
    /// writer by nothing the removal changes, the seal is all that keeps the
    /// removed registration's registry from writing.
    async fn a_change_told_after_the_archives_removal_is_refused_and_stores_nothing(
        store: Arc<dyn crate::store::RuntimeStore>,
    ) {
        use meerkat_core::ops_lifecycle::{
            OpsLifecycleError, OpsLifecycleRegistry, OpsOwnerAdmission,
        };

        let session_id = SessionId::new();
        let awaited = leave_a_running_job_wait_for_an_archive(store.as_ref(), &session_id).await;
        let machine = MeerkatMachine::persistent(
            store.clone(),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine");
        let lease = machine
            .prepare_session_archive_lease_before(&session_id, archive_row_deadline())
            .await
            .expect("the archive lease is prepared")
            .expect("the stored state has an archive lease");
        let routed = registry_of_the_archives_registration(&machine, &session_id, &awaited).await;

        // Bounded: a removal that joined the persistence worker of a registry
        // it had not sealed would wait for as long as this row holds that
        // registry.
        crate::tokio::time::timeout(
            ARCHIVE_ROW_BOUND,
            machine.retire_session_with_archive_lease_before(lease, archive_row_deadline()),
        )
        .await
        .expect("the archive's removal ends while a caller still holds the registry")
        .expect("the archive retires the runtime and removes the registration it recovered");
        assert!(
            !machine.contains_session(&session_id).await,
            "the archive left no registration"
        );
        let before = stored_ends_of(store.as_ref(), &session_id).await;

        let told = {
            let routed = Arc::clone(&routed);
            let awaited = awaited.clone();
            crate::tokio::time::timeout(
                ARCHIVE_ROW_BOUND,
                crate::tokio::task::spawn_blocking(move || {
                    routed.complete_operation(&awaited, the_job_succeeded(&awaited))
                }),
            )
            .await
            .expect("the registry answers the late caller")
            .expect("the late caller's call returns")
        };
        let after = stored_ends_of(store.as_ref(), &session_id).await;
        let admission = routed.owner_admission();

        assert!(
            told == Err(OpsLifecycleError::OwnerRetired)
                && admission == Ok(OpsOwnerAdmission::Sealed)
                && after == before,
            "the registry of the registration the archive removed answered a late end {told:?} \
             and says its owner is {admission:?}; the stored operations row held the ends \
             {before:?} before that call and holds {after:?} after it (the awaited job's wait \
             is {awaited})"
        );
    }

    #[tokio::test]
    async fn a_change_told_after_the_archives_removal_is_refused_in_memory() {
        a_change_told_after_the_archives_removal_is_refused_and_stores_nothing(Arc::new(
            crate::store::InMemoryRuntimeStore::new(),
        ))
        .await;
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "sqlite-store"))]
    #[tokio::test]
    async fn a_change_told_after_the_archives_removal_is_refused_on_sqlite() {
        let dir = tempfile::TempDir::new().expect("a directory for the database");
        let store = crate::store::SqliteRuntimeStore::new(dir.path().join("runtime.sqlite3"))
            .expect("the SQLite runtime store opens");
        a_change_told_after_the_archives_removal_is_refused_and_stores_nothing(Arc::new(store))
            .await;
    }

    #[tokio::test]
    async fn a_change_told_after_the_archives_removal_is_refused_on_a_host_store() {
        let host = Arc::new(crate::store::spi::test_host::TestHost::new());
        let realm = crate::store::spi::SpiRealm::open(
            Arc::clone(&host) as _,
            crate::store::spi::SpiRealmConfig::default(),
        )
        .await
        .expect("the host store's realm opens");
        let store = crate::store::spi::SpiRuntimeStore::open(Arc::clone(&realm))
            .await
            .expect("the host store's runtime store opens");
        a_change_told_after_the_archives_removal_is_refused_and_stores_nothing(Arc::new(store))
            .await;
    }

    /// How long the row below keeps the store from answering a write while
    /// the archive runs. An archive that does not wait for the write retires
    /// the runtime and removes its registration well inside this.
    const WRITE_HELD: std::time::Duration = std::time::Duration::from_secs(1);

    /// A change that reaches the registry before the archive removes its
    /// registration is a change of the session's own registration. Its write
    /// is with the store when the removal comes, and the removal waits for
    /// it: a registration whose registry is still writing has not left the
    /// session. Once the store has answered, the change stands and is
    /// stored, the removal ends, and the registry is sealed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_archives_removal_waits_for_a_write_of_its_registry_in_flight() {
        use meerkat_core::ops_lifecycle::{
            OperationKind, OperationSource, OperationSpec, OpsLifecycleError, OpsLifecycleRegistry,
            OpsOwnerAdmission,
        };

        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let session_id = SessionId::new();
        let awaited = leave_a_running_job_wait_for_an_archive(store.as_ref(), &session_id).await;
        let machine = Arc::new(
            MeerkatMachine::persistent(
                store.clone(),
                Arc::new(meerkat_store::MemoryBlobStore::new()),
            )
            .expect("persistent machine"),
        );
        let lease = machine
            .prepare_session_archive_lease_before(&session_id, archive_row_deadline())
            .await
            .expect("the archive lease is prepared")
            .expect("the stored state has an archive lease");
        let routed = registry_of_the_archives_registration(&machine, &session_id, &awaited).await;

        // The job's end is told while the registration stands. The store
        // takes its write and does not answer yet.
        let entered = Arc::new(crate::tokio::sync::Notify::new());
        let release = Arc::new(crate::tokio::sync::Notify::new());
        store.block_next_ops_lifecycle_persist(Arc::clone(&entered), Arc::clone(&release));
        let told = {
            let routed = Arc::clone(&routed);
            let awaited = awaited.clone();
            crate::tokio::task::spawn_blocking(move || {
                routed.complete_operation(&awaited, the_job_succeeded(&awaited))
            })
        };
        crate::tokio::time::timeout(ARCHIVE_ROW_BOUND, entered.notified())
            .await
            .expect("the store takes the write of the job's end");

        // The archive retires the runtime and comes to remove its
        // registration while that write is with the store.
        let mut retire = {
            let machine = Arc::clone(&machine);
            crate::tokio::spawn(async move {
                machine
                    .retire_session_with_archive_lease_before(lease, archive_row_deadline())
                    .await
            })
        };
        let early = crate::tokio::time::timeout(WRITE_HELD, &mut retire).await;
        let removed_while_writing = early.is_ok();
        release.notify_one();
        let told = crate::tokio::time::timeout(ARCHIVE_ROW_BOUND, told)
            .await
            .expect("the store answers the write of the job's end")
            .expect("the call that told the job's end returns");
        let retired = match early {
            Ok(joined) => joined,
            Err(_still_removing) => crate::tokio::time::timeout(ARCHIVE_ROW_BOUND, retire)
                .await
                .expect("the removal ends once the store has answered"),
        };
        retired
            .expect("the archive's task returns")
            .expect("the archive retires the runtime and removes the registration it recovered");

        assert!(
            !removed_while_writing,
            "the archive removed its registration while a write of that registration's \
             operations registry was with the store"
        );
        assert_eq!(
            told,
            Ok(()),
            "an end told while the registration stood is the session's own"
        );
        assert_eq!(
            stored_ends_of(store.as_ref(), &session_id).await,
            vec![awaited.to_string()],
            "the end told while the registration stood is stored"
        );
        assert!(
            !machine.contains_session(&session_id).await,
            "the archive left no registration"
        );
        assert_eq!(routed.owner_admission(), Ok(OpsOwnerAdmission::Sealed));
        let later = meerkat_core::ops::OperationId::for_detached_job_wait(
            &session_id,
            "archived-realm",
            "later",
        );
        assert_eq!(
            routed.register_operation(OperationSpec {
                id: later,
                kind: OperationKind::DetachedJobWait,
                owner_session_id: session_id.clone(),
                display_name: "await detached job".into(),
                source_label: "await_job".into(),
                operation_source: Some(OperationSource::detached_job("archived-realm", "later")),
                child_session_id: None,
                expect_peer_channel: false,
            }),
            Err(OpsLifecycleError::OwnerRetired),
            "the registry takes no operation once its registration is removed"
        );
    }

    /// A grant deadline no row meets: 2100-01-01T00:00:00Z, as UNIX
    /// milliseconds.
    const A_GRANT_DEADLINE_NO_ROW_MEETS_MS: u64 = 4_102_444_800_000;

    /// What the archive's removal owes the registration it removes is done
    /// before the removal waits for anything: the registration's agent
    /// binding is retired and the session's grant deadlines are disarmed, as
    /// for every registration that leaves the machine. A caller that drops
    /// the archive's call while the removal waits for the registration's
    /// persistence worker to end therefore leaves no removed registration
    /// whose binding still answers as current or whose session still has a
    /// deadline armed.
    ///
    /// The row takes the archive's release of a quiescent lease, which runs
    /// the removal in the caller's own future. (An archive's retire runs in a
    /// task of its own, which a dropped caller only detaches.) It polls the
    /// release until the registration is gone from the session table while
    /// the call still waits, and drops the call there. A call that ended in
    /// the poll that removed the registration is not dropped, and the same
    /// facts hold for it.
    #[tokio::test]
    async fn an_archive_release_dropped_while_its_removal_waits_leaves_the_registration_retired() {
        use std::future::Future as _;
        use std::task::Poll;

        use meerkat_core::tool_grant::ToolGrantSubject;

        use crate::meerkat_machine::AgentBindingUnavailable;

        let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let session_id = SessionId::new();
        leave_a_running_job_wait_for_an_archive(store.as_ref(), &session_id).await;
        let machine = MeerkatMachine::persistent(
            store.clone(),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine");
        let lease = machine
            .prepare_session_archive_lease_before(&session_id, archive_row_deadline())
            .await
            .expect("the archive lease is prepared")
            .expect("the stored state has an archive lease");

        // While the archive's registration stands the session is served
        // here: a grant issued for it arms its deadline, and the
        // registration's agent binding is current (no host bound a mandate).
        let subject = ToolGrantSubject::session(session_id.clone());
        machine
            .arm_tool_grant_deadline(&subject, None, A_GRANT_DEADLINE_NO_ROW_MEETS_MS)
            .await;
        assert_eq!(
            machine
                .tool_grant_deadlines()
                .armed_deadline(&session_id, &subject.key()),
            Some(A_GRANT_DEADLINE_NO_ROW_MEETS_MS),
            "a grant deadline is armed for the session while the archive's registration stands"
        );
        let binding = machine
            .sessions
            .read()
            .await
            .get(&session_id)
            .map(|entry| entry.agent_binding.clone())
            .expect("the archive recovered a registration");
        assert!(
            matches!(binding.current(), Err(AgentBindingUnavailable::Unbound)),
            "the binding of the archive's registration is current while the registration stands"
        );

        // The runtime is quiescent, as an archive's committed retire leaves
        // it: a release removes the recovered registration of a retired
        // runtime only.
        {
            let mut driver = lease.driver.lock().await;
            let authority_handle = driver.shared_dsl_authority();
            let mut authority = authority_handle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                &mut *authority,
                crate::meerkat_machine::dsl::MeerkatMachineInput::Retire {
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                },
            )
            .expect("the recovered runtime retires");
            drop(authority);
            driver.set_control_projection(crate::RuntimeState::Retired, None, None);
        }
        assert!(
            matches!(binding.current(), Err(AgentBindingUnavailable::Unbound)),
            "the binding of the archive's registration is current until the registration leaves"
        );

        let mut release = Box::pin(machine.release_quiescent_session_archive_lease(lease));
        let ended = crate::tokio::time::timeout(
            ARCHIVE_ROW_BOUND,
            std::future::poll_fn(|cx| match release.as_mut().poll(cx) {
                Poll::Ready(released) => Poll::Ready(Some(released)),
                Poll::Pending => {
                    let removed = machine
                        .sessions
                        .try_read()
                        .is_ok_and(|sessions| !sessions.contains_key(&session_id));
                    if removed {
                        Poll::Ready(None)
                    } else {
                        Poll::Pending
                    }
                }
            }),
        )
        .await
        .expect("the archive's release removes its registration");
        drop(release);
        let dropped_while_waiting = ended.is_none();
        if let Some(released) = ended {
            released.expect("the archive releases its lease and removes the registration");
        }

        assert!(
            !machine.contains_session(&session_id).await,
            "the archive left no registration"
        );
        let armed = machine
            .tool_grant_deadlines()
            .armed_deadline(&session_id, &subject.key());
        let retired = matches!(binding.current(), Err(AgentBindingUnavailable::Retired));
        assert!(
            armed.is_none() && retired,
            "the archive's release removed its registration (the call was dropped while the \
             removal waited: {dropped_while_waiting}); the session's grant deadline is armed as \
             {armed:?} and the removed registration's agent binding is retired: {retired}"
        );
    }
}

#[cfg(test)]
mod admission_projection_roundtrip_tests {
    use super::*;
    use meerkat_core::{OperationRefusalKind, OperationRefused};

    #[test]
    fn direct_control_preserves_input_refusal() {
        for kind in [
            OperationRefusalKind::Denied,
            OperationRefusalKind::MalformedFacts,
        ] {
            let control = MeerkatMachine::control_plane_error_from_driver_error(
                RuntimeDriverError::InputRefused {
                    refusal: OperationRefused::new(kind),
                },
            );
            assert!(matches!(&control,
                RuntimeControlPlaneError::InputRefused { refusal } if refusal.kind() == kind));
            let driver = MeerkatMachine::driver_error_from_control_plane_error(control);
            assert!(matches!(driver,
                RuntimeDriverError::InputRefused { refusal } if refusal.kind() == kind));
        }
    }
}
