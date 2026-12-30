//! Contract ratchets for the experimental channel-scoped GPT Live authority.
//!
//! These tests pin the generated semantic owner, not a provider codec. All
//! private provider identifiers remain opaque strings at the machine seam.

#![allow(clippy::expect_used, clippy::panic)]

use meerkat_machine_schema::catalog::dsl::{dsl_meerkat_machine, dsl_session_document_machine};
use meerkat_machine_schema::meerkat_mob_seam_composition;

fn variant_names(variants: &[meerkat_machine_schema::VariantSchema]) -> Vec<&str> {
    variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect()
}

#[test]
fn live_bridge_provider_refs_and_effect_outcomes_are_generated_channel_authority() {
    let machine = dsl_meerkat_machine();
    let state_fields = machine
        .state
        .fields
        .iter()
        .map(|field| field.name.as_str())
        .collect::<Vec<_>>();
    assert!(state_fields.contains(&"live_bridge_operation_by_channel"));
    assert!(state_fields.contains(&"live_bridge_provider_delegation_by_operation"));
    assert!(state_fields.contains(&"live_bridge_provider_call_by_operation"));
    assert!(state_fields.contains(&"live_bridge_in_flight_effect_authorities"));
    assert!(state_fields.contains(&"live_bridge_effect_outcome_by_authority"));
    assert!(
        !state_fields.contains(&"live_bridge_operation_by_provider_delegation")
            && !state_fields.contains(&"live_bridge_operation_by_provider_call"),
        "opaque provider-local refs must never become global uniqueness indexes"
    );

    let inputs = variant_names(&machine.inputs.variants);
    let effects = variant_names(&machine.effects.variants);
    assert!(inputs.contains(&"RecordLiveBridgeEffectOutcome"));
    assert!(effects.contains(&"LiveBridgeEffectOutcomeRecorded"));
    let terminal_effect = machine
        .effects
        .variants
        .iter()
        .find(|variant| variant.name.as_str() == "LiveBridgeExecutionTerminalRecorded")
        .expect("missing bridge execution terminal effect");
    assert!(
        terminal_effect
            .fields
            .iter()
            .any(|field| field.name.as_str() == "replay"),
        "terminal receipt must distinguish a fresh commit from exact reconciliation"
    );

    let replay = machine
        .transitions
        .iter()
        .find(|transition| {
            transition
                .name
                .as_str()
                .starts_with("AdmitLiveBridgeOperationExactReplay")
        })
        .expect("missing exact bridge replay transition");
    let replay_schema = format!("{replay:?}");
    assert!(replay_schema.contains("live_bridge_operation_by_channel"));
    assert!(replay_schema.contains("live_bridge_provider_delegation_by_operation"));
    assert!(replay_schema.contains("live_bridge_provider_call_by_operation"));
    assert!(!replay_schema.contains("live_bridge_operation_by_provider_call"));

    let transitions = machine
        .transitions
        .iter()
        .map(|transition| transition.name.as_str())
        .collect::<Vec<_>>();
    assert!(
        transitions
            .iter()
            .any(|name| name.starts_with("RecordLiveBridgeEffectOutcomeFresh"))
    );
    assert!(
        transitions
            .iter()
            .any(|name| name.starts_with("RecordLiveBridgeEffectOutcomeExactReplay"))
    );
    assert!(
        transitions
            .iter()
            .any(|name| name.starts_with("RecordLiveBridgeExecutionTerminalFresh"))
    );
    assert!(
        transitions
            .iter()
            .any(|name| name.starts_with("RecordLiveBridgeExecutionTerminalExactReplay"))
    );
}

#[test]
fn meerkat_machine_owns_live_fence_delegation_and_delivery_authority() {
    let machine = dsl_meerkat_machine();
    let inputs = variant_names(&machine.inputs.variants);
    let effects = variant_names(&machine.effects.variants);

    for required in [
        "BindLiveExecutionChannel",
        "ObserveLiveAssistantTurnStarted",
        "AdvanceLiveAssistantPlaybackSegment",
        "AdmitLiveInteraction",
        "AdmitLiveDelegation",
        "AdmitLiveInteractionDelegation",
        "ReconcileLiveDelegationTranscript",
        "AuthorizeLiveDelegationWorkerStart",
        "ResolveLiveDelegationWorkerStart",
        "AuthorizeLiveDelegationTranscriptTerminalCancellation",
        "SupersedeLiveInteraction",
        "RequeueLiveDelegation",
        "DeferLiveCloseSettlement",
        "ResolveLiveCloseSettlement",
        "BeginLiveCloseReplay",
        "EndLiveCloseReplay",
        "CancelQueuedLiveDelegation",
        "AuthorizeLiveDelegationNarration",
        "AuthorizeLiveDelegationSteer",
        "ReconcileLiveDelegationSteer",
        "ResolveLiveDelegationSteerDelivery",
        "RequestLiveMediaHealth",
        "ObserveLiveChannelMediaHealth",
        "ResolveLiveDelegationCancellation",
        "RecordLiveDelegationWorkerTerminal",
        "AuthorizeLiveDelegationWorkerRetirement",
        "ResolveLiveDelegationWorkerRetirement",
        "AbandonLiveInteraction",
        "CompleteLiveInteraction",
        "AuthorizeLiveConsequentialEffect",
        "AuthorizeLiveDelegationResultRelease",
        "AuthorizeLiveDelegationResultDelivery",
        "ResolveLiveDelegationResultDelivery",
        "BindLiveDelegationResultRecoveryChannel",
        "AuthorizeLiveContextAppend",
        "EnqueueLiveContextRow",
        "AdvanceLiveContextCanonicalCoverage",
        "ResolveLiveContextAppend",
        "BindLiveContextRecoveryChannel",
        "RecordLiveWebrtcAnswerAcceptedAndBindExecution",
    ] {
        assert!(
            inputs.contains(&required),
            "missing live authority input {required}"
        );
    }

    let reconciliation = machine
        .inputs
        .variants
        .iter()
        .find(|variant| variant.name.as_str() == "ReconcileLiveDelegationTranscript")
        .expect("missing live reconciliation input");
    let reconciliation_fields = reconciliation
        .fields
        .iter()
        .map(|field| field.name.as_str())
        .collect::<Vec<_>>();
    assert!(
        reconciliation_fields.contains(&"final_transcript_committed")
            && reconciliation_fields.contains(&"normalized_digest_matches"),
        "live reconciliation must enter as canonical evidence facts"
    );
    assert!(
        !reconciliation_fields.contains(&"reconciliation"),
        "callers must not select the machine-owned reconciliation class"
    );
    let result_release = machine
        .inputs
        .variants
        .iter()
        .find(|variant| variant.name.as_str() == "AuthorizeLiveDelegationResultRelease")
        .expect("missing result-release input");
    assert!(
        !result_release
            .fields
            .iter()
            .any(|field| field.name.as_str() == "provider_turn_open"),
        "callers must not select the machine-owned result-release disposition"
    );
    let result_delivery = machine
        .inputs
        .variants
        .iter()
        .find(|variant| variant.name.as_str() == "AuthorizeLiveDelegationResultDelivery")
        .expect("missing result-delivery input");
    let result_delivery_fields = result_delivery
        .fields
        .iter()
        .map(|field| field.name.as_str())
        .collect::<Vec<_>>();
    assert!(result_delivery_fields.contains(&"result_digest"));
    assert!(!result_delivery_fields.contains(&"previous_cursor"));
    assert!(!result_delivery_fields.contains(&"next_cursor"));

    for required in [
        "LiveExecutionChannelBound",
        "LiveAssistantTurnStarted",
        "LiveAssistantPlaybackSegmentAdvanced",
        "LiveInteractionAdmitted",
        "LiveDelegationAdmitted",
        "LiveInteractionDelegationAdmitted",
        "LiveDelegationTranscriptReconciled",
        "LiveDelegationWorkerStartAuthorized",
        "LiveDelegationWorkerStartResolved",
        "LiveDelegationCancellationAuthorized",
        "LiveDelegationCancellationResolved",
        "LiveDelegationWorkerTerminalRecorded",
        "LiveDelegationWorkerRetirementAuthorized",
        "LiveDelegationWorkerRetirementResolved",
        "LiveInteractionSupersededWithoutCancellation",
        "LiveDelegationRequeued",
        "LiveCloseSettlementDeferred",
        "LiveCloseSettlementResolved",
        "LiveCloseReplayBegun",
        "LiveCloseReplayEnded",
        "LiveDelegationQueuedCancelled",
        "LiveDelegationNarrationAuthorized",
        "LiveDelegationSteerAuthorized",
        "LiveDelegationSteerReconciled",
        "LiveDelegationSteerDeliveryResolved",
        "LiveMediaHealthRequested",
        "LiveChannelMediaHealthJudged",
        "LiveInteractionAbandoned",
        "LiveInteractionCompleted",
        "LiveConsequentialEffectAuthorized",
        "LiveDelegationResultReleaseAuthorized",
        "LiveDelegationResultDeliveryAuthorized",
        "LiveDelegationResultDeliveryResolved",
        "LiveDelegationResultAmbiguityRecoveryAuthorized",
        "LiveDelegationResultRecoveryChannelBound",
        "LiveContextAppendAuthorized",
        "LiveContextRowQueued",
        "LiveContextCanonicalCoverageAdvanced",
        "LiveContextAppendResolved",
        "LiveContextAmbiguityRecoveryAuthorized",
        "LiveContextRecoveryChannelBound",
        "LiveWebrtcAnswerAcceptedAndExecutionBound",
    ] {
        assert!(
            effects.contains(&required),
            "missing live authority effect {required}"
        );
    }

    let invariants = machine
        .invariants
        .iter()
        .map(|invariant| invariant.name.as_str())
        .collect::<Vec<_>>();
    for required in [
        "live_execution_binding_is_complete_and_channel_scoped",
        "live_active_interaction_is_exactly_channel_bound",
        "live_assistant_turn_has_frozen_typed_attribution",
        "live_delegation_items_are_channel_bound_and_capped",
        "live_delegation_operation_has_exact_join_identity",
        "live_delegation_worker_binding_is_exact",
        "live_delegation_terminal_is_worker_bound",
        "live_delegation_result_eligibility_is_terminal_and_confirmed",
        "live_delegation_late_terminal_never_eligible",
        "live_released_result_requires_confirmed_transcript",
        "live_result_delivery_is_exact_and_terminal_once",
        "live_result_recovery_is_exact_and_channel_scoped",
        "live_consequential_authority_requires_confirmed_transcript",
        "live_pending_context_append_is_exact_and_channel_scoped",
        "live_context_outbox_is_exact_and_session_scoped",
        "live_context_recovery_is_exact_and_channel_scoped",
    ] {
        assert!(
            invariants.contains(&required),
            "missing live invariant {required}"
        );
    }
}

#[test]
fn session_document_owns_live_transcript_reconciliation_and_playback_terminal() {
    let machine = dsl_session_document_machine();
    let inputs = variant_names(&machine.inputs.variants);
    let effects = variant_names(&machine.effects.variants);

    for required in [
        "AdmitLiveInteractionTranscript",
        "StageLiveProvisionalUserTranscript",
        "ReconcileLiveFinalUserTranscript",
        "CompleteLiveInteractionTranscript",
        "AdmitLiveAssistantPlaybackTarget",
        "RecoverLiveAssistantPlaybackTarget",
        "ResolveLiveAssistantPlaybackOnChannelClose",
        "ObserveLiveAssistantPlaybackFinal",
        "ObserveLiveAssistantPlaybackSnapshot",
        "ResolveRealtimeAssistantPlaybackSnapshot",
        "RecoverLiveAssistantPlaybackFinal",
        "ObserveLiveAssistantPlaybackTerminal",
        "RecoverLiveAssistantPlaybackTerminal",
        "ClassifyLiveContextCommittedRow",
    ] {
        assert!(
            inputs.contains(&required),
            "missing transcript input {required}"
        );
    }

    for required in [
        "LiveInteractionTranscriptAdmitted",
        "LiveProvisionalUserTranscriptStaged",
        "LiveFinalUserTranscriptReconciled",
        "LiveInteractionTranscriptCompleted",
        "LiveAssistantPlaybackTargetAdmitted",
        "LiveAssistantPlaybackTargetRecovered",
        "LiveAssistantPlaybackFinalObserved",
        "LiveAssistantPlaybackFinalRecovered",
        "LiveAssistantPlaybackTerminalObserved",
        "LiveAssistantPlaybackTerminalRecovered",
        "LiveAssistantPlaybackTerminalResolved",
        "LiveContextCommittedRowClassified",
    ] {
        assert!(
            effects.contains(&required),
            "missing transcript effect {required}"
        );
    }

    let terminal_arms = machine
        .transitions
        .iter()
        .filter(|transition| {
            transition.name.as_str().contains("LiveAssistant")
                && transition.name.as_str().contains("Playback")
                && (transition.name.as_str().contains("Joins")
                    || transition.name.as_str().contains("Unmeasured")
                    || transition.name.as_str().contains("OnChannelClose"))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        terminal_arms.len(),
        6,
        "playback terminal evidence must join both orders plus exact abandonment"
    );
    assert!(terminal_arms.iter().all(|transition| {
        format!("{:?}", transition.emit).contains("biological_hearing_claimed")
    }));

    let invariants = machine
        .invariants
        .iter()
        .map(|invariant| invariant.name.as_str())
        .collect::<Vec<_>>();
    assert!(
        invariants.contains(&"live_assistant_playback_target_is_complete_and_interaction_bound"),
        "playback target must remain exact and interaction-bound until terminal"
    );
}

#[test]
fn live_delegation_enters_through_existing_meerkat_mob_seam() {
    let seam = meerkat_mob_seam_composition();
    let entries = seam
        .entry_inputs
        .iter()
        .map(|entry| entry.name.as_str())
        .collect::<Vec<_>>();

    for required in [
        "bind_live_execution_channel",
        "stage_experimental_live_execution",
        "observe_live_provider_turn_started",
        "observe_live_assistant_turn_started",
        "admit_live_interaction",
        "admit_live_delegation",
        "admit_live_interaction_delegation",
        "reconcile_live_delegation_transcript",
        "authorize_live_delegation_worker_start",
        "resolve_live_delegation_worker_start",
        "authorize_live_delegation_transcript_cancellation",
        "supersede_live_interaction",
        "resolve_live_delegation_cancellation",
        "record_live_delegation_worker_terminal",
        "authorize_live_delegation_worker_retirement",
        "resolve_live_delegation_worker_retirement",
        "authorize_live_consequential_effect",
        "authorize_live_delegation_result_release",
        "authorize_live_delegation_result_delivery",
        "resolve_live_delegation_result_delivery",
        "bind_live_delegation_result_recovery_channel",
        "authorize_live_context_append",
        "enqueue_live_context_row",
        "advance_live_context_canonical_coverage",
        "resolve_live_context_append",
        "bind_live_context_recovery_channel",
    ] {
        assert!(
            entries.contains(&required),
            "missing mob seam entry {required}"
        );
    }
}

mod live_channel_ownership {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        AgentRuntimeId, FenceToken, Generation, LiveOpenAdmissionRejection,
        MeerkatMachineAuthority as Authority, MeerkatMachineEffect as Effect,
        MeerkatMachineInput as Input, MeerkatMachineMutator, MeerkatMachineSignal as Signal,
        MeerkatMachineTransitionError as Error, MeerkatPhase as Phase, Provider, RunId,
        RuntimeEpochId, SessionId, SessionLlmIdentity,
        SessionRegistrationRejectReasonKind as Refusal, SessionResidencyOwner,
        UnregisterQueuedInputsDisposition,
    };

    const A: &str = "sessionid_1";
    const B: &str = "sessionid_2";
    const CHANNEL: &str = "alpha";

    fn register(id: &str, epoch: Option<&str>) -> Input {
        Input::RegisterSession {
            session_id: SessionId(id.into()),
            runtime_epoch_id: epoch.map(|value| RuntimeEpochId(value.into())),
            initial_run_start_holds: Default::default(),
        }
    }

    fn registered() -> Authority {
        let mut machine = Authority::new();
        machine
            .apply_signal(Signal::Initialize)
            .expect("initialize");
        machine.apply(register(A, None)).expect("register A");
        machine
    }

    fn open() -> Input {
        open_channel(CHANNEL)
    }

    fn open_channel(channel: &str) -> Input {
        Input::ResolveLiveOpenAdmission {
            session_id: A.into(),
            channel_id: channel.into(),
            llm_identity: SessionLlmIdentity {
                model: "alpha".into(),
                provider: Provider::Anthropic,
                ..Default::default()
            },
            member_turn_reasoning: None,
        }
    }

    fn admit(machine: &mut Authority) {
        let opened = machine.apply(open()).expect("open");
        assert!(matches!(
            opened.effects(),
            [Effect::LiveOpenAdmissionResolved { admitted: true, .. }]
        ));
    }

    fn refused(machine: &mut Authority, input: Input) {
        let before = machine.state().clone();
        assert!(matches!(
            machine.apply(input),
            Err(Error::GuardRejected { .. })
        ));
        assert_eq!(machine.state(), &before);
    }

    fn advance(machine: &mut Authority, phase: Phase) {
        let session_id = SessionId(A.into());
        let input = match phase {
            Phase::Idle => return,
            Phase::Attached => Input::PrepareBindings {
                session_id,
                agent_runtime_id: AgentRuntimeId("runtime".into()),
                fence_token: FenceToken(1),
                generation: Some(Generation(1)),
                runtime_epoch_id: None,
                residency_owner: SessionResidencyOwner::Session,
            },
            Phase::Running => Input::Prepare {
                session_id,
                run_id: RunId("run".into()),
            },
            Phase::Retired => Input::Retire { session_id },
            Phase::Stopped => Input::RuntimeExecutorExited,
            _ => panic!("unexpected phase"),
        };
        machine.apply(input).expect("advance");
        assert_eq!(machine.state().lifecycle_phase, phase);
    }

    const PHASES: [Phase; 5] = [
        Phase::Idle,
        Phase::Attached,
        Phase::Running,
        Phase::Retired,
        Phase::Stopped,
    ];

    #[test]
    fn register_cannot_transfer_a_live_channel_to_another_session() {
        for phase in PHASES {
            let mut machine = registered();
            admit(&mut machine);
            advance(&mut machine, phase);
            // Idle is the exact Deep witness. Stopped uses the distinct revival arm.
            refused(&mut machine, register(B, None));
            let before = machine.state().clone();
            let result = machine
                .apply(register(A, Some("new")))
                .expect("same session verdict");
            if phase == Phase::Stopped {
                assert_eq!(machine.state().lifecycle_phase, Phase::Idle);
                assert_eq!(
                    machine.state().active_runtime_epoch_id,
                    Some(RuntimeEpochId("new".into()))
                );
            } else {
                assert!(matches!(
                    result.effects(),
                    [Effect::SessionRegistrationRejected {
                        reason: Refusal::RuntimeEpochConflict,
                        ..
                    }]
                ));
                assert_eq!(machine.state(), &before);
                machine.apply(register(A, None)).expect("same binding");
                assert_eq!(machine.state(), &before);
            }
            assert_eq!(
                machine.state().live_active_channel_by_session,
                before.live_active_channel_by_session
            );
            assert_eq!(
                machine.state().live_channel_session_by_channel,
                before.live_channel_session_by_channel
            );
        }
    }

    #[test]
    fn either_recovered_binding_index_fences_a_new_session() {
        // Recovery accepts each one-sided index. Neither can be ignored.
        for phase in [Phase::Idle, Phase::Stopped] {
            for forward in [true, false] {
                let mut state = registered().state().clone();
                state.lifecycle_phase = phase;
                if forward {
                    state
                        .live_channel_session_by_channel
                        .insert(CHANNEL.into(), A.into());
                } else {
                    state
                        .live_active_channel_by_session
                        .insert(A.into(), CHANNEL.into());
                }
                let mut machine =
                    Authority::recover_from_state(state).expect("valid recovered index");
                refused(&mut machine, register(B, Some("new")));
            }
        }
    }

    #[test]
    fn either_recovered_binding_index_reserves_the_session_until_close() {
        use LiveOpenAdmissionRejection::{AlreadyBound, ChannelAlreadyBound};
        use meerkat_machine_schema::catalog::dsl::meerkat_machine::LiveExecutionChannelPhase;

        for phase in [Phase::Idle, Phase::Attached, Phase::Running] {
            for forward in [true, false] {
                let mut original = registered();
                advance(&mut original, phase);
                admit(&mut original);
                if forward && phase == Phase::Attached {
                    original
                        .apply(Input::BindLiveExecutionChannel {
                            session_id: A.into(),
                            channel_id: CHANNEL.into(),
                            runtime_id: AgentRuntimeId("runtime".into()),
                            fence_token: FenceToken(1),
                            generation: Generation(1),
                            canonical_seed_cursor: 1,
                        })
                        .expect("bind the first channel");
                }
                let mut state = original.state().clone();
                if forward {
                    state.live_active_channel_by_session.clear();
                } else {
                    state.live_channel_session_by_channel.clear();
                }
                state
                    .live_execution_phase_by_channel
                    .insert("old".into(), LiveExecutionChannelPhase::Revoked);
                let mut machine =
                    Authority::recover_from_state(state.clone()).expect("recover one index");
                let same_id = if forward {
                    ChannelAlreadyBound
                } else {
                    AlreadyBound
                };
                for (id, expected) in [
                    ("beta", AlreadyBound),
                    (CHANNEL, same_id),
                    ("old", AlreadyBound),
                ] {
                    let verdict = machine.apply(open_channel(id)).expect("typed refusal");
                    assert!(matches!(
                        verdict.effects(),
                        [Effect::LiveOpenAdmissionResolved {
                            admitted: false,
                            rejection: Some(reason),
                            ..
                        }] if *reason == expected
                    ));
                    state.live_open_admission_sequence += 1;
                    assert_eq!(machine.state(), &state);
                }
                machine
                    .apply(Input::RecordLiveCloseClosed {
                        session_id: A.into(),
                        channel_id: CHANNEL.into(),
                        close_observation_sequence: 1,
                    })
                    .expect("close the recovered channel");
                let fresh = machine
                    .apply(open_channel("beta"))
                    .expect("open after close");
                assert!(matches!(
                    fresh.effects(),
                    [Effect::LiveOpenAdmissionResolved { admitted: true, .. }]
                ));
            }
        }
    }

    #[test]
    fn rebind_after_unbinding_preserves_draining_precedence() {
        for phase in [Phase::Idle, Phase::Stopped] {
            let mut machine = registered();
            admit(&mut machine);
            advance(&mut machine, phase);
            let mut draining =
                Authority::recover_from_state(machine.state().clone()).expect("bound");
            draining
                .apply(Input::BeginUnregisterSession {
                    session_id: SessionId(A.into()),
                    agent_runtime_id: None,
                    fence_token: None,
                    generation: None,
                    runtime_epoch_id: None,
                    queued_inputs: UnregisterQueuedInputsDisposition::Stop,
                    requeue_max_age_ms: 0,
                })
                .expect("begin teardown");
            let before = draining.state().clone();
            let result = draining
                .apply(register(B, None))
                .expect("typed drain refusal");
            assert!(matches!(
                result.effects(),
                [Effect::SessionRegistrationRejected {
                    reason: Refusal::UnregisterTeardownInProgress,
                    ..
                }]
            ));
            assert_eq!(draining.state(), &before);

            machine
                .apply(Input::AbandonLiveOpenAdmission {
                    session_id: A.into(),
                    channel_id: CHANNEL.into(),
                })
                .expect("unbind");
            machine
                .apply(register(B, Some("new")))
                .expect("new binding after unbind");
            assert_eq!(machine.state().session_id, Some(SessionId(B.into())));
            assert_eq!(
                machine.state().active_runtime_epoch_id,
                Some(RuntimeEpochId("new".into()))
            );
        }
    }

    #[test]
    fn late_delegation_reconciliation_releases_only_its_own_interaction() {
        use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
            LiveDelegationReconciliation as Outcome, OperationId,
        };

        let runtime = AgentRuntimeId("agentruntimeid_1".into());
        let operation = OperationId("operationid_1".into());
        let start = |interaction: &str, turn: &str| Input::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.into(),
            runtime_id: runtime.clone(),
            fence_token: FenceToken(1),
            generation: Generation(1),
            interaction_id: interaction.into(),
            provider_turn_ref: turn.into(),
        };
        let finish = |turn: &str| Input::CompleteLiveInteraction {
            channel_id: CHANNEL.into(),
            runtime_id: runtime.clone(),
            fence_token: FenceToken(1),
            generation: Generation(1),
            provider_turn_ref: turn.into(),
        };
        let mut bound = registered();
        bound
            .apply(Input::PrepareBindings {
                session_id: SessionId(A.into()),
                agent_runtime_id: runtime.clone(),
                fence_token: FenceToken(1),
                generation: Some(Generation(1)),
                runtime_epoch_id: None,
                residency_owner: SessionResidencyOwner::Composition,
            })
            .expect("attach");
        admit(&mut bound);
        bound
            .apply(Input::BindLiveExecutionChannel {
                session_id: A.into(),
                channel_id: CHANNEL.into(),
                runtime_id: runtime.clone(),
                fence_token: FenceToken(1),
                generation: Generation(1),
                canonical_seed_cursor: 0,
            })
            .expect("bind channel");

        // The nine-action trace abandons an atomic admission before the provider starts.
        let mut abandoned = bound.fork();
        abandoned
            .apply(Input::AdmitLiveInteractionDelegation {
                session_id: A.into(),
                channel_id: CHANNEL.into(),
                runtime_id: runtime.clone(),
                fence_token: FenceToken(1),
                generation: Generation(1),
                interaction_id: "alpha".into(),
                operation_id: operation.clone(),
                provider_turn_correlation: "alpha".into(),
                delegation_identity_present: true,
                actionable_input_present: true,
                exact_join: true,
            })
            .expect("admit first interaction");
        abandoned
            .apply(Input::AbandonLiveInteraction {
                channel_id: CHANNEL.into(),
                runtime_id: runtime.clone(),
                fence_token: FenceToken(1),
                generation: Generation(1),
                interaction_id: "alpha".into(),
            })
            .expect("abandon first interaction");
        abandoned
            .apply(start(A, "alpha"))
            .expect("start second turn");

        // A provider turn may also finish before its canonical transcript arrives.
        let mut active = bound;
        active.apply(start("first", "turn-1")).expect("first turn");
        active
            .apply(Input::AdmitLiveDelegation {
                channel_id: CHANNEL.into(),
                runtime_id: runtime.clone(),
                fence_token: FenceToken(1),
                generation: Generation(1),
                interaction_id: "first".into(),
                operation_id: operation.clone(),
                provider_turn_correlation: "turn-1".into(),
                delegation_identity_present: true,
                actionable_input_present: true,
                exact_join: true,
            })
            .expect("delegate during first turn");
        let mut completed = active.fork();
        completed
            .apply(finish("turn-1"))
            .expect("finish first turn");
        completed
            .apply(start("second", "turn-2"))
            .expect("start second turn");

        for (before, first, correlation, current, turn) in [
            (&abandoned, "alpha", "alpha", A, "alpha"),
            (&completed, "first", "turn-1", "second", "turn-2"),
            (&active, "first", "turn-1", "first", "turn-1"),
        ] {
            for (committed, matches, disposition) in [
                (true, false, Outcome::MaterialConflict),
                (false, false, Outcome::Missing),
                (true, true, Outcome::Confirmed),
            ] {
                let mut machine = before.fork();
                let result = machine
                    .apply(Input::ReconcileLiveDelegationTranscript {
                        channel_id: CHANNEL.into(),
                        runtime_id: runtime.clone(),
                        fence_token: FenceToken(1),
                        generation: Generation(1),
                        interaction_id: first.into(),
                        operation_id: operation.clone(),
                        provider_turn_correlation: correlation.into(),
                        final_transcript_committed: committed,
                        normalized_digest_matches: matches,
                    })
                    .expect("reconcile the exact operation even after a later turn started");
                assert!(matches!(result.effects(),
                    [Effect::LiveDelegationTranscriptReconciled {
                        interaction_id, operation_id, reconciliation, cancellation_required: false, ..
                    }] if interaction_id == first && operation_id == &operation && *reconciliation == disposition));
                let state = machine.state();
                assert_eq!(
                    state
                        .live_delegation_reconciliation_by_operation
                        .get(&operation),
                    Some(&disposition)
                );
                let lost = disposition != Outcome::Confirmed;
                assert_eq!(
                    state.live_abandoned_interactions.contains(first),
                    lost || before.state().live_abandoned_interactions.contains(first)
                );
                assert_eq!(
                    state
                        .live_active_interaction_by_channel
                        .get(CHANNEL)
                        .map(String::as_str),
                    (first != current || !lost).then_some(current)
                );
                assert_eq!(
                    state.live_provider_turn_by_channel,
                    before.state().live_provider_turn_by_channel
                );
                machine
                    .apply(finish(turn))
                    .expect("the provider can finish its exact turn");
            }
        }
    }

    fn defer(session: &str) -> Input {
        Input::DeferLiveCloseSettlement {
            session_id: session.into(),
            channel_id: CHANNEL.into(),
        }
    }

    fn settle() -> Input {
        Input::ResolveLiveCloseSettlement {
            session_id: A.into(),
            channel_id: CHANNEL.into(),
        }
    }

    #[test]
    fn a_never_opened_channel_cannot_owe_close_settlement() {
        for phase in PHASES {
            let mut machine = registered();
            advance(&mut machine, phase);
            // The Deep witness used alpha for both arguments. The same
            // refusal is needed with the correct registered session id.
            refused(&mut machine, defer(CHANNEL));
            refused(&mut machine, defer(A));
            if matches!(phase, Phase::Idle | Phase::Attached | Phase::Running) {
                admit(&mut machine);
            }
        }
    }

    #[test]
    fn only_a_committed_close_retains_the_media_fault_verdict() {
        use meerkat_machine_schema::catalog::dsl::meerkat_machine::LiveChannelPublicStatus;

        // Reversing the order checks abandonment of both true and false
        // verdicts. In the second order an earlier close must keep its own.
        for abandon_first in [true, false] {
            let mut machine = registered();
            advance(&mut machine, Phase::Attached);
            for (channel, recommend) in [(CHANNEL, true), ("second", false)] {
                let abandon = recommend == abandon_first;
                machine.apply(open_channel(channel)).expect("open");
                machine
                    .apply(Input::BindLiveExecutionChannel {
                        session_id: A.into(),
                        channel_id: channel.into(),
                        runtime_id: AgentRuntimeId("runtime".into()),
                        fence_token: FenceToken(1),
                        generation: Generation(1),
                        canonical_seed_cursor: 0,
                    })
                    .expect("bind");
                machine
                    .apply(Input::RequestLiveMediaHealth {
                        session_id: A.into(),
                        channel_id: channel.into(),
                        runtime_id: AgentRuntimeId("runtime".into()),
                        fence_token: FenceToken(1),
                        generation: Generation(1),
                        output_id: "alpha".into(),
                        assistant_transcript_nonempty: true,
                    })
                    .expect("request health");
                let verdict = machine
                    .apply(Input::ObserveLiveChannelMediaHealth {
                        session_id: A.into(),
                        channel_id: channel.into(),
                        output_id: "alpha".into(),
                        decoded_frames: 0,
                        audible_frames: 0,
                        max_rms_micros: 0,
                    })
                    .expect("silent output");
                assert!(matches!(
                    verdict.effects(),
                    [Effect::LiveChannelMediaHealthJudged {
                        media_faulted: true, reopen_recommended, ..
                    }] if *reopen_recommended == recommend
                ));
                if abandon && !recommend {
                    machine
                        .apply(Input::AdmitLiveInteraction {
                            session_id: A.into(),
                            channel_id: channel.into(),
                            runtime_id: AgentRuntimeId("runtime".into()),
                            fence_token: FenceToken(1),
                            generation: Generation(1),
                            interaction_id: "alpha".into(),
                        })
                        .expect("interaction before abandonment");
                }
                let end = if abandon {
                    Input::AbandonLiveOpenAdmission {
                        session_id: A.into(),
                        channel_id: channel.into(),
                    }
                } else {
                    Input::RecordLiveCloseClosed {
                        session_id: A.into(),
                        channel_id: channel.into(),
                        close_observation_sequence: 1,
                    }
                };
                machine.apply(end).expect("release channel");
                let state = machine.state();
                assert!(
                    !state
                        .live_media_health_requested_output_by_channel
                        .contains_key(channel)
                );
                assert!(!state.live_media_health_judged_channels.contains(channel));
                assert_eq!(
                    state.live_close_status_by_channel.contains_key(channel),
                    !abandon
                );
                assert_eq!(state.live_media_fault_reopens_by_session.get(A), Some(&1));
                Authority::recover_from_state(state.clone()).expect("valid health state");
            }
            // The recorded close still reports the exact fault. Abandoning
            // an admission cannot supply a fault reason for a later status.
            for (channel, expected) in [
                (CHANNEL, (!abandon_first).then_some(true)),
                ("second", abandon_first.then_some(false)),
            ] {
                let status = machine
                    .apply(Input::RecordLiveChannelStatus {
                        channel_id: channel.into(),
                        status: LiveChannelPublicStatus::Closed,
                        status_observation_sequence: 1,
                        degradation_reason: None,
                        degradation_detail: None,
                    })
                    .expect("resolve status");
                assert!(matches!(
                    status.effects(),
                    [Effect::LiveChannelStatusResolved {
                        media_fault_reopen_recommended, ..
                    }] if *media_fault_reopen_recommended == expected
                ));
            }

            // The one retained verdict belongs to a recorded close. It must
            // neither block unregister nor consume the next session's budget.
            let session_id = SessionId(A.into());
            for step in [
                Input::BeginUnregisterSession {
                    session_id: session_id.clone(),
                    agent_runtime_id: Some(AgentRuntimeId("runtime".into())),
                    fence_token: Some(FenceToken(1)),
                    generation: Some(Generation(1)),
                    runtime_epoch_id: None,
                    queued_inputs: UnregisterQueuedInputsDisposition::Stop,
                    requeue_max_age_ms: 0,
                },
                Input::RuntimeLoopStoppedForUnregister {
                    session_id: session_id.clone(),
                    forced_abort: false,
                },
                Input::CommsDrainExitedForUnregister {
                    session_id: session_id.clone(),
                    forced_abort: false,
                },
                Input::CompletionWaitersResolvedForUnregister {
                    session_id: session_id.clone(),
                },
                Input::UnregisterSession {
                    session_id,
                    agent_runtime_id: Some(AgentRuntimeId("runtime".into())),
                    fence_token: Some(FenceToken(1)),
                    generation: Some(Generation(1)),
                    runtime_epoch_id: None,
                },
            ] {
                machine
                    .apply(step)
                    .expect("a closed channel leaves only replay residue");
            }
            assert!(machine.state().session_id.is_none());
            assert!(
                machine
                    .state()
                    .live_media_fault_reopen_recommended_by_channel
                    .is_empty()
            );
            assert!(
                machine
                    .state()
                    .live_media_fault_reopens_by_session
                    .is_empty()
            );
            // The drained authority is a tombstone until entry removal.
            // A new registration must use a fresh authority.
            let before = machine.state().clone();
            let refused = machine.apply(register(B, None)).expect("typed refusal");
            assert!(matches!(
                refused.effects(),
                [Effect::SessionRegistrationRejected {
                    reason: Refusal::UnregisterTeardownInProgress,
                    ..
                }]
            ));
            assert_eq!(machine.state(), &before);
        }
    }

    #[test]
    fn closed_and_abandoned_channels_can_defer_and_settle_once() {
        for end in [
            Input::RecordLiveCloseClosed {
                session_id: A.into(),
                channel_id: CHANNEL.into(),
                close_observation_sequence: 1,
            },
            Input::AbandonLiveOpenAdmission {
                session_id: A.into(),
                channel_id: CHANNEL.into(),
            },
        ] {
            let mut machine = registered();
            admit(&mut machine);
            refused(&mut machine, defer(A));
            machine.apply(end).expect("unbind");
            machine.apply(defer(A)).expect("closed channel defers");
            refused(&mut machine, defer(A));
            let replay = machine.apply(open()).expect("typed refusal");
            assert!(matches!(
                replay.effects(),
                [Effect::LiveOpenAdmissionResolved {
                    admitted: false,
                    rejection: Some(LiveOpenAdmissionRejection::RevokedChannelId),
                    ..
                }]
            ));
            assert!(
                machine
                    .state()
                    .live_close_settlement_deferred_channels
                    .contains(CHANNEL)
            );
            machine.apply(settle()).expect("settle");
            refused(&mut machine, settle());
        }
    }

    #[test]
    fn sparse_revocation_and_ended_replay_each_reserve_only_their_channel_id() {
        use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
            LiveCloseReplayOutcome as Replay, LiveExecutionChannelPhase as Execution,
        };

        for phase in [Phase::Idle, Phase::Attached, Phase::Running] {
            let mut original = registered();
            advance(&mut original, phase);
            for outcome in [
                None,
                Some(Replay::Clean),
                Some(Replay::RowsUnrecorded),
                Some(Replay::Interrupted),
            ] {
                let mut state = original.state().clone();
                if let Some(outcome) = outcome {
                    state
                        .live_close_replay_outcome_by_channel
                        .insert(CHANNEL.into(), outcome);
                } else {
                    state
                        .live_execution_phase_by_channel
                        .insert(CHANNEL.into(), Execution::Revoked);
                }
                let mut machine =
                    Authority::recover_from_state(state.clone()).expect("sparse close evidence");
                let result = machine.apply(open()).expect("typed refusal");
                assert!(matches!(
                    result.effects(),
                    [Effect::LiveOpenAdmissionResolved {
                        admitted: false,
                        rejection: Some(LiveOpenAdmissionRejection::RevokedChannelId),
                        ..
                    }]
                ));
                state.live_open_admission_sequence += 1;
                assert_eq!(machine.state(), &state);
                let fresh = machine.apply(open_channel("fresh")).expect("fresh channel");
                assert!(matches!(
                    fresh.effects(),
                    [Effect::LiveOpenAdmissionResolved { admitted: true, .. }]
                ));
            }
        }
    }

    #[test]
    fn close_status_and_unbound_running_replay_already_require_revocation() {
        use meerkat_machine_schema::catalog::dsl::meerkat_machine::LiveClosePublicStatus;

        let mut closed = registered().state().clone();
        closed
            .live_close_status_by_channel
            .insert(CHANNEL.into(), LiveClosePublicStatus::Closed);
        assert!(matches!(
            Authority::recover_from_state(closed),
            Err(Error::RecoveredStateInvariantRejected {
                invariant: "live_closed_channels_are_revoked_and_unbound",
                ..
            })
        ));
        let mut running = registered().state().clone();
        running
            .live_close_replay_running_channels
            .insert(CHANNEL.into());
        assert!(matches!(
            Authority::recover_from_state(running),
            Err(Error::RecoveredStateInvariantRejected {
                invariant: "live_close_replay_running_channel_is_bound_or_revoked",
                ..
            })
        ));
    }

    #[test]
    fn recovered_unrevoked_debt_blocks_open_only_until_it_settles() {
        for phase in [Phase::Idle, Phase::Attached, Phase::Running] {
            let mut original = registered();
            advance(&mut original, phase);
            let mut state = original.state().clone();
            state
                .live_close_settlement_deferred_channels
                .insert(CHANNEL.into());
            let mut machine =
                Authority::recover_from_state(state).expect("legacy debt is recoverable");
            let replay = machine.apply(open()).expect("typed refusal");
            assert!(matches!(
                replay.effects(),
                [Effect::LiveOpenAdmissionResolved {
                    admitted: false,
                    rejection: Some(LiveOpenAdmissionRejection::RevokedChannelId),
                    ..
                }]
            ));
            assert!(
                machine
                    .state()
                    .live_close_settlement_deferred_channels
                    .contains(CHANNEL)
            );
            assert!(
                !machine
                    .state()
                    .live_revoked_execution_channels
                    .contains(CHANNEL)
            );
            machine.apply(settle()).expect("legacy debt settles");
            admit(&mut machine);
        }
    }
}

mod live_execution_revocation {
    use meerkat_machine_schema::catalog::dsl::meerkat_machine::{
        AgentRuntimeId, FenceToken, Generation, LiveExecutionChannelPhase as ChannelPhase,
        LiveExecutionMode, MeerkatMachineAuthority as Authority, MeerkatMachineEffect as Effect,
        MeerkatMachineInput as Input, MeerkatMachineMutator, MeerkatMachineSignal as Signal,
        MeerkatMachineTransitionError as Error, MeerkatPhase as Phase, Provider, RunId, SessionId,
        SessionLlmIdentity, SessionResidencyOwner,
    };

    const SESSION: &str = "sessionid_1";
    const CHANNEL: &str = "alpha";
    const RUNTIME: &str = "agentruntimeid_1";
    const RECEIPT: &str = "alpha";
    const PHASES: [Phase; 3] = [Phase::Idle, Phase::Attached, Phase::Running];

    fn opened(phase: Phase) -> Authority {
        let mut machine = Authority::new();
        machine
            .apply_signal(Signal::Initialize)
            .expect("initialize");
        machine
            .apply(Input::RegisterSession {
                session_id: SessionId(SESSION.into()),
                runtime_epoch_id: None,
                initial_run_start_holds: Default::default(),
            })
            .expect("register");
        machine
            .apply(Input::PrepareBindings {
                session_id: SessionId(SESSION.into()),
                agent_runtime_id: AgentRuntimeId(RUNTIME.into()),
                fence_token: FenceToken(1),
                generation: Some(Generation(1)),
                runtime_epoch_id: None,
                residency_owner: SessionResidencyOwner::Composition,
            })
            .expect("place");
        match phase {
            Phase::Idle => {
                // The exact v10 trace is Attached. Idle with placement is a
                // separately validated full-state recovery boundary, not a
                // claim that this fixture reached Idle through Initialize/Next.
                let mut state = machine.state().clone();
                state.lifecycle_phase = Phase::Idle;
                machine = Authority::recover_from_state(state).expect("placed Idle recovery");
            }
            Phase::Attached => {}
            Phase::Running => {
                machine
                    .apply(Input::Prepare {
                        session_id: SessionId(SESSION.into()),
                        run_id: RunId("runid_1".into()),
                    })
                    .expect("start a run");
            }
            _ => panic!("unexpected phase"),
        }
        assert_eq!(machine.state().lifecycle_phase, phase);
        let opened = machine
            .apply(Input::ResolveLiveOpenAdmission {
                session_id: SESSION.into(),
                channel_id: CHANNEL.into(),
                llm_identity: SessionLlmIdentity {
                    model: "alpha".into(),
                    provider: Provider::Anthropic,
                    ..Default::default()
                },
                member_turn_reasoning: None,
            })
            .expect("open verdict");
        assert!(matches!(
            opened.effects(),
            [Effect::LiveOpenAdmissionResolved { admitted: true, .. }]
        ));
        machine
            .apply(Input::ResolveLiveExecutionModeAdmission {
                session_id: SESSION.into(),
                channel_id: CHANNEL.into(),
                profile_id: "alpha".into(),
                requested_mode: LiveExecutionMode::ClientContext,
                function_bridge_available: false,
                client_context_available: true,
            })
            .expect("mode");
        machine
    }

    fn bind(cursor: u64) -> Input {
        Input::BindLiveExecutionChannel {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
            runtime_id: AgentRuntimeId(RUNTIME.into()),
            fence_token: FenceToken(1),
            generation: Generation(1),
            canonical_seed_cursor: cursor,
        }
    }

    fn stage_input() -> Input {
        Input::StageExperimentalLiveExecution {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
            runtime_id: AgentRuntimeId(RUNTIME.into()),
            fence_token: FenceToken(1),
            generation: Generation(1),
            canonical_seed_cursor: 0,
            pending_receipt: RECEIPT.into(),
        }
    }

    fn stage(machine: &mut Authority) {
        machine.apply(stage_input()).expect("stage");
    }

    #[test]
    fn sparse_revoked_channels_cannot_reenter_experimental_staging() {
        for phase in PHASES {
            let fresh = opened(phase).state().clone();
            let mut ordinary = Authority::recover_from_state(fresh.clone()).expect("fresh mode");
            let staged = ordinary.apply(stage_input()).expect("fresh stage");
            assert!(matches!(
                staged.effects(),
                [Effect::ExperimentalLiveExecutionStaged { pending_receipt, .. }]
                    if pending_receipt == RECEIPT
            ));
            assert_eq!(
                ordinary
                    .state()
                    .live_execution_phase_by_channel
                    .get(CHANNEL),
                Some(&ChannelPhase::Pending)
            );

            // Full-state recovery admits a revoked phase with or without the
            // monotone marker. Neither state needs a pending receipt. A lone
            // activation receipt is legal in Revoked and cannot become Pending.
            for marked in [false, true] {
                for activation in [false, true] {
                    let mut state = fresh.clone();
                    state
                        .live_execution_phase_by_channel
                        .insert(CHANNEL.into(), ChannelPhase::Revoked);
                    if marked {
                        state.live_revoked_execution_channels.insert(CHANNEL.into());
                    }
                    if activation {
                        state
                            .live_activation_receipt_by_channel
                            .insert(CHANNEL.into(), "activation".into());
                    }
                    let mut machine = Authority::recover_from_state(state.clone())
                        .expect("revoked mode without a stage");
                    assert!(
                        matches!(
                            machine.apply(stage_input()),
                            Err(Error::GuardRejected { .. })
                        ),
                        "phase={phase:?}, marked={marked}, activation={activation}"
                    );
                    assert_eq!(machine.state(), &state);
                    refused_bind(&mut machine, 0);
                }
            }

            let mut marker_only = fresh;
            marker_only
                .live_revoked_execution_channels
                .insert(CHANNEL.into());
            assert!(matches!(
                Authority::recover_from_state(marker_only),
                Err(Error::RecoveredStateInvariantRejected {
                    invariant: "live_execution_phase_is_explicit_and_revocation_is_terminal",
                    ..
                })
            ));
        }
    }

    fn revoke(machine: &mut Authority) {
        machine
            .apply(Input::RevokeLiveChannelCloseCustody {
                session_id: SESSION.into(),
                channel_id: CHANNEL.into(),
                pending_receipt: Some(RECEIPT.into()),
                activation_receipt: None,
            })
            .expect("revoke pending custody");
        assert!(
            machine
                .state()
                .live_revoked_execution_channels
                .contains(CHANNEL)
        );
        assert_eq!(
            machine.state().live_execution_phase_by_channel.get(CHANNEL),
            Some(&ChannelPhase::Revoked)
        );
        assert_eq!(
            machine
                .state()
                .live_channel_session_by_channel
                .get(CHANNEL)
                .map(String::as_str),
            Some(SESSION)
        );
        assert_eq!(
            machine
                .state()
                .live_experimental_pending_receipt_by_channel
                .get(CHANNEL)
                .map(String::as_str),
            Some(RECEIPT)
        );
        assert!(
            !machine
                .state()
                .live_experimental_staged_runtime_by_channel
                .contains_key(CHANNEL)
        );
        assert!(
            !machine
                .state()
                .live_execution_runtime_id_by_channel
                .contains_key(CHANNEL)
        );
        assert!(
            !machine
                .state()
                .live_activation_receipt_by_channel
                .contains_key(CHANNEL)
        );
    }

    fn refused_bind(machine: &mut Authority, cursor: u64) {
        let before = machine.state().clone();
        assert!(matches!(
            machine.apply(bind(cursor)),
            Err(Error::GuardRejected { .. })
        ));
        assert_eq!(
            machine.state(),
            &before,
            "refusal changes no custody or cursor"
        );
        Authority::recover_from_state(machine.state().clone()).expect("refusal preserves recovery");
    }

    #[test]
    fn ordinary_live_execution_binding_still_admits_and_rejects_duplicates() {
        for phase in PHASES {
            let mut machine = opened(phase);
            let bound = machine.apply(bind(0)).expect("ordinary bind");
            assert!(matches!(
                bound.effects(),
                [Effect::LiveExecutionChannelBound { .. }]
            ));
            assert_eq!(machine.state().lifecycle_phase, phase);
            assert_eq!(
                machine.state().live_execution_phase_by_channel.get(CHANNEL),
                Some(&ChannelPhase::Active)
            );
            refused_bind(&mut machine, 0);
        }
    }

    #[test]
    fn revoked_pending_custody_cannot_be_rebound_as_ordinary_execution() {
        for phase in PHASES {
            for replay in [false, true] {
                let mut machine = opened(phase);
                stage(&mut machine);
                // Existing stage exclusion is a control: it disappears on
                // revoke, so it cannot protect the failing final bind.
                refused_bind(&mut machine, 0);
                revoke(&mut machine);
                if replay {
                    machine
                        .apply(Input::BeginLiveCloseReplay {
                            session_id: SESSION.into(),
                            channel_id: CHANNEL.into(),
                        })
                        .expect("close replay does not restore execution authority");
                }
                let mut recovered = Authority::recover_from_state(machine.state().clone())
                    .expect("revoked custody is a valid recovery state");
                for cursor in [0, 1] {
                    refused_bind(&mut machine, cursor);
                    refused_bind(&mut recovered, cursor);
                }
            }
        }
    }

    #[test]
    fn recovered_revoked_phase_without_marker_still_refuses_ordinary_binding() {
        for phase in PHASES {
            let mut machine = opened(phase);
            stage(&mut machine);
            revoke(&mut machine);
            let mut state = machine.state().clone();
            // The invariant is marker => Revoked, not its converse. Keep
            // the admitted full-state recovery contract rather than rejecting
            // this state or silently manufacturing a permanent marker.
            state.live_revoked_execution_channels.remove(CHANNEL);
            let mut recovered = Authority::recover_from_state(state)
                .expect("phase-only revoked custody is recoverable");
            refused_bind(&mut recovered, 0);
            assert!(
                !recovered
                    .state()
                    .live_revoked_execution_channels
                    .contains(CHANNEL)
            );
        }
    }
}
