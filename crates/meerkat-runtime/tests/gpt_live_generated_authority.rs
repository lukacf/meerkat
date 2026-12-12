//! Behavioral tests for the catalog-owned GPT Live machine region.

#![allow(clippy::expect_used, clippy::panic)]

#[cfg(feature = "live")]
use meerkat_live::{LiveChannelId, LiveSidebandTurnRef};
use meerkat_runtime::meerkat_machine::dsl as mm;

const SESSION: &str = "session-live-authority";
const CHANNEL: &str = "channel-live-authority";
const INTERACTION: &str = "interaction-live-authority";
const PROVIDER_TURN: &str = "opaque-provider-turn";
const WORKER: &str = "live-worker-authority";

fn runtime_id() -> mm::AgentRuntimeId {
    mm::AgentRuntimeId("runtime-live-authority".to_string())
}

fn fence() -> mm::FenceToken {
    mm::FenceToken(41)
}

fn generation() -> mm::Generation {
    mm::Generation(7)
}

fn operation_id() -> mm::OperationId {
    mm::OperationId("operation-live-authority".to_string())
}

fn identity() -> mm::SessionLlmIdentity {
    mm::SessionLlmIdentity {
        model: "experimental-live".to_string(),
        provider: mm::Provider::OpenAI,
        self_hosted_server_id: None,
        provider_params_repr: None,
        auth_binding: None,
    }
}

fn opened_authority() -> mm::MeerkatMachineAuthority {
    let mut state = mm::MeerkatMachineState {
        lifecycle_phase: mm::MeerkatPhase::Idle,
        session_id: Some(mm::SessionId(SESSION.to_string())),
        active_runtime_id: Some(runtime_id()),
        active_fence_token: Some(fence()),
        active_runtime_generation: Some(generation()),
        live_delegation_channel_worker_cap:
            meerkat_runtime::live_execution::LIVE_DELEGATION_CHANNEL_WORKER_CAP,
        ..Default::default()
    };
    state
        .live_active_channel_by_session
        .insert(SESSION.to_string(), CHANNEL.to_string());
    state
        .live_channel_session_by_channel
        .insert(CHANNEL.to_string(), SESSION.to_string());
    state
        .live_channel_identity_by_channel
        .insert(CHANNEL.to_string(), identity());
    mm::MeerkatMachineAuthority::recover_from_state(state)
        .expect("seed state satisfies generated invariants")
}

fn apply(
    authority: &mut mm::MeerkatMachineAuthority,
    input: mm::MeerkatMachineInput,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    mm::MeerkatMachineMutator::apply(authority, input)
}

fn bind_only(authority: &mut mm::MeerkatMachineAuthority) {
    apply(
        authority,
        mm::MeerkatMachineInput::BindLiveExecutionChannel {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor: 0,
        },
    )
    .expect("exact runtime binding is admitted");
}

fn stage_experimental(authority: &mut mm::MeerkatMachineAuthority, canonical_seed_cursor: u64) {
    apply(
        authority,
        mm::MeerkatMachineInput::ResolveLiveExecutionModeAdmission {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            profile_id: "test-function-bridge".to_string(),
            requested_mode: mm::LiveExecutionMode::FunctionBridge,
            function_bridge_available: true,
            client_context_available: false,
        },
    )
    .expect("function bridge mode is independently qualified");
    apply(
        authority,
        mm::MeerkatMachineInput::StageExperimentalLiveExecution {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor,
            pending_receipt: "pending-receipt".to_string(),
        },
    )
    .expect("strict experimental execution is staged before provider answer");
    apply(
        authority,
        mm::MeerkatMachineInput::RegisterLivePlaybackOwner {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            owner_id: "playback-owner".to_string(),
            readiness_id: "playback-readiness".to_string(),
            pending_receipt: "pending-receipt".to_string(),
        },
    )
    .expect("playback owner is ready while execution remains pending");
}

fn bind_experimental(authority: &mut mm::MeerkatMachineAuthority, canonical_seed_cursor: u64) {
    stage_experimental(authority, canonical_seed_cursor);
    apply(
        authority,
        mm::MeerkatMachineInput::RecordLiveWebrtcAnswerAcceptedAndBindExecution {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            answer_observation_sequence: 1,
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor,
            activation_receipt: "activation-receipt".to_string(),
        },
    )
    .expect("provider answer and acknowledged seed bind experimental execution atomically");
}

fn register_recovery_playback_owner(
    authority: &mut mm::MeerkatMachineAuthority,
    channel_id: &str,
    pending_receipt: &str,
) {
    apply(
        authority,
        mm::MeerkatMachineInput::RegisterLivePlaybackOwner {
            session_id: SESSION.into(),
            channel_id: channel_id.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            owner_id: format!("owner:{channel_id}"),
            readiness_id: format!("ready:{channel_id}"),
            pending_receipt: pending_receipt.into(),
        },
    )
    .expect("replacement has an exact ready playback owner");
}

fn bind_and_admit(authority: &mut mm::MeerkatMachineAuthority) {
    bind_only(authority);
    admit_provider_turn_delegation(authority);
}

fn confirm_delegation_transcript(authority: &mut mm::MeerkatMachineAuthority) {
    apply(
        authority,
        mm::MeerkatMachineInput::ReconcileLiveDelegationTranscript {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            final_transcript_committed: true,
            normalized_digest_matches: true,
        },
    )
    .expect("canonical final transcript confirms the exact operation before worker start");
}

fn prepare_confirmed_completed_worker(authority: &mut mm::MeerkatMachineAuthority) {
    prepare_confirmed_completed_worker_with_ownership(
        authority,
        mm::LiveDelegationWorkerOwnership::OwnedMember,
    );
}

#[test]
fn existing_member_custody_survives_generated_retirement_and_recovery() {
    let mut authority = opened_authority();
    bind_and_admit(&mut authority);
    prepare_confirmed_completed_worker_with_ownership(
        &mut authority,
        mm::LiveDelegationWorkerOwnership::ExistingMember,
    );
    let mut recovered = mm::MeerkatMachineAuthority::recover_from_state(authority.state().clone())
        .expect("restore generated member custody");
    assert!(
        recovered
            .state()
            .live_delegation_existing_member_operations
            .contains(&operation_id())
    );
    assert!(
        recovered
            .state()
            .live_delegation_result_eligible_operations
            .contains(&operation_id())
    );
    assert_eq!(
        recovered
            .state()
            .live_delegation_worker_phase_by_operation
            .get(&operation_id()),
        Some(&mm::LiveDelegationWorkerPhase::Retired)
    );
    assert!(
        apply(
            &mut recovered,
            mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerStart {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: INTERACTION.to_string(),
                operation_id: operation_id(),
                provider_turn_correlation: PROVIDER_TURN.to_string(),
                worker_identity: WORKER.to_string(),
                worker_ownership: mm::LiveDelegationWorkerOwnership::OwnedMember,
            }
        )
        .is_err(),
        "a restarted host cannot change borrowed custody into ownership"
    );
}

fn prepare_confirmed_completed_worker_with_ownership(
    authority: &mut mm::MeerkatMachineAuthority,
    worker_ownership: mm::LiveDelegationWorkerOwnership,
) {
    confirm_delegation_transcript(authority);
    apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            worker_identity: WORKER.to_string(),
            worker_ownership,
        },
    )
    .expect("exact worker start is authorized");
    apply(
        authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            started: true,
        },
    )
    .expect("worker start is recorded");
    apply(
        authority,
        mm::MeerkatMachineInput::RecordLiveDelegationWorkerTerminal {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            terminal: mm::LiveDelegationWorkerTerminalKind::Completed,
        },
    )
    .expect("completed worker terminal is recorded after transcript confirmation");
    apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
        },
    )
    .expect("terminal worker retirement is authorized");
    apply(
        authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            retired: true,
        },
    )
    .expect("worker retirement clears only channel serialization state");
}

#[cfg(feature = "live")]
#[test]
fn replacement_channel_accepts_reset_provider_local_turn_ref_and_fences_stale_source() {
    const REPLACEMENT: &str = "channel-live-authority-replacement";
    const INTERACTION_A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const INTERACTION_B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

    let mut authority = opened_authority();
    bind_only(&mut authority);
    let channel_a = LiveChannelId::new(CHANNEL);
    let turn_a = LiveSidebandTurnRef::__from_provider_observation(
        &channel_a,
        "turn:1".to_string(),
        "private-provider-turn-a".to_string(),
    )
    .expect("channel A provider turn");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION_A.to_string(),
            provider_turn_ref: turn_a.adapter_key().to_string(),
        },
    )
    .expect("channel A first provider turn is admitted");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: turn_a.adapter_key().to_string(),
        },
    )
    .expect("channel A provider turn completes");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
        },
    )
    .expect("channel A closes before replacement admission");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: REPLACEMENT.to_string(),
            llm_identity: identity(),
            member_turn_reasoning: None,
        },
    )
    .expect("channel B open admission");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::BindLiveExecutionChannel {
            session_id: SESSION.to_string(),
            channel_id: REPLACEMENT.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor: 0,
        },
    )
    .expect("channel B binds the same runtime incarnation");

    let channel_b = LiveChannelId::new(REPLACEMENT);
    let turn_b = LiveSidebandTurnRef::__from_provider_observation(
        &channel_b,
        "turn:1".to_string(),
        "private-provider-turn-b".to_string(),
    )
    .expect("channel B provider turn");
    assert_ne!(
        turn_a.adapter_key(),
        turn_b.adapter_key(),
        "the authoritative channel incarnation namespaces a reset provider-local ref"
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: REPLACEMENT.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION_B.to_string(),
            provider_turn_ref: turn_b.adapter_key().to_string(),
        },
    )
    .expect("channel B first provider turn is admitted despite its reset local ref");

    let stale_a_turn = LiveSidebandTurnRef::__from_provider_observation(
        &channel_a,
        "turn:2".to_string(),
        "private-stale-provider-turn-a".to_string(),
    )
    .expect("stale channel A provider turn");
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: "cccccccc-cccc-4ccc-8ccc-cccccccccccc".to_string(),
                provider_turn_ref: stale_a_turn.adapter_key().to_string(),
            },
        )
        .is_err(),
        "closed channel A cannot publish after B becomes active"
    );
    assert_eq!(
        authority
            .state()
            .live_active_interaction_by_channel
            .get(REPLACEMENT)
            .map(String::as_str),
        Some(INTERACTION_B),
        "stale A rejection cannot mutate B's admitted interaction"
    );
}

#[test]
fn assistant_turn_freezes_completed_user_interaction_before_next_user_turn() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    let user_one = "11111111-1111-4111-8111-111111111111";
    let user_two = "22222222-2222-4222-8222-222222222222";
    let user_turn_one = "provider-user-turn-one";
    let assistant_turn_one = "provider-assistant-turn-one";

    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: user_one.to_string(),
            provider_turn_ref: user_turn_one.to_string(),
        },
    )
    .expect("first foreground user interaction starts");

    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::ObserveLiveAssistantTurnStarted {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                assistant_turn_ref: assistant_turn_one.to_string(),
                candidate_interaction_id: "unused-candidate".to_string(),
            },
        )
        .is_err(),
        "fork-inverted assistant start cannot bypass the user-finish authority boundary"
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: user_turn_one.to_string(),
        },
    )
    .expect("exact user finish opens one awaiting-assistant slot");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveAssistantTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            assistant_turn_ref: assistant_turn_one.to_string(),
            candidate_interaction_id: "unused-candidate".to_string(),
        },
    )
    .expect("assistant start consumes the exact awaiting response slot");

    let context_only = apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveAssistantTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            assistant_turn_ref: "unsolicited-assistant-turn".to_string(),
            candidate_interaction_id: "assistant-only-interaction".to_string(),
        },
    )
    .expect("later output receives its own provider-initiated attribution");
    assert!(context_only.effects().iter().any(|effect| matches!(effect,
        mm::MeerkatMachineEffect::LiveAssistantTurnStarted {
            interaction_id,
            origin: mm::LiveAssistantTurnOrigin::ProviderInitiated,
            ..
        } if interaction_id == "assistant-only-interaction"
    )));
    assert_eq!(
        authority
            .state()
            .live_assistant_origin_by_turn
            .get(assistant_turn_one),
        Some(&mm::LiveAssistantTurnOrigin::ForegroundCorrelated),
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: user_two.to_string(),
            provider_turn_ref: "provider-user-turn-two".to_string(),
        },
    )
    .expect("second user interaction starts after assistant correlation freezes");

    assert_eq!(
        authority
            .state()
            .live_assistant_interaction_by_turn
            .get(assistant_turn_one)
            .map(String::as_str),
        Some(user_one),
        "User2 cannot overwrite Assistant1 playback attribution"
    );
    assert_eq!(
        authority
            .state()
            .live_active_interaction_by_channel
            .get(CHANNEL)
            .map(String::as_str),
        Some(user_two),
        "the next foreground turn remains independently active"
    );
}

fn admit_provider_turn_delegation(authority: &mut mm::MeerkatMachineAuthority) {
    apply(
        authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("typed provider turn is joined to one interaction before delegation");
    apply(
        authority,
        mm::MeerkatMachineInput::AdmitLiveDelegation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            delegation_identity_present: true,
            actionable_input_present: true,
            exact_join: true,
        },
    )
    .expect("exact delegation and actionable input join is admitted");
}

fn bind_and_legacy_atomic_admit(authority: &mut mm::MeerkatMachineAuthority) {
    bind_only(authority);
    apply(
        authority,
        mm::MeerkatMachineInput::AdmitLiveInteractionDelegation {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            delegation_identity_present: true,
            actionable_input_present: true,
            exact_join: true,
        },
    )
    .expect("legacy atomic interaction and delegation fixture is admitted");
}

fn enqueue_mirror_row(
    authority: &mut mm::MeerkatMachineAuthority,
    append_id: &str,
    canonical_cursor: u64,
) {
    enqueue_sourced_mirror_row(
        authority,
        append_id,
        canonical_cursor,
        mm::LiveContextRowSource::Conversation,
    );
}

fn enqueue_sourced_mirror_row(
    authority: &mut mm::MeerkatMachineAuthority,
    append_id: &str,
    canonical_cursor: u64,
    row_source: mm::LiveContextRowSource,
) {
    apply(
        authority,
        mm::MeerkatMachineInput::EnqueueLiveContextRow {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: append_id.to_string(),
            canonical_cursor,
            content_digest: format!("digest-{append_id}"),
            commit_authority_token: format!("commit-{append_id}"),
            disposition: mm::LiveContextRowDisposition::MirrorParentText,
            payload_availability: mm::LiveContextPayloadAvailability::Materializable,
            row_source,
            // Runtime work output is the assistant's reply to injected
            // context; a conversational mirror row here is the user's text.
            row_author: if row_source == mm::LiveContextRowSource::RuntimeWork {
                mm::LiveContextRowAuthor::Assistant
            } else {
                mm::LiveContextRowAuthor::User
            },
            observation_id: None,
        },
    )
    .expect("canonical committed row enters generated outbox");
}

fn stage_bootstrap(authority: &mut mm::MeerkatMachineAuthority, reserved_cursor: u64) {
    stage_experimental(authority, 0);
    apply(
        authority,
        mm::MeerkatMachineInput::BeginLiveContextPreparation {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
            lease_id: "bootstrap-job".into(),
            reserved_cursor,
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
        },
    )
    .expect("reserve exact source without claiming delivery");
}

fn activate_bootstrap(authority: &mut mm::MeerkatMachineAuthority) {
    apply(
        authority,
        mm::MeerkatMachineInput::RecordLiveWebrtcAnswerAcceptedAndBindExecution {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
            answer_observation_sequence: 1,
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor: 0,
            activation_receipt: "activation-receipt".into(),
        },
    )
    .expect("audio activates while summary is still preparing");
}

/// The user speaks on the bound channel: one provider user turn, started and
/// completed. Startup history that missed the provider open is released by
/// this fact, a client delegation admission, or a queued row the channel will
/// voice, and by nothing else; the identities are unique per call so a test
/// may speak more than once.
fn user_speaks(authority: &mut mm::MeerkatMachineAuthority) {
    user_speaks_on(authority, CHANNEL);
}

/// The same fact on an exact channel. A recovery replacement is a new channel:
/// the user's speech on the closing channel releases nothing on it, so the
/// recovery summary too waits for the user to speak there.
fn user_speaks_on(authority: &mut mm::MeerkatMachineAuthority, channel: &str) {
    static SPOKEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let ordinal = SPOKEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let turn = format!("bootstrap-user-turn-{ordinal}");
    apply(
        authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: channel.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: format!("bootstrap-user-interaction-{ordinal}"),
            provider_turn_ref: turn.clone(),
        },
    )
    .expect("the user's first turn starts on the active channel");
    apply(
        authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: channel.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: turn,
        },
    )
    .expect("the user's first turn completes");
}

fn authorize_bootstrap(authority: &mut mm::MeerkatMachineAuthority, reserved_cursor: u64) {
    apply(
        authority,
        mm::MeerkatMachineInput::GenerateLiveContextPreparation {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
            lease_id: "bootstrap-job".into(),
        },
    )
    .expect("one captured source starts generation");
    // Delivery waits for the conversation to exist: the user has spoken.
    user_speaks(authority);
    apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextBootstrapAppend {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
            lease_id: "bootstrap-job".into(),
            append_id: "bootstrap-append".into(),
            content_digest: "exact-summary-digest".into(),
            reserved_cursor,
        },
    )
    .expect("quiet summary receives its exact independent append authority");
}

fn resolve_bootstrap(
    authority: &mut mm::MeerkatMachineAuthority,
    reserved_cursor: u64,
    observation: mm::LiveContextAppendObservation,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    if observation == mm::LiveContextAppendObservation::Delivered {
        record_bootstrap_cut(
            authority,
            CHANNEL,
            "bootstrap-job",
            "bootstrap-append",
            "exact-summary-digest",
            reserved_cursor,
        )?;
    }
    let input = bootstrap_resolution_input(
        authority,
        CHANNEL,
        "bootstrap-job",
        "bootstrap-append",
        "exact-summary-digest",
        reserved_cursor,
        observation,
    );
    apply(authority, input)
}

fn record_source(
    authority: &mut mm::MeerkatMachineAuthority,
    channel: &str,
    lease: &str,
    id: &str,
) -> String {
    apply(
        authority,
        mm::MeerkatMachineInput::RecordLiveContextObservation {
            session_id: SESSION.into(),
            channel_id: channel.into(),
            lease_id: lease.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            observation_id: id.into(),
            observation_namespace: lease.into(),
            observation_channel_id: channel.into(),
        },
    )
    .expect("record source admission before projection");
    id.into()
}

#[test]
fn observation_counter_preserves_full_u64_range_and_exhaustion() {
    let input = |id: &str| mm::MeerkatMachineInput::RecordLiveContextObservation {
        session_id: SESSION.into(),
        channel_id: CHANNEL.into(),
        lease_id: "bootstrap-job".into(),
        runtime_id: runtime_id(),
        fence_token: fence(),
        generation: generation(),
        observation_id: id.into(),
        observation_namespace: "bootstrap-job".into(),
        observation_channel_id: CHANNEL.into(),
    };
    for counter in [i32::MAX as u64 + 1, u64::MAX - 1, u64::MAX] {
        let mut authority = opened_authority();
        stage_bootstrap(&mut authority, 3);
        let mut state = authority.state().clone();
        state
            .live_context_observation_counter_by_channel
            .insert(CHANNEL.into(), counter);
        let mut authority = mm::MeerkatMachineAuthority::recover_from_state(state)
            .expect("high observation counters satisfy generated recovery invariants");
        let before = authority.state().clone();
        let recorded = apply(&mut authority, input("boundary-observation"));
        if counter == u64::MAX {
            assert!(matches!(
                recorded,
                Err(mm::MeerkatMachineTransitionError::GuardRejected { .. })
            ));
            assert_eq!(authority.state(), &before);
            continue;
        }

        let recorded = recorded.expect("fresh observation below u64::MAX is admitted");
        assert_eq!(
            recorded.effects(),
            &[mm::MeerkatMachineEffect::LiveContextObservationRecorded {
                session_id: SESSION.into(),
                channel_id: CHANNEL.into(),
                lease_id: "bootstrap-job".into(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                observation_id: "boundary-observation".into(),
                ordinal: counter + 1,
            }]
        );
        assert_eq!(
            authority
                .state()
                .live_context_observation_counter_by_channel[CHANNEL],
            counter + 1
        );
        assert_eq!(
            authority.state().live_context_observation_ordinal_by_id["boundary-observation"],
            counter + 1
        );
        let after = authority.state().clone();
        let replay = apply(&mut authority, input("boundary-observation"))
            .expect("exact replay remains admitted even at u64::MAX");
        assert_eq!(replay.effects(), recorded.effects());
        assert_eq!(authority.state(), &after);
        if counter == u64::MAX - 1 {
            assert!(matches!(
                apply(&mut authority, input("fresh-after-exhaustion")),
                Err(mm::MeerkatMachineTransitionError::GuardRejected { .. })
            ));
            assert_eq!(authority.state(), &after);
        }
    }
}

#[test]
fn observation_counter_exhaustion_does_not_relax_replay_scope() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    let mut state = authority.state().clone();
    state
        .live_context_observation_counter_by_channel
        .insert(CHANNEL.into(), u64::MAX - 1);
    let mut authority = mm::MeerkatMachineAuthority::recover_from_state(state)
        .expect("high observation counter satisfies generated recovery invariants");
    record_source(&mut authority, CHANNEL, "bootstrap-job", "last-observation");
    let exhausted = authority.state().clone();

    for mismatch in [
        "session",
        "channel",
        "lease",
        "runtime",
        "fence",
        "generation",
        "namespace",
        "observation_channel",
    ] {
        let mut input = mm::MeerkatMachineInput::RecordLiveContextObservation {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
            lease_id: "bootstrap-job".into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            observation_id: "last-observation".into(),
            observation_namespace: "bootstrap-job".into(),
            observation_channel_id: CHANNEL.into(),
        };
        let mm::MeerkatMachineInput::RecordLiveContextObservation {
            session_id,
            channel_id,
            lease_id,
            runtime_id,
            fence_token,
            generation,
            observation_namespace,
            observation_channel_id,
            ..
        } = &mut input
        else {
            unreachable!()
        };
        match mismatch {
            "session" => *session_id = "wrong-session".into(),
            "channel" => *channel_id = "wrong-channel".into(),
            "lease" => *lease_id = "wrong-lease".into(),
            "runtime" => *runtime_id = mm::AgentRuntimeId("wrong-runtime".into()),
            "fence" => *fence_token = mm::FenceToken(fence_token.0 + 1),
            "generation" => *generation = mm::Generation(generation.0 + 1),
            "namespace" => *observation_namespace = "wrong-namespace".into(),
            "observation_channel" => *observation_channel_id = "wrong-channel".into(),
            _ => unreachable!(),
        }
        assert!(
            matches!(
                apply(&mut authority, input),
                Err(mm::MeerkatMachineTransitionError::GuardRejected { .. })
            ),
            "{mismatch} mismatch must not replay an exhausted observation"
        );
        assert_eq!(authority.state(), &exhausted, "{mismatch}");
    }
}

fn record_bootstrap_cut(
    authority: &mut mm::MeerkatMachineAuthority,
    channel: &str,
    lease: &str,
    append: &str,
    digest: &str,
    reserved_cursor: u64,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    apply(
        authority,
        mm::MeerkatMachineInput::RecordLiveContextBootstrapAckCut {
            session_id: SESSION.into(),
            channel_id: channel.into(),
            lease_id: lease.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: append.into(),
            content_digest: digest.into(),
            reserved_cursor,
        },
    )
}

fn bootstrap_resolution_input(
    authority: &mm::MeerkatMachineAuthority,
    channel: &str,
    lease: &str,
    append: &str,
    digest: &str,
    reserved_cursor: u64,
    observation: mm::LiveContextAppendObservation,
) -> mm::MeerkatMachineInput {
    let state = authority.state();
    let mut retained_cursors = state.live_context_queued_cursor_by_append.clone();
    if observation == mm::LiveContextAppendObservation::Delivered {
        retained_cursors.retain(|id, cursor| {
            state
                .live_context_queued_session_by_append
                .get(id)
                .map(String::as_str)
                != Some(SESSION)
                || *cursor > reserved_cursor
        });
    }
    let mut retained_sessions = state.live_context_queued_session_by_append.clone();
    retained_sessions.retain(|id, _| retained_cursors.contains_key(id));
    let mut retained_digests = state.live_context_queued_digest_by_append.clone();
    retained_digests.retain(|id, _| retained_cursors.contains_key(id));
    let mut retained_commits = state.live_context_queued_commit_token_by_append.clone();
    retained_commits.retain(|id, _| retained_cursors.contains_key(id));
    let mut retained_dispositions = state.live_context_queued_disposition_by_append.clone();
    retained_dispositions.retain(|id, _| retained_cursors.contains_key(id));
    let mut retained_append_by_cursor = state.live_context_queued_append_by_cursor.clone();
    retained_append_by_cursor.retain(|_, id| retained_cursors.contains_key(id));
    mm::MeerkatMachineInput::ResolveLiveContextBootstrapAppend {
        session_id: SESSION.into(),
        channel_id: channel.into(),
        lease_id: lease.into(),
        append_id: append.into(),
        content_digest: digest.into(),
        reserved_cursor,
        observation,
        retained_sessions,
        retained_cursors,
        retained_digests,
        retained_commits,
        retained_dispositions,
        retained_append_by_cursor,
    }
}

#[test]
fn bootstrap_reserved_prefix_is_not_delivered_and_media_activates_independently() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 5);
    assert_eq!(
        authority.state().live_context_reserved_cursor_by_channel[CHANNEL],
        5
    );
    assert!(
        !authority
            .state()
            .live_context_cursor_by_channel
            .contains_key(CHANNEL)
    );
    activate_bootstrap(&mut authority);
    assert_eq!(
        authority.state().live_execution_phase_by_channel[CHANNEL],
        mm::LiveExecutionChannelPhase::Active
    );
    assert_eq!(authority.state().live_context_cursor_by_channel[CHANNEL], 0);
    enqueue_mirror_row(&mut authority, "tail-6", 6);
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::BeginLiveContextPreparation {
                session_id: SESSION.into(),
                channel_id: CHANNEL.into(),
                lease_id: "restart".into(),
                reserved_cursor: 6,
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
            }
        )
        .is_err(),
        "source append never restarts capture"
    );
    authorize_bootstrap(&mut authority, 5);
    assert_eq!(authority.state().live_context_cursor_by_channel[CHANNEL], 0);
    assert!(
        resolve_bootstrap(
            &mut authority,
            6,
            mm::LiveContextAppendObservation::Delivered
        )
        .is_err()
    );
    resolve_bootstrap(
        &mut authority,
        5,
        mm::LiveContextAppendObservation::Delivered,
    )
    .expect("exact ACK");
    assert_eq!(authority.state().live_context_cursor_by_channel[CHANNEL], 5);
    assert_eq!(
        authority.state().live_context_preparation_phase_by_channel[CHANNEL],
        mm::LiveContextPreparationPhase::ProviderAcknowledged
    );
    assert!(
        resolve_bootstrap(
            &mut authority,
            5,
            mm::LiveContextAppendObservation::Delivered
        )
        .is_err(),
        "one-shot ACK"
    );
}

#[test]
fn bootstrap_ack_does_not_reassert_fresh_already_heard_live_output() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    activate_bootstrap(&mut authority);
    authorize_bootstrap(&mut authority, 3);
    resolve_bootstrap(
        &mut authority,
        3,
        mm::LiveContextAppendObservation::Delivered,
    )
    .expect("historical summary acknowledged");

    let queued = apply(
        &mut authority,
        mm::MeerkatMachineInput::EnqueueLiveContextRow {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "fresh-post-bootstrap-speech".into(),
            canonical_cursor: 4,
            content_digest: "new-native-output".into(),
            commit_authority_token: "post-bootstrap-commit".into(),
            disposition: mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
            payload_availability: mm::LiveContextPayloadAvailability::Materializable,
            row_source: mm::LiveContextRowSource::Conversation,
            row_author: mm::LiveContextRowAuthor::User,
            observation_id: None,
        },
    )
    .expect("fresh native speech remains canonical after bootstrap");
    assert!(
        queued.effects().iter().any(|effect| matches!(
            effect,
            mm::MeerkatMachineEffect::LiveContextRowQueued {
                disposition: mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
                ..
            }
        )),
        "fresh post-bootstrap speech must not become a new provider context append"
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AdvanceLiveContextCanonicalCoverage {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "fresh-post-bootstrap-speech".into(),
            previous_cursor: 3,
            next_cursor: 4,
            disposition: mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
        },
    )
    .expect("already-heard fresh speech advances coverage without provider I/O");
}

fn enqueue_observed_row(
    authority: &mut mm::MeerkatMachineAuthority,
    append: &str,
    cursor: u64,
    disposition: mm::LiveContextRowDisposition,
    observation_id: Option<&str>,
) {
    apply(
        authority,
        mm::MeerkatMachineInput::EnqueueLiveContextRow {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: append.into(),
            canonical_cursor: cursor,
            content_digest: format!("digest-{append}"),
            commit_authority_token: format!("commit-{append}"),
            disposition,
            payload_availability: mm::LiveContextPayloadAvailability::Materializable,
            row_source: mm::LiveContextRowSource::Conversation,
            // Assistant observations are the assistant's; the rows these
            // tests enqueue as already present are heard user speech.
            row_author: if disposition == mm::LiveContextRowDisposition::AssistantObservation {
                mm::LiveContextRowAuthor::Assistant
            } else {
                mm::LiveContextRowAuthor::User
            },
            observation_id: observation_id.map(str::to_string),
        },
    )
    .expect("enqueue observed canonical row");
}

/// Acknowledged late summary (cursor 3) with two sources heard while it was
/// pending: user speech `heard-user` and assistant speech `heard-assistant`.
fn acknowledged_summary_with_heard_sources() -> mm::MeerkatMachineAuthority {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    activate_bootstrap(&mut authority);
    record_source(&mut authority, CHANNEL, "bootstrap-job", "heard-user");
    record_source(&mut authority, CHANNEL, "bootstrap-job", "heard-assistant");
    authorize_bootstrap(&mut authority, 3);
    record_bootstrap_cut(
        &mut authority,
        CHANNEL,
        "bootstrap-job",
        "bootstrap-append",
        "exact-summary-digest",
        3,
    )
    .expect("native ACK cut");
    resolve_bootstrap(
        &mut authority,
        3,
        mm::LiveContextAppendObservation::Delivered,
    )
    .expect("summary ACK");
    authority
}

/// Authorize the queued row at `next_cursor` and report the edge's
/// `superseded_by_heard_speech` flag.
fn authorize_superseded_flag(
    authority: &mut mm::MeerkatMachineAuthority,
    append_id: &str,
    next_cursor: u64,
) -> bool {
    let authorized = apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: append_id.into(),
            previous_cursor: next_cursor - 1,
            next_cursor,
        },
    )
    .expect("queued outbox head is authorized");
    authorized
        .effects()
        .iter()
        .find_map(|effect| match effect {
            mm::MeerkatMachineEffect::LiveContextAppendAuthorized {
                append_id: authorized_append,
                superseded_by_heard_speech,
                ..
            } if authorized_append == append_id => Some(*superseded_by_heard_speech),
            _ => None,
        })
        .expect("authorized edge reports supersession")
}

fn resolve_delivered(authority: &mut mm::MeerkatMachineAuthority, append_id: &str, cursor: u64) {
    apply(
        authority,
        mm::MeerkatMachineInput::ResolveLiveContextAppend {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: append_id.into(),
            previous_cursor: cursor - 1,
            next_cursor: cursor,
            replacement_channel_id: String::new(),
            canonical_seed_cursor: 0,
            observation: mm::LiveContextAppendObservation::Delivered,
        },
    )
    .expect("exact append ACK");
}

/// A typed row followed by user speech heard while the summary was pending
/// is authorized by the superseded edge; its complement edge reports false.
#[test]
fn later_heard_user_speech_supersedes_a_held_typed_row() {
    let mut authority = acknowledged_summary_with_heard_sources();
    enqueue_mirror_row(&mut authority, "typed", 4);
    enqueue_observed_row(
        &mut authority,
        "spoken",
        5,
        mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
        Some("heard-user"),
    );
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["spoken"],
        mm::LiveContextRowDisposition::ReassertCausalTail
    );
    assert!(authorize_superseded_flag(&mut authority, "typed", 4));
    resolve_delivered(&mut authority, "typed", 4);
    assert!(
        !authorize_superseded_flag(&mut authority, "spoken", 5),
        "a replayed heard row is never itself superseded"
    );
}

/// S99 with the text chat (#1623): a host-typed row queues as the quiet
/// ReplayTextChat and is still a typed row, so later heard user speech
/// supersedes it through the same generated edge.
#[test]
fn later_heard_user_speech_supersedes_a_held_text_chat_row() {
    let mut authority = acknowledged_summary_with_heard_sources();
    enqueue_sourced_mirror_row(
        &mut authority,
        "typed",
        4,
        mm::LiveContextRowSource::TextChat,
    );
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["typed"],
        mm::LiveContextRowDisposition::ReplayTextChat
    );
    enqueue_observed_row(
        &mut authority,
        "spoken",
        5,
        mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
        Some("heard-user"),
    );
    assert!(authorize_superseded_flag(&mut authority, "typed", 4));
}

/// A text-chat row with only the assistant's own speech after it is not
/// superseded: it is authorized as ordinary quiet text-chat context.
#[test]
fn later_assistant_output_does_not_supersede_a_text_chat_row() {
    let mut authority = acknowledged_summary_with_heard_sources();
    enqueue_sourced_mirror_row(
        &mut authority,
        "typed",
        4,
        mm::LiveContextRowSource::TextChat,
    );
    enqueue_observed_row(
        &mut authority,
        "assistant",
        5,
        mm::LiveContextRowDisposition::AssistantObservation,
        Some("heard-assistant"),
    );
    assert!(!authorize_superseded_flag(&mut authority, "typed", 4));
}

/// replays while the model talks made it react to each (S99). Only replayed
/// runtime work output is admitted mid-turn.
#[test]
fn replayed_heard_speech_is_deferred_during_a_provider_turn() {
    let mut authority = acknowledged_summary_with_heard_sources();
    enqueue_observed_row(
        &mut authority,
        "spoken",
        4,
        mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
        Some("heard-user"),
    );
    // The user's turn has started and is still open on the provider.
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: "open-user-interaction".into(),
            provider_turn_ref: "open-user-turn".into(),
        },
    )
    .expect("the user's turn starts");
    let deferred = apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "spoken".into(),
            previous_cursor: 3,
            next_cursor: 4,
        },
    )
    .expect("an in-turn replay is deferred, not refused");
    assert!(deferred.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveContextAppendDeferred { append_id, .. } if append_id == "spoken"
    )));
}

/// The assistant's own observed speech replays as ReassertAssistantOutput and
/// never supersedes a typed row.
#[test]
fn later_assistant_output_does_not_supersede_a_typed_row() {
    let mut authority = acknowledged_summary_with_heard_sources();
    enqueue_mirror_row(&mut authority, "typed", 4);
    enqueue_observed_row(
        &mut authority,
        "assistant",
        5,
        mm::LiveContextRowDisposition::AssistantObservation,
        Some("heard-assistant"),
    );
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["assistant"],
        mm::LiveContextRowDisposition::ReassertAssistantOutput
    );
    assert!(!authorize_superseded_flag(&mut authority, "typed", 4));
}

/// A runtime work reply (a job result merged while the call was down)
/// replays as ReplayRuntimeWork and never supersedes a typed row.
#[test]
fn later_runtime_work_reply_does_not_supersede_a_typed_row() {
    let mut authority = acknowledged_summary_with_heard_sources();
    enqueue_mirror_row(&mut authority, "typed", 4);
    enqueue_sourced_mirror_row(
        &mut authority,
        "merged-result-reply",
        5,
        mm::LiveContextRowSource::RuntimeWork,
    );
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["merged-result-reply"],
        mm::LiveContextRowDisposition::ReplayRuntimeWork
    );
    assert!(!authorize_superseded_flag(&mut authority, "typed", 4));
}

/// A later voiced row does not supersede an earlier one; both are voiced in
/// canonical order.
#[test]
fn later_voiced_row_does_not_supersede_a_typed_row() {
    let mut authority = acknowledged_summary_with_heard_sources();
    enqueue_mirror_row(&mut authority, "typed", 4);
    enqueue_mirror_row(&mut authority, "typed-follow-up", 5);
    assert!(!authorize_superseded_flag(&mut authority, "typed", 4));
}

/// User speech at a lower cursor than the typed row is older and does not
/// supersede it. (An equal cursor cannot occur: guard
/// `canonical_cursor_is_unique`.)
#[test]
fn earlier_heard_user_speech_does_not_supersede_a_typed_row() {
    let mut authority = acknowledged_summary_with_heard_sources();
    enqueue_observed_row(
        &mut authority,
        "spoken",
        4,
        mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
        Some("heard-user"),
    );
    enqueue_mirror_row(&mut authority, "typed", 5);
    assert!(!authorize_superseded_flag(&mut authority, "spoken", 4));
    resolve_delivered(&mut authority, "spoken", 4);
    assert!(!authorize_superseded_flag(&mut authority, "typed", 5));
}

#[test]
fn bootstrap_ack_cut_linearizes_before_resolution_and_preserves_delayed_sources() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    activate_bootstrap(&mut authority);
    record_source(&mut authority, CHANNEL, "bootstrap-job", "pre-user");
    record_source(&mut authority, CHANNEL, "bootstrap-job", "pre-assistant");
    authorize_bootstrap(&mut authority, 3);
    record_bootstrap_cut(
        &mut authority,
        CHANNEL,
        "bootstrap-job",
        "bootstrap-append",
        "exact-summary-digest",
        3,
    )
    .expect("native ACK cut");
    record_source(&mut authority, CHANNEL, "bootstrap-job", "post-user");
    record_source(&mut authority, CHANNEL, "bootstrap-job", "pre-user");
    record_bootstrap_cut(
        &mut authority,
        CHANNEL,
        "bootstrap-job",
        "bootstrap-append",
        "exact-summary-digest",
        3,
    )
    .expect("exact ACK replay");
    assert_eq!(
        authority.state().live_context_ack_cut_by_channel[CHANNEL],
        2
    );
    assert_eq!(
        authority
            .state()
            .live_context_observation_counter_by_channel[CHANNEL],
        3
    );
    assert_eq!(
        authority.state().live_context_observation_ordinal_by_id["pre-user"],
        1
    );
    assert_eq!(
        authority.state().live_context_preparation_phase_by_channel[CHANNEL],
        mm::LiveContextPreparationPhase::Delivering
    );
    enqueue_observed_row(
        &mut authority,
        "post-before-resolution",
        4,
        mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
        Some("post-user"),
    );
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["post-before-resolution"],
        mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel
    );
    resolve_bootstrap(
        &mut authority,
        3,
        mm::LiveContextAppendObservation::Delivered,
    )
    .expect("later resolution uses frozen cut");
    enqueue_observed_row(
        &mut authority,
        "delayed-user",
        5,
        mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
        Some("pre-user"),
    );
    enqueue_observed_row(
        &mut authority,
        "delayed-assistant",
        6,
        mm::LiveContextRowDisposition::AssistantObservation,
        Some("pre-assistant"),
    );
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["delayed-user"],
        mm::LiveContextRowDisposition::ReassertCausalTail
    );
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["delayed-assistant"],
        mm::LiveContextRowDisposition::ReassertAssistantOutput
    );
    assert_eq!(
        authority.state().live_context_ack_cut_by_channel[CHANNEL],
        2
    );
}

#[test]
fn fresh_post_ack_output_never_creates_a_self_sustaining_append_chain() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    activate_bootstrap(&mut authority);
    authorize_bootstrap(&mut authority, 3);
    resolve_bootstrap(
        &mut authority,
        3,
        mm::LiveContextAppendObservation::Delivered,
    )
    .expect("ACK with empty observation cut");
    for cursor in 4..24 {
        let source = format!("fresh-source-{cursor}");
        let append = format!("fresh-row-{cursor}");
        record_source(&mut authority, CHANNEL, "bootstrap-job", &source);
        let source_disposition = if cursor % 2 == 0 {
            mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel
        } else {
            mm::LiveContextRowDisposition::AssistantObservation
        };
        enqueue_observed_row(
            &mut authority,
            &append,
            cursor,
            source_disposition,
            Some(&source),
        );
        let disposition = if cursor % 2 == 0 {
            mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel
        } else {
            mm::LiveContextRowDisposition::ExcludedFromLiveContext
        };
        assert_eq!(
            authority.state().live_context_queued_disposition_by_append[&append],
            disposition
        );
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AdvanceLiveContextCanonicalCoverage {
                channel_id: CHANNEL.into(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                append_id: append,
                previous_cursor: cursor - 1,
                next_cursor: cursor,
                disposition,
            },
        )
        .expect("fresh own output covers without provider work");
        assert!(
            authority
                .state()
                .live_context_pending_append_by_channel
                .is_empty()
        );
        assert!(
            authority
                .state()
                .live_context_queued_append_by_cursor
                .is_empty()
        );
    }
    assert!(
        authority
            .state()
            .live_context_delivered_append_ids
            .is_empty()
    );
}

#[test]
fn missing_claim_is_not_pre_ack_or_ordinal_zero_and_cut_is_required() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    activate_bootstrap(&mut authority);
    enqueue_observed_row(
        &mut authority,
        "legacy-observation",
        4,
        mm::LiveContextRowDisposition::AssistantObservation,
        None,
    );
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["legacy-observation"],
        mm::LiveContextRowDisposition::ExcludedFromLiveContext
    );
    authorize_bootstrap(&mut authority, 3);
    let input = bootstrap_resolution_input(
        &authority,
        CHANNEL,
        "bootstrap-job",
        "bootstrap-append",
        "exact-summary-digest",
        3,
        mm::LiveContextAppendObservation::Delivered,
    );
    assert!(
        apply(&mut authority, input).is_err(),
        "late resolution cannot invent an ACK cut"
    );
    assert!(
        !authority
            .state()
            .live_context_ack_cut_by_channel
            .contains_key(CHANNEL)
    );
}

#[test]
fn observation_admission_rejects_wrong_namespace_fence_and_closed_scope() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 0);
    activate_bootstrap(&mut authority);
    record_source(&mut authority, CHANNEL, "bootstrap-job", "source");
    let record =
        |namespace: &str, fence_token| mm::MeerkatMachineInput::RecordLiveContextObservation {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
            lease_id: "bootstrap-job".into(),
            runtime_id: runtime_id(),
            fence_token,
            generation: generation(),
            observation_id: "source".into(),
            observation_namespace: namespace.into(),
            observation_channel_id: CHANNEL.into(),
        };
    assert!(apply(&mut authority, record("another-lease", fence())).is_err());
    assert!(apply(&mut authority, record("bootstrap-job", mm::FenceToken(42))).is_err());
    assert_eq!(
        authority
            .state()
            .live_context_observation_counter_by_channel[CHANNEL],
        1
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveOpenAdmission {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
        },
    )
    .expect("close scope");
    assert!(apply(&mut authority, record("bootstrap-job", fence())).is_err());
}

#[test]
/// The causal live tail heard while the summary was pending is reasserted
/// after it in canonical order, and a delegation result follows the summary's
/// acknowledgement, not the tail: results are not held behind replays of the
/// user's own speech.
fn bootstrap_causal_live_tail_is_reasserted_and_results_follow_the_summary_ack() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    activate_bootstrap(&mut authority);
    let observation_id = record_source(&mut authority, CHANNEL, "bootstrap-job", "pre-ack-spoken");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::EnqueueLiveContextRow {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "spoken-correction".into(),
            canonical_cursor: 4,
            content_digest: "corrected-fact".into(),
            commit_authority_token: "exact-row-4".into(),
            disposition: mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
            payload_availability: mm::LiveContextPayloadAvailability::Materializable,
            row_source: mm::LiveContextRowSource::Conversation,
            row_author: mm::LiveContextRowAuthor::User,
            observation_id: Some(observation_id),
        },
    )
    .expect("live correction is one committed row");
    enqueue_mirror_row(&mut authority, "typed-tail", 5);
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["spoken-correction"],
        mm::LiveContextRowDisposition::ReassertCausalTail
    );
    authorize_bootstrap(&mut authority, 3);
    let readiness = |authority: &mut mm::MeerkatMachineAuthority| {
        apply(
            authority,
            mm::MeerkatMachineInput::ObserveLiveContextDeliveryReadiness {
                session_id: SESSION.into(),
                channel_id: CHANNEL.into(),
            },
        )
        .expect("result barrier")
        .into_effects()
        .into_iter()
        .find_map(|effect| match effect {
            mm::MeerkatMachineEffect::LiveContextDeliveryReadinessObserved {
                readiness, ..
            } => Some(readiness),
            _ => None,
        })
        .expect("readiness observation")
    };
    assert_eq!(
        readiness(&mut authority),
        mm::LiveContextDeliveryReadiness::Pending,
        "results wait for the summary's acknowledgement"
    );
    resolve_bootstrap(
        &mut authority,
        3,
        mm::LiveContextAppendObservation::Delivered,
    )
    .expect("exact ACK");
    assert_eq!(
        authority.state().live_context_queued_append_by_cursor.len(),
        2,
        "the causal tail is still queued"
    );
    assert_eq!(
        readiness(&mut authority),
        mm::LiveContextDeliveryReadiness::Ready,
        "results follow the summary's acknowledgement, not the queued tail"
    );
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AdvanceLiveContextCanonicalCoverage {
                channel_id: CHANNEL.into(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                append_id: "spoken-correction".into(),
                previous_cursor: 3,
                next_cursor: 4,
                disposition: mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
            }
        )
        .is_err(),
        "already-present source does not silently skip causal reassertion"
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "spoken-correction".into(),
            previous_cursor: 3,
            next_cursor: 4,
        },
    )
    .expect("first post-summary append is the spoken correction");
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
                channel_id: CHANNEL.into(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                append_id: "typed-tail".into(),
                previous_cursor: 4,
                next_cursor: 5,
            }
        )
        .is_err(),
        "typed tail cannot overtake correction ACK"
    );
}

#[test]
fn bootstrap_ambiguous_failure_is_terminal_without_cursor_or_retry_lie() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 9);
    activate_bootstrap(&mut authority);
    authorize_bootstrap(&mut authority, 9);
    resolve_bootstrap(
        &mut authority,
        9,
        mm::LiveContextAppendObservation::Ambiguous,
    )
    .expect("ambiguity observed");
    assert_eq!(authority.state().live_context_cursor_by_channel[CHANNEL], 0);
    assert_eq!(
        authority
            .state()
            .live_context_preparation_failure_by_channel[CHANNEL],
        mm::LiveContextPreparationFailure::DeliveryAmbiguous
    );
    assert_eq!(
        authority.state().live_execution_phase_by_channel[CHANNEL],
        mm::LiveExecutionChannelPhase::Active
    );
    assert!(
        resolve_bootstrap(
            &mut authority,
            9,
            mm::LiveContextAppendObservation::Delivered
        )
        .is_err()
    );
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::GenerateLiveContextPreparation {
                session_id: SESSION.into(),
                channel_id: CHANNEL.into(),
                lease_id: "bootstrap-job".into(),
            }
        )
        .is_err()
    );
}

#[test]
fn bootstrap_preserves_each_typed_failure_without_changing_media_or_cursor() {
    for reason in [
        mm::LiveContextPreparationFailure::Capture,
        mm::LiveContextPreparationFailure::Generation,
        mm::LiveContextPreparationFailure::TimedOut,
        mm::LiveContextPreparationFailure::InputTooLarge,
        mm::LiveContextPreparationFailure::OutputTooLarge,
        mm::LiveContextPreparationFailure::Empty,
        mm::LiveContextPreparationFailure::StaleSnapshot,
        mm::LiveContextPreparationFailure::Unsupported,
        mm::LiveContextPreparationFailure::SourceRead,
        mm::LiveContextPreparationFailure::ProducerPanicked,
        mm::LiveContextPreparationFailure::DeliveryRejected,
        mm::LiveContextPreparationFailure::DeliveryAmbiguous,
        mm::LiveContextPreparationFailure::Cancelled,
    ] {
        let mut authority = opened_authority();
        stage_bootstrap(&mut authority, 7);
        activate_bootstrap(&mut authority);
        apply(
            &mut authority,
            mm::MeerkatMachineInput::FailLiveContextPreparation {
                session_id: SESSION.into(),
                channel_id: CHANNEL.into(),
                lease_id: "bootstrap-job".into(),
                reason,
            },
        )
        .expect("record exact typed source/producer/delivery failure");
        assert_eq!(
            authority
                .state()
                .live_context_preparation_failure_by_channel[CHANNEL],
            reason
        );
        assert_eq!(
            authority.state().live_context_preparation_phase_by_channel[CHANNEL],
            mm::LiveContextPreparationPhase::Failed
        );
        assert_eq!(
            authority.state().live_execution_phase_by_channel[CHANNEL],
            mm::LiveExecutionChannelPhase::Active
        );
        assert_eq!(authority.state().live_context_cursor_by_channel[CHANNEL], 0);
        assert_eq!(
            authority.state().live_context_reserved_cursor_by_channel[CHANNEL],
            7
        );
        assert!(
            apply(
                &mut authority,
                mm::MeerkatMachineInput::GenerateLiveContextPreparation {
                    session_id: SESSION.into(),
                    channel_id: CHANNEL.into(),
                    lease_id: "bootstrap-job".into(),
                }
            )
            .is_err(),
            "a failed producer is not restarted implicitly"
        );
    }
}

/// The exact `ForgoLiveContextBootstrap` input for `channel`'s failed
/// bootstrap: the outbox without the session's rows at or below the
/// reserved cursor.
fn bootstrap_forgo_input(
    authority: &mm::MeerkatMachineAuthority,
    channel: &str,
    lease: &str,
    reserved_cursor: u64,
) -> mm::MeerkatMachineInput {
    let mm::MeerkatMachineInput::ResolveLiveContextBootstrapAppend {
        retained_sessions,
        retained_cursors,
        retained_digests,
        retained_commits,
        retained_dispositions,
        retained_append_by_cursor,
        ..
    } = bootstrap_resolution_input(
        authority,
        channel,
        lease,
        "unused",
        "unused",
        reserved_cursor,
        mm::LiveContextAppendObservation::Delivered,
    )
    else {
        unreachable!("the resolution input builder returns a resolution input");
    };
    mm::MeerkatMachineInput::ForgoLiveContextBootstrap {
        session_id: SESSION.into(),
        channel_id: channel.into(),
        lease_id: lease.into(),
        reserved_cursor,
        retained_sessions,
        retained_cursors,
        retained_digests,
        retained_commits,
        retained_dispositions,
        retained_append_by_cursor,
    }
}

fn delivery_readiness(
    authority: &mut mm::MeerkatMachineAuthority,
) -> mm::LiveContextDeliveryReadiness {
    apply(
        authority,
        mm::MeerkatMachineInput::ObserveLiveContextDeliveryReadiness {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
        },
    )
    .expect("result barrier")
    .into_effects()
    .into_iter()
    .find_map(|effect| match effect {
        mm::MeerkatMachineEffect::LiveContextDeliveryReadinessObserved { readiness, .. } => {
            Some(readiness)
        }
        _ => None,
    })
    .expect("readiness observation")
}

/// A failed bootstrap settles. Results are ready at once: the failure is
/// terminal for the channel's one lease, so no summary will arrive for a
/// result to follow. Context rows are released once the reserved history
/// prefix is forgone, which moves the cursor across it exactly once and
/// keeps the exact complement of the outbox. The failure itself stays
/// recorded.
#[test]
fn a_failed_bootstrap_releases_results_and_forgoes_its_reserved_prefix() {
    let typed_row =
        |previous_cursor, next_cursor| mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "typed-tail".into(),
            previous_cursor,
            next_cursor,
        };
    for reason in [
        mm::LiveContextPreparationFailure::Capture,
        mm::LiveContextPreparationFailure::Generation,
        mm::LiveContextPreparationFailure::TimedOut,
        mm::LiveContextPreparationFailure::StaleSnapshot,
        mm::LiveContextPreparationFailure::SourceRead,
        mm::LiveContextPreparationFailure::DeliveryRejected,
        mm::LiveContextPreparationFailure::DeliveryAmbiguous,
    ] {
        let mut authority = opened_authority();
        stage_bootstrap(&mut authority, 3);
        activate_bootstrap(&mut authority);
        user_speaks(&mut authority);
        enqueue_mirror_row(&mut authority, "typed-tail", 4);
        assert_eq!(
            delivery_readiness(&mut authority),
            mm::LiveContextDeliveryReadiness::Pending,
            "{reason:?}: results wait while the summary is being prepared"
        );
        let forgo = bootstrap_forgo_input(&authority, CHANNEL, "bootstrap-job", 3);
        assert!(
            apply(&mut authority, forgo).is_err(),
            "{reason:?}: a bootstrap that has not failed is not forgone"
        );

        apply(
            &mut authority,
            mm::MeerkatMachineInput::FailLiveContextPreparation {
                session_id: SESSION.into(),
                channel_id: CHANNEL.into(),
                lease_id: "bootstrap-job".into(),
                reason,
            },
        )
        .expect("the typed failure is recorded");
        assert_eq!(
            delivery_readiness(&mut authority),
            mm::LiveContextDeliveryReadiness::Ready,
            "{reason:?}: a failed summary does not hold results"
        );
        assert_eq!(authority.state().live_context_cursor_by_channel[CHANNEL], 0);
        assert!(
            apply(&mut authority, typed_row(3, 4)).is_err(),
            "{reason:?}: a context row does not cross a reserved prefix that is still open"
        );
        assert!(
            apply(&mut authority, typed_row(0, 1)).is_err(),
            "{reason:?}: nor is it delivered inside the reserved prefix"
        );

        // The complement is exact: dropping the row above the reserved
        // cursor, or naming another lease or cursor, is refused.
        let mm::MeerkatMachineInput::ForgoLiveContextBootstrap {
            session_id,
            channel_id,
            lease_id,
            reserved_cursor,
            ..
        } = bootstrap_forgo_input(&authority, CHANNEL, "bootstrap-job", 3)
        else {
            unreachable!("the forgo input builder returns a forgo input");
        };
        assert!(
            apply(
                &mut authority,
                mm::MeerkatMachineInput::ForgoLiveContextBootstrap {
                    session_id,
                    channel_id,
                    lease_id,
                    reserved_cursor,
                    retained_sessions: Default::default(),
                    retained_cursors: Default::default(),
                    retained_digests: Default::default(),
                    retained_commits: Default::default(),
                    retained_dispositions: Default::default(),
                    retained_append_by_cursor: Default::default(),
                }
            )
            .is_err(),
            "{reason:?}: forgoing the prefix never drops a row above it"
        );
        for (lease, cursor) in [
            ("another-job", 3),
            ("bootstrap-job", 2),
            ("bootstrap-job", 4),
        ] {
            let wrong = bootstrap_forgo_input(&authority, CHANNEL, lease, cursor);
            assert!(
                apply(&mut authority, wrong).is_err(),
                "{reason:?}: lease {lease} at cursor {cursor} is not this bootstrap"
            );
        }

        let forgo = bootstrap_forgo_input(&authority, CHANNEL, "bootstrap-job", 3);
        apply(&mut authority, forgo).expect("the failed bootstrap forgoes its reserved prefix");
        assert_eq!(authority.state().live_context_cursor_by_channel[CHANNEL], 3);
        assert_eq!(
            authority.state().live_context_queued_append_by_cursor.len(),
            1,
            "{reason:?}: the row above the prefix is still owed"
        );
        let again = bootstrap_forgo_input(&authority, CHANNEL, "bootstrap-job", 3);
        assert!(
            apply(&mut authority, again).is_err(),
            "{reason:?}: the prefix is crossed once"
        );

        apply(&mut authority, typed_row(3, 4))
            .expect("the row committed during the call is delivered without a summary");
        assert_eq!(
            authority.state().live_context_preparation_phase_by_channel[CHANNEL],
            mm::LiveContextPreparationPhase::Failed,
            "{reason:?}: forgoing the prefix does not repair the bootstrap"
        );
        assert_eq!(
            authority
                .state()
                .live_context_preparation_failure_by_channel[CHANNEL],
            reason
        );
    }
}

/// An acknowledged bootstrap has nothing to forgo: its acknowledgement
/// already crossed the reserved prefix.
#[test]
fn an_acknowledged_bootstrap_is_never_forgone() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    activate_bootstrap(&mut authority);
    authorize_bootstrap(&mut authority, 3);
    resolve_bootstrap(
        &mut authority,
        3,
        mm::LiveContextAppendObservation::Delivered,
    )
    .expect("exact ACK");
    assert_eq!(authority.state().live_context_cursor_by_channel[CHANNEL], 3);
    let forgo = bootstrap_forgo_input(&authority, CHANNEL, "bootstrap-job", 3);
    assert!(apply(&mut authority, forgo).is_err());
}

#[test]
fn assistant_observation_is_quiet_only_for_concurrent_bootstrap() {
    for concurrent in [false, true] {
        let mut authority = opened_authority();
        if concurrent {
            stage_bootstrap(&mut authority, 0);
            activate_bootstrap(&mut authority);
        } else {
            bind_experimental(&mut authority, 0);
        }
        let observation_id = concurrent
            .then(|| record_source(&mut authority, CHANNEL, "bootstrap-job", "assistant-source"));
        apply(
            &mut authority,
            mm::MeerkatMachineInput::EnqueueLiveContextRow {
                channel_id: CHANNEL.into(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                append_id: "assistant-observation".into(),
                canonical_cursor: 1,
                content_digest: "typed-unmeasured-observation".into(),
                commit_authority_token: "exact-commit".into(),
                disposition: mm::LiveContextRowDisposition::AssistantObservation,
                payload_availability: mm::LiveContextPayloadAvailability::Materializable,
                row_source: mm::LiveContextRowSource::Conversation,
                row_author: mm::LiveContextRowAuthor::User,
                observation_id,
            },
        )
        .expect("admit source-owned assistant observation");
        assert_eq!(
            authority.state().live_context_queued_disposition_by_append["assistant-observation"],
            if concurrent {
                mm::LiveContextRowDisposition::ReassertAssistantOutput
            } else {
                mm::LiveContextRowDisposition::ExcludedFromLiveContext
            }
        );
        if !concurrent {
            apply(
                &mut authority,
                mm::MeerkatMachineInput::AdvanceLiveContextCanonicalCoverage {
                    channel_id: CHANNEL.into(),
                    runtime_id: runtime_id(),
                    fence_token: fence(),
                    generation: generation(),
                    append_id: "assistant-observation".into(),
                    previous_cursor: 0,
                    next_cursor: 1,
                    disposition: mm::LiveContextRowDisposition::ExcludedFromLiveContext,
                },
            )
            .expect("strict mode covers the observation without provider echo");
        }
    }
}

#[test]
fn non_materializable_live_row_keeps_no_send_coverage_after_summary_ack() {
    for concurrent in [false, true] {
        let mut authority = opened_authority();
        if concurrent {
            stage_bootstrap(&mut authority, 0);
            activate_bootstrap(&mut authority);
        } else {
            bind_experimental(&mut authority, 0);
        }
        apply(
            &mut authority,
            mm::MeerkatMachineInput::EnqueueLiveContextRow {
                channel_id: CHANNEL.into(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                append_id: "native-non-text".into(),
                canonical_cursor: 1,
                content_digest: "non-text-digest".into(),
                commit_authority_token: "exact-non-text".into(),
                disposition: mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
                payload_availability: mm::LiveContextPayloadAvailability::NoPayload,
                row_source: mm::LiveContextRowSource::Conversation,
                row_author: mm::LiveContextRowAuthor::User,
                observation_id: None,
            },
        )
        .expect("admit exact no-payload native row");
        assert_eq!(
            authority.state().live_context_queued_disposition_by_append["native-non-text"],
            mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel
        );
        let advance = || mm::MeerkatMachineInput::AdvanceLiveContextCanonicalCoverage {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "native-non-text".into(),
            previous_cursor: 0,
            next_cursor: 1,
            disposition: mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
        };
        if concurrent {
            assert!(
                apply(&mut authority, advance()).is_err(),
                "no row bypasses unacknowledged bootstrap"
            );
            authorize_bootstrap(&mut authority, 0);
            resolve_bootstrap(
                &mut authority,
                0,
                mm::LiveContextAppendObservation::Delivered,
            )
            .expect("summary ACK");
        }
        apply(&mut authority, advance()).expect("no-payload row advances without provider send");
        assert_eq!(authority.state().live_context_cursor_by_channel[CHANNEL], 1);
        assert!(
            !authority
                .state()
                .live_context_pending_append_by_channel
                .contains_key(CHANNEL)
        );
        assert!(
            !authority
                .state()
                .live_context_delivered_append_ids
                .contains("native-non-text")
        );
    }
}

fn generate_bootstrap(authority: &mut mm::MeerkatMachineAuthority) {
    apply(
        authority,
        mm::MeerkatMachineInput::GenerateLiveContextPreparation {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
            lease_id: "bootstrap-job".into(),
        },
    )
    .expect("one captured source starts generation");
}

fn bootstrap_append_input(reserved_cursor: u64) -> mm::MeerkatMachineInput {
    mm::MeerkatMachineInput::AuthorizeLiveContextBootstrapAppend {
        session_id: SESSION.into(),
        channel_id: CHANNEL.into(),
        lease_id: "bootstrap-job".into(),
        append_id: "bootstrap-append".into(),
        content_digest: "exact-summary-digest".into(),
        reserved_cursor,
    }
}

fn conversation_start(
    authority: &mm::MeerkatMachineAuthority,
) -> Option<mm::LiveConversationStartCause> {
    authority
        .state()
        .live_conversation_started_channels
        .get(CHANNEL)
        .copied()
}

/// A late summary waits for the conversation, and a queued typed row is the
/// conversation: it is voiced right after the summary. Without this cause the
/// summary waited for speech that only the held typed row would produce.
#[test]
fn queued_spoken_row_starts_the_conversation_and_releases_the_held_summary() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    activate_bootstrap(&mut authority);
    generate_bootstrap(&mut authority);
    assert_eq!(conversation_start(&authority), None);
    assert!(
        apply(&mut authority, bootstrap_append_input(3)).is_err(),
        "no summary into silence"
    );
    enqueue_mirror_row(&mut authority, "typed-turn", 4);
    assert_eq!(
        conversation_start(&authority),
        Some(mm::LiveConversationStartCause::SpokenCanonicalRow)
    );
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
                channel_id: CHANNEL.into(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                append_id: "typed-turn".into(),
                previous_cursor: 3,
                next_cursor: 4,
            }
        )
        .is_err(),
        "the spoken row never overtakes the summary"
    );
    apply(&mut authority, bootstrap_append_input(3))
        .expect("the queued spoken row satisfies `conversation_started_on_channel`");
    resolve_bootstrap(
        &mut authority,
        3,
        mm::LiveContextAppendObservation::Delivered,
    )
    .expect("exact summary ACK");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "typed-turn".into(),
            previous_cursor: 3,
            next_cursor: 4,
        },
    )
    .expect("the spoken row follows the acknowledged summary");
    // Speech after the row keeps the first cause.
    user_speaks(&mut authority);
    assert_eq!(
        conversation_start(&authority),
        Some(mm::LiveConversationStartCause::SpokenCanonicalRow)
    );
}

/// Rows the channel will not voice leave the conversation unstarted: a quiet
/// causal reassertion, a row already present in the live channel, an excluded
/// row, and a no-payload row. The summary stays held until the user speaks.
#[test]
fn quiet_present_and_excluded_rows_do_not_start_the_conversation() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 0);
    activate_bootstrap(&mut authority);
    generate_bootstrap(&mut authority);
    let heard = record_source(&mut authority, CHANNEL, "bootstrap-job", "heard-speech");
    enqueue_observed_row(
        &mut authority,
        "heard-speech",
        1,
        mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
        Some(&heard),
    );
    let observed = record_source(&mut authority, CHANNEL, "bootstrap-job", "assistant-output");
    enqueue_observed_row(
        &mut authority,
        "assistant-output",
        2,
        mm::LiveContextRowDisposition::AssistantObservation,
        Some(&observed),
    );
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["heard-speech"],
        mm::LiveContextRowDisposition::ReassertCausalTail
    );
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["assistant-output"],
        mm::LiveContextRowDisposition::ReassertAssistantOutput
    );
    enqueue_observed_row(
        &mut authority,
        "fresh-live-transcript",
        3,
        mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
        None,
    );
    enqueue_observed_row(
        &mut authority,
        "tool-trace",
        4,
        mm::LiveContextRowDisposition::ExcludedFromLiveContext,
        None,
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::EnqueueLiveContextRow {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "native-non-text".into(),
            canonical_cursor: 5,
            content_digest: "non-text-digest".into(),
            commit_authority_token: "exact-non-text".into(),
            disposition: mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
            payload_availability: mm::LiveContextPayloadAvailability::NoPayload,
            row_source: mm::LiveContextRowSource::Conversation,
            row_author: mm::LiveContextRowAuthor::User,
            observation_id: None,
        },
    )
    .expect("admit exact no-payload native row");
    for (append_id, disposition, payload_availability) in [
        (
            "runtime-minted",
            mm::LiveContextRowDisposition::ReassertCausalTail,
            mm::LiveContextPayloadAvailability::Materializable,
        ),
        (
            "mirror-without-payload",
            mm::LiveContextRowDisposition::MirrorParentText,
            mm::LiveContextPayloadAvailability::NoPayload,
        ),
    ] {
        assert!(
            apply(
                &mut authority,
                mm::MeerkatMachineInput::EnqueueLiveContextRow {
                    channel_id: CHANNEL.into(),
                    runtime_id: runtime_id(),
                    fence_token: fence(),
                    generation: generation(),
                    append_id: append_id.into(),
                    canonical_cursor: 6,
                    content_digest: format!("digest-{append_id}"),
                    commit_authority_token: format!("commit-{append_id}"),
                    disposition,
                    payload_availability,
                    row_source: mm::LiveContextRowSource::Conversation,
                    row_author: mm::LiveContextRowAuthor::User,
                    observation_id: None,
                },
            )
            .is_err(),
            "{append_id} is not an admissible source row"
        );
    }
    assert_eq!(conversation_start(&authority), None);
    assert!(
        apply(&mut authority, bootstrap_append_input(0)).is_err(),
        "no row the channel keeps quiet releases the summary"
    );
    user_speaks(&mut authority);
    assert_eq!(
        conversation_start(&authority),
        Some(mm::LiveConversationStartCause::UserTurn)
    );
    apply(&mut authority, bootstrap_append_input(0)).expect("the user's speech releases it");
}

fn start_user_turn(authority: &mut mm::MeerkatMachineAuthority, turn: &str) {
    apply(
        authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: format!("{turn}-interaction"),
            provider_turn_ref: turn.to_string(),
        },
    )
    .expect("the user's first turn starts on the active channel");
}

fn authorize_row(
    authority: &mut mm::MeerkatMachineAuthority,
    append_id: &str,
    previous_cursor: u64,
) -> Result<Vec<mm::MeerkatMachineEffect>, mm::MeerkatMachineTransitionError> {
    apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: append_id.into(),
            previous_cursor,
            next_cursor: previous_cursor + 1,
        },
    )
    .map(|transition| transition.effects().to_vec())
}

fn deferred(effects: &[mm::MeerkatMachineEffect], append_id: &str) -> bool {
    effects.iter().any(|effect| {
        matches!(
            effect,
            mm::MeerkatMachineEffect::LiveContextAppendDeferred { append_id: deferred, .. }
                if deferred == append_id
        )
    })
}

fn authorized(effects: &[mm::MeerkatMachineEffect], append_id: &str) -> bool {
    effects.iter().any(|effect| {
        matches!(
            effect,
            mm::MeerkatMachineEffect::LiveContextAppendAuthorized { append_id: authorized, .. }
                if authorized == append_id
        )
    })
}

/// Runtime work output (the source member's reply to a post-close result
/// merge committed after a reopen's summary boundary) is history, not the
/// conversation: voiced into silence it was read aloud unprompted. It becomes
/// a quiet reassertion behind the held summary; the user's first turn starts
/// the conversation and releases the summary, and the row is replayed during
/// that same turn, before the model answers.
#[test]
fn runtime_work_output_replays_quietly_during_the_first_turn() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    activate_bootstrap(&mut authority);
    generate_bootstrap(&mut authority);
    enqueue_sourced_mirror_row(
        &mut authority,
        "merged-result-reply",
        4,
        mm::LiveContextRowSource::RuntimeWork,
    );
    assert_eq!(conversation_start(&authority), None);
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["merged-result-reply"],
        mm::LiveContextRowDisposition::ReplayRuntimeWork
    );
    assert!(
        apply(&mut authority, bootstrap_append_input(3)).is_err(),
        "runtime work output does not release the summary into silence"
    );
    start_user_turn(&mut authority, "first-user-turn");
    assert_eq!(
        conversation_start(&authority),
        Some(mm::LiveConversationStartCause::UserTurn)
    );
    apply(&mut authority, bootstrap_append_input(3)).expect("the user's speech releases it");
    resolve_bootstrap(
        &mut authority,
        3,
        mm::LiveContextAppendObservation::Delivered,
    )
    .expect("exact summary ACK");
    let effects = authorize_row(&mut authority, "merged-result-reply", 3)
        .expect("the quiet row is admitted while the user's turn is active");
    assert!(authorized(&effects, "merged-result-reply"));
}

/// Without a held summary the same runtime work output still waits for the
/// conversation: quiet history appended into silence is a cue to speak. On a
/// channel seeded at open it also waits out the user's first turn (appended
/// mid-utterance it was read aloud over the question) and is admitted once
/// that turn finishes.
#[test]
fn quiet_history_waits_for_the_conversation_without_a_bootstrap() {
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    enqueue_sourced_mirror_row(
        &mut authority,
        "merged-result-reply",
        1,
        mm::LiveContextRowSource::RuntimeWork,
    );
    let effects = authorize_row(&mut authority, "merged-result-reply", 0).expect("typed deferral");
    assert!(deferred(&effects, "merged-result-reply"));
    assert_eq!(authority.state().live_context_cursor_by_channel[CHANNEL], 0);
    start_user_turn(&mut authority, "first-user-turn");
    let effects = authorize_row(&mut authority, "merged-result-reply", 0)
        .expect("typed deferral while the user's first turn is open");
    assert!(deferred(&effects, "merged-result-reply"));
    assert_eq!(authority.state().live_context_cursor_by_channel[CHANNEL], 0);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: "first-user-turn".to_string(),
        },
    )
    .expect("the user's first turn finishes");
    let effects = authorize_row(&mut authority, "merged-result-reply", 0)
        .expect("the first turn finished; the quiet row is admitted");
    assert!(authorized(&effects, "merged-result-reply"));
}

/// A text-chat row is quiet: it neither starts the conversation nor is
/// appended into silence, and like a voiced typed row it waits for the turn
/// boundary (never mid-utterance), then is admitted.
#[test]
fn text_chat_row_waits_for_the_conversation_and_the_turn_boundary() {
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    enqueue_sourced_mirror_row(
        &mut authority,
        "typed",
        1,
        mm::LiveContextRowSource::TextChat,
    );
    assert_eq!(conversation_start(&authority), None);
    let effects = authorize_row(&mut authority, "typed", 0).expect("typed deferral");
    assert!(deferred(&effects, "typed"));
    start_user_turn(&mut authority, "first-user-turn");
    let effects =
        authorize_row(&mut authority, "typed", 0).expect("typed deferral during the user's turn");
    assert!(deferred(&effects, "typed"));
    apply(
        &mut authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: "first-user-turn".to_string(),
        },
    )
    .expect("the user's first turn finishes");
    let effects = authorize_row(&mut authority, "typed", 0).expect("admitted after the turn");
    assert!(authorized(&effects, "typed"));
}

/// Replayed runtime work output is admitted during the user phase of a
/// provider turn only: once an assistant turn is attributed to the turn's
/// interaction it waits for the turn boundary like every other row, so it can
/// never interleave with an in-flight response. That state is reachable
/// through real inputs before the user's TurnFinished lands: a delegation
/// result delivered while the provider turn is still active re-arms the
/// awaiting interaction, and the model's response is attributed to it.
#[test]
fn replayed_runtime_work_after_the_assistant_turn_started_stays_deferred() {
    const RESULT_DIGEST: &str = "result-before-turn-finished-digest";
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    admit_provider_turn_delegation(&mut authority);
    prepare_confirmed_completed_worker(&mut authority);
    let release = apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
        },
    )
    .expect("a completed result is released while the provider turn is still active");
    let disposition = release
        .effects()
        .iter()
        .find_map(|effect| match effect {
            mm::MeerkatMachineEffect::LiveDelegationResultReleaseAuthorized {
                disposition, ..
            } => Some(*disposition),
            _ => None,
        })
        .expect("release authority carries its disposition");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            result_digest: RESULT_DIGEST.to_string(),
            disposition,
        },
    )
    .expect("released result receives delivery authority");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: operation_id(),
            result_digest: RESULT_DIGEST.to_string(),
            replacement_channel_id: String::new(),
            canonical_seed_cursor: 0,
            observation: mm::LiveDelegationResultDeliveryObservation::Delivered,
        },
    )
    .expect("the result is delivered before the user's TurnFinished arrives");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveAssistantTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            assistant_turn_ref: "assistant-answers-the-result".to_string(),
            candidate_interaction_id: "unused-candidate".to_string(),
        },
    )
    .expect("the model's response is attributed through the re-armed awaiting interaction");
    assert!(
        authority
            .state()
            .live_provider_turn_by_channel
            .contains_key(CHANNEL),
        "the user's provider turn is still active"
    );
    assert_eq!(
        authority
            .state()
            .live_assistant_interaction_by_turn
            .get("assistant-answers-the-result"),
        authority
            .state()
            .live_active_interaction_by_channel
            .get(CHANNEL),
        "the assistant turn belongs to the active provider turn's interaction"
    );
    enqueue_sourced_mirror_row(
        &mut authority,
        "merged-result-reply",
        1,
        mm::LiveContextRowSource::RuntimeWork,
    );
    let effects = authorize_row(&mut authority, "merged-result-reply", 0).expect("typed deferral");
    assert!(
        deferred(&effects, "merged-result-reply"),
        "no quiet replay during an in-flight response: {effects:?}"
    );
}

/// A voiced row and a quiet reassertion of live speech still wait for the
/// provider turn boundary; only replayed runtime work output is admitted
/// mid-turn.
#[test]
fn voiced_row_and_live_speech_reassertion_are_still_deferred_by_a_provider_turn() {
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    start_user_turn(&mut authority, "user-turn");
    enqueue_mirror_row(&mut authority, "typed-mid-turn", 1);
    let effects = authorize_row(&mut authority, "typed-mid-turn", 0).expect("typed deferral");
    assert!(deferred(&effects, "typed-mid-turn"));

    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 0);
    activate_bootstrap(&mut authority);
    generate_bootstrap(&mut authority);
    let heard = record_source(&mut authority, CHANNEL, "bootstrap-job", "heard-speech");
    enqueue_observed_row(
        &mut authority,
        "heard-speech",
        1,
        mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
        Some(&heard),
    );
    assert_eq!(
        authority.state().live_context_queued_disposition_by_append["heard-speech"],
        mm::LiveContextRowDisposition::ReassertCausalTail
    );
    start_user_turn(&mut authority, "first-user-turn");
    apply(&mut authority, bootstrap_append_input(0)).expect("the user's speech releases it");
    resolve_bootstrap(
        &mut authority,
        0,
        mm::LiveContextAppendObservation::Delivered,
    )
    .expect("exact summary ACK");
    let effects = authorize_row(&mut authority, "heard-speech", 0).expect("typed deferral");
    assert!(
        deferred(&effects, "heard-speech"),
        "live speech is replayed only at the turn boundary"
    );
}

/// A client delegation admitted on an interaction that no user provider turn
/// started records its own cause; after a user turn the first cause stays.
#[test]
fn client_delegation_records_its_conversation_start_cause() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AdmitLiveInteraction {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
        },
    )
    .expect("client interaction is admitted without a provider user turn");
    assert_eq!(conversation_start(&authority), None);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AdmitLiveDelegation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            delegation_identity_present: true,
            actionable_input_present: true,
            exact_join: true,
        },
    )
    .expect("client delegation is admitted");
    assert_eq!(
        conversation_start(&authority),
        Some(mm::LiveConversationStartCause::ClientDelegation)
    );

    let mut authority = opened_authority();
    bind_and_admit(&mut authority);
    assert_eq!(
        conversation_start(&authority),
        Some(mm::LiveConversationStartCause::UserTurn),
        "the delegation's provider turn started the conversation first"
    );
}

#[test]
fn bootstrap_close_cancels_exact_job_and_late_summary_cannot_mutate_replacement() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 2);
    activate_bootstrap(&mut authority);
    authorize_bootstrap(&mut authority, 2);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveOpenAdmission {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
        },
    )
    .expect("close old channel");
    assert_eq!(
        authority
            .state()
            .live_context_preparation_failure_by_channel[CHANNEL],
        mm::LiveContextPreparationFailure::Cancelled
    );
    let before = authority.state().clone();
    assert!(
        resolve_bootstrap(
            &mut authority,
            2,
            mm::LiveContextAppendObservation::Delivered
        )
        .is_err()
    );
    assert_eq!(
        authority.state().live_context_cursor_by_channel,
        before.live_context_cursor_by_channel
    );
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveContextBootstrapAppend {
                session_id: SESSION.into(),
                channel_id: "replacement".into(),
                lease_id: "bootstrap-job".into(),
                append_id: "late-old-summary".into(),
                content_digest: "exact-summary-digest".into(),
                reserved_cursor: 2,
            }
        )
        .is_err()
    );
}

#[test]
fn atomic_webrtc_answer_binding_preserves_running_phase() {
    let mut authority = opened_authority();
    let mut running = authority.state().clone();
    running.lifecycle_phase = mm::MeerkatPhase::Running;
    running.current_run_id = Some(mm::RunId("run-live-authority".to_string()));
    running.pre_run_phase = Some(mm::PreRunPhase::Idle);
    authority = mm::MeerkatMachineAuthority::recover_from_state(running)
        .expect("running live-open state satisfies generated invariants");

    stage_experimental(&mut authority, 4);

    let transition = apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveWebrtcAnswerAcceptedAndBindExecution {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            answer_observation_sequence: 1,
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor: 4,
            activation_receipt: "activation-receipt-running".to_string(),
        },
    )
    .expect("answered WebRTC transport and acknowledged seed bind atomically");

    assert_eq!(authority.state().lifecycle_phase, mm::MeerkatPhase::Running);
    assert!(transition.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveWebrtcAnswerAcceptedAndExecutionBound {
            canonical_seed_cursor: 4,
            answered: true,
            ..
        }
    )));
}

#[test]
fn pre_bind_committed_row_remains_queued_until_acknowledged_seed_installs_cursor() {
    let mut authority = opened_authority();
    stage_experimental(&mut authority, 3);
    enqueue_mirror_row(&mut authority, "context-before-answer", 4);

    assert_eq!(
        authority
            .state()
            .live_context_queued_append_by_cursor
            .get(&4)
            .map(String::as_str),
        Some("context-before-answer")
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveWebrtcAnswerAcceptedAndBindExecution {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            answer_observation_sequence: 1,
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor: 3,
            activation_receipt: "activation-receipt-context".to_string(),
        },
    )
    .expect("acknowledged seed K binds after pre-bind K+1 entered generated custody");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-before-answer".to_string(),
            previous_cursor: 3,
            next_cursor: 4,
        },
    )
    .expect("pre-bind K+1 is delivered only after acknowledged K becomes authoritative");
}

#[test]
fn provisional_delegation_cannot_release_effect_or_result() {
    let mut authority = opened_authority();
    bind_and_admit(&mut authority);

    let effect = mm::MeerkatMachineInput::AuthorizeLiveConsequentialEffect {
        channel_id: CHANNEL.to_string(),
        runtime_id: runtime_id(),
        fence_token: fence(),
        generation: generation(),
        interaction_id: INTERACTION.to_string(),
        operation_id: operation_id(),
        authority_id: "effect-authority".to_string(),
    };
    assert!(apply(&mut authority, effect).is_err());

    let result = mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
        channel_id: CHANNEL.to_string(),
        runtime_id: runtime_id(),
        fence_token: fence(),
        generation: generation(),
        interaction_id: INTERACTION.to_string(),
        operation_id: operation_id(),
        provider_turn_correlation: PROVIDER_TURN.to_string(),
    };
    assert!(apply(&mut authority, result).is_err());
}

#[test]
fn live_reconciliation_is_derived_from_canonical_evidence_facts() {
    let mut impossible = opened_authority();
    bind_and_admit(&mut impossible);
    assert!(
        apply(
            &mut impossible,
            mm::MeerkatMachineInput::ReconcileLiveDelegationTranscript {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: INTERACTION.to_string(),
                operation_id: operation_id(),
                provider_turn_correlation: PROVIDER_TURN.to_string(),
                final_transcript_committed: false,
                normalized_digest_matches: true,
            },
        )
        .is_err(),
        "a missing canonical transcript cannot claim digest equality"
    );

    let mut conflict = opened_authority();
    bind_and_admit(&mut conflict);
    let transition = apply(
        &mut conflict,
        mm::MeerkatMachineInput::ReconcileLiveDelegationTranscript {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            final_transcript_committed: true,
            normalized_digest_matches: false,
        },
    )
    .expect("committed digest conflict is machine-classified");
    assert!(transition.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationTranscriptReconciled {
            reconciliation: mm::LiveDelegationReconciliation::MaterialConflict,
            ..
        }
    )));
}

#[test]
fn open_turn_result_delivery_terminalizes_delivered_and_provider_rejected() {
    for observation in [
        mm::LiveDelegationResultDeliveryObservation::Delivered,
        mm::LiveDelegationResultDeliveryObservation::Rejected,
        mm::LiveDelegationResultDeliveryObservation::InterruptedByClose,
    ] {
        let mut authority = opened_authority();
        bind_experimental(&mut authority, 0);
        admit_provider_turn_delegation(&mut authority);
        prepare_confirmed_completed_worker(&mut authority);

        let release = apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: INTERACTION.to_string(),
                operation_id: operation_id(),
                provider_turn_correlation: PROVIDER_TURN.to_string(),
            },
        )
        .expect("an active provider turn admits immediate result context");
        assert!(release.effects().iter().any(|effect| matches!(
            effect,
            mm::MeerkatMachineEffect::LiveDelegationResultReleaseAuthorized {
                disposition: mm::LiveDelegationResultDisposition::OpenTurn,
                ..
            }
        )));

        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: INTERACTION.to_string(),
                operation_id: operation_id(),
                provider_turn_correlation: PROVIDER_TURN.to_string(),
                result_digest: "open-turn-result-digest".to_string(),
                disposition: mm::LiveDelegationResultDisposition::OpenTurn,
            },
        )
        .expect("open-turn result receives distinct provider delivery authority");
        let resolved = apply(
            &mut authority,
            mm::MeerkatMachineInput::ResolveLiveDelegationResultDelivery {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                operation_id: operation_id(),
                result_digest: "open-turn-result-digest".to_string(),
                replacement_channel_id: String::new(),
                canonical_seed_cursor: 0,
                observation,
            },
        )
        .expect("delivered and provider-rejected observations are generated terminals");
        if observation == mm::LiveDelegationResultDeliveryObservation::InterruptedByClose {
            assert!(
                resolved.effects().iter().any(|effect| matches!(
                    effect,
                    mm::MeerkatMachineEffect::LiveDelegationResultDeliveryResolved {
                        speech_disposition: mm::LiveDelegationResultSpeechDisposition::Unmeasured,
                        retry_allowed: false,
                        recovery_required: false,
                        ..
                    }
                )),
                "close interruption must not claim no partial readout or authorize reopening"
            );
        }
        assert!(resolved.effects().iter().any(|effect| matches!(
            effect,
            mm::MeerkatMachineEffect::LiveDelegationResultDeliveryResolved {
                disposition: mm::LiveDelegationResultDisposition::OpenTurn,
                observation: resolved_observation,
                retry_allowed: false,
                recovery_required: false,
                ..
            } if resolved_observation == &observation
        )));
        assert!(
            apply(
                &mut authority,
                mm::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
                    channel_id: CHANNEL.to_string(),
                    runtime_id: runtime_id(),
                    fence_token: fence(),
                    generation: generation(),
                    interaction_id: INTERACTION.to_string(),
                    operation_id: operation_id(),
                    provider_turn_correlation: PROVIDER_TURN.to_string(),
                    result_digest: "open-turn-result-digest".to_string(),
                    disposition: mm::LiveDelegationResultDisposition::OpenTurn,
                },
            )
            .is_err(),
            "terminal provider evidence cannot be replayed"
        );
    }
}

/// Arrival never supersedes: a newer user turn while an earlier delegation's
/// worker is still running leaves that worker's result eligible for speech.
/// Only a result already released for delivery when the newer turn starts is
/// suppressed (see the late-result test below).
#[test]
fn newer_user_turn_does_not_suppress_a_running_workers_result() {
    const NEW_INTERACTION: &str = "33333333-3333-4333-8333-333333333333";
    const NEW_PROVIDER_TURN: &str = "opaque-provider-turn-newer-before-result";
    const RESULT_DIGEST: &str = "worker-pending-old-result-digest";

    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    admit_provider_turn_delegation(&mut authority);
    confirm_delegation_transcript(&mut authority);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            worker_identity: WORKER.to_string(),
            worker_ownership: mm::LiveDelegationWorkerOwnership::OwnedMember,
        },
    )
    .expect("old worker start is authorized");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            started: true,
        },
    )
    .expect("old worker is still running when the user turn completes");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("old provider turn completes while its worker remains pending");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: NEW_INTERACTION.to_string(),
            provider_turn_ref: NEW_PROVIDER_TURN.to_string(),
        },
    )
    .expect("newer user turn starts while the old operation's worker keeps running");
    assert!(
        !authority
            .state()
            .live_result_speech_suppressed_operations
            .contains(&operation_id()),
        "a later request never suppresses a running worker's result"
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveDelegationWorkerTerminal {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            terminal: mm::LiveDelegationWorkerTerminalKind::Completed,
        },
    )
    .expect("old worker completion remains durable after the newer user turn");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
        },
    )
    .expect("old completed result is truthfully released as deferred context");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            result_digest: RESULT_DIGEST.to_string(),
            disposition: mm::LiveDelegationResultDisposition::DeferredContext,
        },
    )
    .expect("old released result receives exact provider delivery authority");
    let resolution = apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: operation_id(),
            result_digest: RESULT_DIGEST.to_string(),
            replacement_channel_id: String::new(),
            canonical_seed_cursor: 0,
            observation: mm::LiveDelegationResultDeliveryObservation::Delivered,
        },
    )
    .expect("old result acknowledgement remains a truthful delivered terminal");

    assert!(
        resolution.effects().iter().any(|effect| matches!(
            effect,
            mm::MeerkatMachineEffect::LiveDelegationResultDeliveryResolved {
                observation: mm::LiveDelegationResultDeliveryObservation::Delivered,
                speech_disposition: mm::LiveDelegationResultSpeechDisposition::Eligible,
                retry_allowed: false,
                recovery_required: false,
                ..
            }
        )),
        "{:?}",
        resolution.effects()
    );
    assert_eq!(
        authority
            .state()
            .live_delegation_worker_terminal_by_operation
            .get(&operation_id()),
        Some(&mm::LiveDelegationWorkerTerminalKind::Completed),
        "the newer turn cannot rewrite durable executor completion"
    );
    assert_eq!(
        authority
            .state()
            .live_result_delivery_observation_by_operation
            .get(&operation_id()),
        Some(&mm::LiveDelegationResultDeliveryObservation::Delivered),
        "the delivered result projects truthful provider delivery"
    );
}

/// Close-time playback settlement deferred past a running member turn is
/// recorded only on a closed channel and resolved exactly once.
#[test]
fn close_settlement_deferral_is_recorded_on_closed_channels_and_resolved_once() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    let defer = |authority: &mut mm::MeerkatMachineAuthority| {
        apply(
            authority,
            mm::MeerkatMachineInput::DeferLiveCloseSettlement {
                session_id: SESSION.to_string(),
                channel_id: CHANNEL.to_string(),
            },
        )
    };
    let resolve = |authority: &mut mm::MeerkatMachineAuthority| {
        apply(
            authority,
            mm::MeerkatMachineInput::ResolveLiveCloseSettlement {
                session_id: SESSION.to_string(),
                channel_id: CHANNEL.to_string(),
            },
        )
    };
    assert!(
        defer(&mut authority).is_err(),
        "a bound channel has no deferred settlement: the close settles inline"
    );
    assert!(resolve(&mut authority).is_err(), "nothing is deferred yet");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
        },
    )
    .expect("channel closes");
    let deferred = defer(&mut authority).expect("closed channel records the deferral");
    assert!(deferred.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveCloseSettlementDeferred { channel_id, .. }
            if channel_id == CHANNEL
    )));
    assert!(
        authority
            .state()
            .live_close_settlement_deferred_channels
            .contains(CHANNEL)
    );
    assert!(
        defer(&mut authority).is_err(),
        "one deferral per closed channel"
    );
    let resolved = resolve(&mut authority).expect("the deferred settlement resolves");
    assert!(resolved.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveCloseSettlementResolved { channel_id, .. }
            if channel_id == CHANNEL
    )));
    assert!(
        !authority
            .state()
            .live_close_settlement_deferred_channels
            .contains(CHANNEL)
    );
    assert!(
        resolve(&mut authority).is_err(),
        "a settlement resolves once"
    );
}

/// A result released to the channel and authorized for delivery, but not
/// yet resolved when the channel closes, is interrupted by the close: the
/// machine records `InterruptedByClose` as its exact terminal observation
/// and holds no delivery for the closed channel, so the shell can merge the
/// result into the source member without a second delivery ever existing.
#[test]
fn result_released_but_undelivered_at_close_is_interrupted_by_the_close() {
    const RESULT_DIGEST: &str = "undelivered-at-close-digest";
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    admit_provider_turn_delegation(&mut authority);
    prepare_confirmed_completed_worker(&mut authority);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
        },
    )
    .expect("completed result is released");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            result_digest: RESULT_DIGEST.to_string(),
            disposition: mm::LiveDelegationResultDisposition::OpenTurn,
        },
    )
    .expect("delivery is authorized while the channel is bound");
    assert!(
        authority
            .state()
            .live_result_delivery_channel_by_operation
            .contains_key(&operation_id())
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
        },
    )
    .expect("the channel closes under the pending delivery");
    let state = authority.state();
    assert_eq!(
        state
            .live_result_delivery_observation_by_operation
            .get(&operation_id()),
        Some(&mm::LiveDelegationResultDeliveryObservation::InterruptedByClose),
        "the close is the delivery's exact terminal observation"
    );
    assert!(
        !state
            .live_result_delivery_channel_by_operation
            .contains_key(&operation_id())
    );
    assert!(
        !state
            .live_result_delivery_digest_by_operation
            .contains_key(&operation_id())
    );
    assert!(
        !state
            .live_result_delivery_operation_by_channel
            .contains_key(CHANNEL)
    );
    assert_eq!(
        state
            .live_delegation_worker_terminal_by_operation
            .get(&operation_id()),
        Some(&mm::LiveDelegationWorkerTerminalKind::Completed),
        "the close never rewrites durable executor completion"
    );
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::ResolveLiveDelegationResultDelivery {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                operation_id: operation_id(),
                result_digest: RESULT_DIGEST.to_string(),
                replacement_channel_id: String::new(),
                canonical_seed_cursor: 0,
                observation: mm::LiveDelegationResultDeliveryObservation::Delivered,
            },
        )
        .is_err(),
        "no delivery can resolve after the close terminalized it"
    );
}

#[test]
fn newer_user_turn_suppresses_late_old_result_speech_without_cancelling_completion() {
    const NEW_INTERACTION: &str = "22222222-2222-4222-8222-222222222222";
    const NEW_PROVIDER_TURN: &str = "opaque-provider-turn-newer";
    const RESULT_DIGEST: &str = "late-old-result-digest";

    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    admit_provider_turn_delegation(&mut authority);
    prepare_confirmed_completed_worker(&mut authority);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
        },
    )
    .expect("old result is released while its provider turn is still open");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            result_digest: RESULT_DIGEST.to_string(),
            disposition: mm::LiveDelegationResultDisposition::OpenTurn,
        },
    )
    .expect("old result delivery is authorized before the newer user turn");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("old provider turn completes");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: NEW_INTERACTION.to_string(),
            provider_turn_ref: NEW_PROVIDER_TURN.to_string(),
        },
    )
    .expect("newer user turn supersedes the old result speech window");

    let resolution = apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: operation_id(),
            result_digest: RESULT_DIGEST.to_string(),
            replacement_channel_id: String::new(),
            canonical_seed_cursor: 0,
            observation: mm::LiveDelegationResultDeliveryObservation::Delivered,
        },
    )
    .expect("late old append acknowledgement remains a truthful delivered terminal");
    assert!(resolution.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationResultDeliveryResolved {
            observation: mm::LiveDelegationResultDeliveryObservation::Delivered,
            speech_disposition:
                mm::LiveDelegationResultSpeechDisposition::SuppressedByNewerUserTurn,
            retry_allowed: false,
            recovery_required: false,
            ..
        }
    )));
    assert_eq!(
        authority
            .state()
            .live_delegation_worker_terminal_by_operation
            .get(&operation_id()),
        Some(&mm::LiveDelegationWorkerTerminalKind::Completed),
        "speech suppression cannot rewrite durable executor completion"
    );
    assert_eq!(
        authority
            .state()
            .live_result_delivery_observation_by_operation
            .get(&operation_id()),
        Some(&mm::LiveDelegationResultDeliveryObservation::Delivered),
        "result delivery remains projected as delivered"
    );
    assert_eq!(
        authority
            .state()
            .live_active_interaction_by_channel
            .get(CHANNEL)
            .map(String::as_str),
        Some(NEW_INTERACTION),
        "late acknowledgement cannot replace the newer foreground interaction"
    );
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::ObserveLiveAssistantTurnStarted {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                assistant_turn_ref: "stale-old-result-assistant".to_string(),
                candidate_interaction_id: "assistant-only-interaction".to_string(),
            },
        )
        .is_err(),
        "late old result acknowledgement cannot reopen spoken output"
    );
}

#[test]
fn delivered_deferred_result_authorizes_one_exact_resumed_assistant_turn() {
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    admit_provider_turn_delegation(&mut authority);
    prepare_confirmed_completed_worker(&mut authority);

    apply(
        &mut authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("provider user turn opens the immediate assistant acknowledgement slot");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveAssistantTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            assistant_turn_ref: "assistant-acknowledgement".to_string(),
            candidate_interaction_id: "unused-candidate".to_string(),
        },
    )
    .expect("assistant acknowledgement consumes the user-turn response slot");

    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
        },
    )
    .expect("late bounded result is released as deferred context");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            result_digest: "deferred-result-digest".to_string(),
            disposition: mm::LiveDelegationResultDisposition::DeferredContext,
        },
    )
    .expect("exact deferred result receives provider delivery authority");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: operation_id(),
            result_digest: "deferred-result-digest".to_string(),
            replacement_channel_id: String::new(),
            canonical_seed_cursor: 0,
            observation: mm::LiveDelegationResultDeliveryObservation::Delivered,
        },
    )
    .expect("provider acknowledgement reopens one result-response slot");

    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveAssistantTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            assistant_turn_ref: "assistant-result-response".to_string(),
            candidate_interaction_id: "unused-candidate".to_string(),
        },
    )
    .expect("resumed speech is frozen to the exact delegated interaction");
    assert_eq!(
        authority
            .state()
            .live_assistant_interaction_by_turn
            .get("assistant-result-response")
            .map(String::as_str),
        Some(INTERACTION)
    );
    let subsequent = apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveAssistantTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            assistant_turn_ref: "unsolicited-after-result".to_string(),
            candidate_interaction_id: "assistant-after-result-interaction".to_string(),
        },
    )
    .expect("subsequent provider output cannot borrow the prior result interaction");
    assert!(subsequent.effects().iter().any(|effect| matches!(effect,
        mm::MeerkatMachineEffect::LiveAssistantTurnStarted {
            interaction_id,
            origin: mm::LiveAssistantTurnOrigin::ProviderInitiated,
            ..
        } if interaction_id == "assistant-after-result-interaction"
    )));
}

#[test]
fn assistant_only_attribution_is_fresh_exact_and_drains_until_physical_close() {
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    let start = |channel: &str, turn: &str, candidate: &str, fence_token, generation| {
        mm::MeerkatMachineInput::ObserveLiveAssistantTurnStarted {
            channel_id: channel.to_string(),
            runtime_id: runtime_id(),
            fence_token,
            generation,
            assistant_turn_ref: turn.to_string(),
            candidate_interaction_id: candidate.to_string(),
        }
    };
    for (turn, candidate) in [
        ("first-context-output", "first-output-interaction"),
        ("later-context-output", "later-output-interaction"),
    ] {
        let result = apply(
            &mut authority,
            start(CHANNEL, turn, candidate, fence(), generation()),
        )
        .expect("typed assistant output on fresh bound channel needs no native user input");
        assert!(result.effects().iter().any(|effect| matches!(effect,
            mm::MeerkatMachineEffect::LiveAssistantTurnStarted {
                interaction_id,
                origin: mm::LiveAssistantTurnOrigin::ProviderInitiated,
                ..
            } if interaction_id == candidate
        )));
    }
    assert!(
        authority
            .state()
            .live_provider_interaction_by_turn
            .is_empty()
    );
    assert!(
        authority
            .state()
            .live_active_interaction_by_channel
            .is_empty()
    );
    assert!(
        authority
            .state()
            .live_awaiting_assistant_interaction_by_channel
            .is_empty()
    );
    for input in [
        start(
            "foreign-channel",
            "fresh",
            "fresh-id",
            fence(),
            generation(),
        ),
        start(
            CHANNEL,
            "fresh",
            "fresh-id",
            mm::FenceToken(42),
            generation(),
        ),
        start(CHANNEL, "fresh", "fresh-id", fence(), mm::Generation(8)),
        start(
            CHANNEL,
            "first-context-output",
            "fresh-id",
            fence(),
            generation(),
        ),
        start(
            CHANNEL,
            "fresh",
            "first-output-interaction",
            fence(),
            generation(),
        ),
        start(CHANNEL, "", "fresh-id", fence(), generation()),
        start(CHANNEL, "fresh", "", fence(), generation()),
    ] {
        assert!(
            apply(&mut authority, input).is_err(),
            "invalid evidence is fail-closed"
        );
    }
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RevokeLiveChannelCloseCustody {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            pending_receipt: Some("pending-receipt".to_string()),
            activation_receipt: None,
        },
    )
    .expect("explicit close revokes provider-affecting custody first");
    apply(
        &mut authority,
        start(
            CHANNEL,
            "buffered-output",
            "buffered-id",
            fence(),
            generation(),
        ),
    )
    .expect("retained exact binding still drains already accepted provider observations");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
        },
    )
    .expect("physical close removes exact binding");
    assert!(
        apply(
            &mut authority,
            start(CHANNEL, "closed-output", "closed-id", fence(), generation())
        )
        .is_err()
    );
}

#[test]
fn confirmed_delegation_mints_distinct_effect_and_deferred_result_authorities() {
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    admit_provider_turn_delegation(&mut authority);
    prepare_confirmed_completed_worker(&mut authority);

    let effect_transition = apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveConsequentialEffect {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            authority_id: "effect-authority".to_string(),
        },
    )
    .expect("confirmed transcript unlocks consequential authority");
    assert!(effect_transition.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveConsequentialEffectAuthorized { authority_id, .. }
            if authority_id == "effect-authority"
    )));

    apply(
        &mut authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("provider turn can complete while the executor result remains pending");

    let release = apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
        },
    )
    .expect("late confirmed result is admitted as deferred context");
    assert!(release.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationResultReleaseAuthorized {
            disposition: mm::LiveDelegationResultDisposition::DeferredContext,
            ..
        }
    )));

    let delivery = apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            result_digest: "bounded-result-digest".to_string(),
            disposition: mm::LiveDelegationResultDisposition::DeferredContext,
        },
    )
    .expect("released result receives distinct digest-bound provider delivery authority");
    assert!(delivery.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationResultDeliveryAuthorized {
            result_digest,
            disposition: mm::LiveDelegationResultDisposition::DeferredContext,
            ..
        } if result_digest == "bounded-result-digest"
    )));

    let resolved = apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: operation_id(),
            result_digest: "bounded-result-digest".to_string(),
            replacement_channel_id: "channel-result-recovery".to_string(),
            canonical_seed_cursor: 0,
            observation: mm::LiveDelegationResultDeliveryObservation::Ambiguous,
        },
    )
    .expect("ambiguous provider result delivery terminalizes without replay");
    assert!(resolved.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationResultAmbiguityRecoveryAuthorized {
            replacement_channel_id,
            canonical_seed_cursor: 0,
            ..
        } if replacement_channel_id == "channel-result-recovery"
    )));
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: INTERACTION.to_string(),
                operation_id: operation_id(),
                provider_turn_correlation: PROVIDER_TURN.to_string(),
                result_digest: "bounded-result-digest".to_string(),
                disposition: mm::LiveDelegationResultDisposition::DeferredContext,
            },
        )
        .is_err(),
        "an ambiguous result delivery cannot be authorized again"
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
        },
    )
    .expect("ambiguous result transport closes under generated recovery debt");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: "channel-result-recovery".to_string(),
            llm_identity: identity(),
            member_turn_reasoning: None,
        },
    )
    .expect("fresh result-recovery channel passes ordinary open admission");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveExecutionModeAdmission {
            session_id: SESSION.to_string(),
            channel_id: "channel-result-recovery".to_string(),
            profile_id: "test-function-bridge".to_string(),
            requested_mode: mm::LiveExecutionMode::FunctionBridge,
            function_bridge_available: true,
            client_context_available: false,
        },
    )
    .expect("result recovery mode is independently qualified");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::StageExperimentalLiveExecution {
            session_id: SESSION.to_string(),
            channel_id: "channel-result-recovery".to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor: 0,
            pending_receipt: "result-recovery-pending".to_string(),
        },
    )
    .expect("result-recovery replacement stages the exact carried seed");
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::BindLiveDelegationResultRecoveryChannel {
                activation_receipt: "unready-result-activation".to_string(),
                session_id: SESSION.to_string(),
                closing_channel_id: CHANNEL.to_string(),
                replacement_channel_id: "channel-result-recovery".to_string(),
                answer_observation_sequence: 12,
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                operation_id: operation_id(),
                result_digest: "bounded-result-digest".to_string(),
                canonical_seed_cursor: 0,
            }
        )
        .is_err(),
        "result recovery cannot activate before playback readiness"
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RegisterLivePlaybackOwner {
            session_id: SESSION.to_string(),
            channel_id: "channel-result-recovery".to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            owner_id: "result-recovery-owner".to_string(),
            readiness_id: "result-recovery-readiness".to_string(),
            pending_receipt: "result-recovery-pending".to_string(),
        },
    )
    .expect("result replacement playback readiness");
    let rebound = apply(
        &mut authority,
        mm::MeerkatMachineInput::BindLiveDelegationResultRecoveryChannel {
            activation_receipt: "result-recovery-activation".to_string(),
            session_id: SESSION.to_string(),
            closing_channel_id: CHANNEL.to_string(),
            replacement_channel_id: "channel-result-recovery".to_string(),
            answer_observation_sequence: 12,
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: operation_id(),
            result_digest: "bounded-result-digest".to_string(),
            canonical_seed_cursor: 0,
        },
    )
    .expect("provider answer and acknowledged seed bind result recovery atomically");
    assert!(rebound.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationResultRecoveryChannelBound {
            replacement_channel_id,
            answered: true,
            canonical_seed_cursor: 0,
            ..
        } if replacement_channel_id == "channel-result-recovery"
    )));
    assert_eq!(
        authority
            .state()
            .live_experimental_pending_receipt_by_channel
            .get("channel-result-recovery")
            .map(String::as_str),
        Some("result-recovery-pending")
    );
    assert_eq!(
        authority
            .state()
            .live_activation_receipt_by_channel
            .get("channel-result-recovery")
            .map(String::as_str),
        Some("result-recovery-activation")
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RevokeLiveChannelCloseCustody {
            session_id: SESSION.to_string(),
            channel_id: "channel-result-recovery".to_string(),
            pending_receipt: Some("result-recovery-pending".to_string()),
            activation_receipt: None,
        },
    )
    .expect("original pending receipt still revokes an activated result replacement");
}

#[test]
fn terminal_worker_supersession_requires_no_cancellation_and_allows_fresh_atomic_admission() {
    let mut authority = opened_authority();
    bind_and_legacy_atomic_admit(&mut authority);
    confirm_delegation_transcript(&mut authority);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            worker_identity: WORKER.to_string(),
            worker_ownership: mm::LiveDelegationWorkerOwnership::OwnedMember,
        },
    )
    .expect("worker start authority");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            started: true,
        },
    )
    .expect("worker running");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveDelegationWorkerTerminal {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            terminal: mm::LiveDelegationWorkerTerminalKind::Completed,
        },
    )
    .expect("terminal recorded");

    let next_interaction = "interaction-live-authority-next";
    let superseded = apply(
        &mut authority,
        mm::MeerkatMachineInput::SupersedeLiveInteraction {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            superseding_interaction_id: next_interaction.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
        },
    )
    .expect("terminal worker supersession is totally classified");
    assert!(superseded.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveInteractionSupersededWithoutCancellation {
            superseding_interaction_id,
            ..
        } if superseding_interaction_id == next_interaction
    )));

    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
        },
    )
    .expect("terminal worker retirement authority");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            retired: true,
        },
    )
    .expect("old worker retired");

    apply(
        &mut authority,
        mm::MeerkatMachineInput::AdmitLiveInteractionDelegation {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: next_interaction.to_string(),
            operation_id: mm::OperationId("operation-live-authority-next".to_string()),
            provider_turn_correlation: "opaque-provider-turn-next".to_string(),
            delegation_identity_present: true,
            actionable_input_present: true,
            exact_join: true,
        },
    )
    .expect("fresh operation is atomically admitted only after old retirement");
}

#[test]
fn running_worker_supersession_authorizes_cancellation_and_suppresses_late_terminal_result() {
    let mut authority = opened_authority();
    bind_and_legacy_atomic_admit(&mut authority);
    confirm_delegation_transcript(&mut authority);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            worker_identity: WORKER.to_string(),
            worker_ownership: mm::LiveDelegationWorkerOwnership::OwnedMember,
        },
    )
    .expect("worker start authority");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            started: true,
        },
    )
    .expect("worker running");

    let next_interaction = "interaction-live-authority-barge";
    let superseded = apply(
        &mut authority,
        mm::MeerkatMachineInput::SupersedeLiveInteraction {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            superseding_interaction_id: next_interaction.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
        },
    )
    .expect("running worker supersession is machine-classified as cancellation");
    assert!(superseded.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationCancellationAuthorized {
            operation_id: authorized_operation,
            reason: mm::LiveDelegationCancellationReason::Superseded,
            superseding_interaction_id: Some(superseding_interaction_id),
            ..
        } if authorized_operation == &operation_id()
            && superseding_interaction_id == next_interaction
    )));

    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationCancellation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            outcome: mm::LiveDelegationCancellationOutcome::Cancelled,
        },
    )
    .expect("authorized cancellation outcome is recorded");

    let terminal = apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveDelegationWorkerTerminal {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            terminal: mm::LiveDelegationWorkerTerminalKind::Completed,
        },
    )
    .expect("late terminal is recorded without reopening result eligibility");
    assert!(terminal.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationWorkerTerminalRecorded {
            operation_id: terminal_operation,
            late: true,
            result_eligible: false,
            ..
        } if terminal_operation == &operation_id()
    )));

    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
        },
    )
    .expect("late terminal worker retirement is machine-authorized");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            retired: true,
        },
    )
    .expect("late terminal worker is retired under exact authority");

    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: INTERACTION.to_string(),
                operation_id: operation_id(),
                provider_turn_correlation: PROVIDER_TURN.to_string(),
            },
        )
        .is_err(),
        "a cancelled operation's late completion never becomes releasable"
    );
}

#[test]
fn completed_turn_pending_worker_can_be_superseded_without_abandoning_new_active_turn() {
    let mut authority = opened_authority();
    bind_and_admit(&mut authority);
    confirm_delegation_transcript(&mut authority);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            worker_identity: WORKER.to_string(),
            worker_ownership: mm::LiveDelegationWorkerOwnership::OwnedMember,
        },
    )
    .expect("worker start authority");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            started: true,
        },
    )
    .expect("old worker running");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("old provider turn completes while its worker remains pending");

    let next_interaction = "interaction-live-authority-next-active";
    let next_provider_turn = "opaque-provider-turn-next-active";
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: next_interaction.to_string(),
            provider_turn_ref: next_provider_turn.to_string(),
        },
    )
    .expect("next provider turn is independently admitted");

    let superseded = apply(
        &mut authority,
        mm::MeerkatMachineInput::SupersedeLiveInteraction {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            superseding_interaction_id: next_interaction.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
        },
    )
    .expect("completed-turn pending worker receives exact supersession cancellation");
    assert!(superseded.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationCancellationAuthorized {
            interaction_id,
            operation_id: authorized_operation,
            reason: mm::LiveDelegationCancellationReason::Superseded,
            superseding_interaction_id: Some(superseding_interaction_id),
            ..
        } if interaction_id == INTERACTION
            && authorized_operation == &operation_id()
            && superseding_interaction_id == next_interaction
    )));
    assert_eq!(
        authority
            .state()
            .live_active_interaction_by_channel
            .get(CHANNEL)
            .map(String::as_str),
        Some(next_interaction),
        "old worker cancellation must not abandon the new provider turn"
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationCancellation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            outcome: mm::LiveDelegationCancellationOutcome::Cancelled,
        },
    )
    .expect("old worker cancellation resolves");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveDelegationWorkerTerminal {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            terminal: mm::LiveDelegationWorkerTerminalKind::Failed,
        },
    )
    .expect("old worker terminal is recorded late");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
        },
    )
    .expect("old worker retirement authority");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            retired: true,
        },
    )
    .expect("old worker retirement clears the serialized delegation slot");

    apply(
        &mut authority,
        mm::MeerkatMachineInput::AdmitLiveDelegation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: next_interaction.to_string(),
            operation_id: mm::OperationId("operation-next-active".to_string()),
            provider_turn_correlation: next_provider_turn.to_string(),
            delegation_identity_present: true,
            actionable_input_present: true,
            exact_join: true,
        },
    )
    .expect("new active turn can attach its delegation after old retirement");
}

#[test]
fn failed_start_retirement_clears_the_active_channel_fail_closed() {
    let mut authority = opened_authority();
    bind_and_admit(&mut authority);
    confirm_delegation_transcript(&mut authority);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.to_string(),
            worker_identity: WORKER.to_string(),
            worker_ownership: mm::LiveDelegationWorkerOwnership::OwnedMember,
        },
    )
    .expect("worker start authority");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            started: false,
        },
    )
    .expect("failed start is recorded");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
        },
    )
    .expect("failed start retirement authority");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: operation_id(),
            worker_identity: WORKER.to_string(),
            retired: true,
        },
    )
    .expect("failed start is retired and its interaction abandoned");

    apply(
        &mut authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("the exact failed-start provider turn still owns occupancy until finish");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: "interaction-after-failed-start".to_string(),
            provider_turn_ref: "provider-after-failed-start".to_string(),
        },
    )
    .expect("the next exact provider turn is admitted after the prior finish");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AdmitLiveDelegation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: "interaction-after-failed-start".to_string(),
            operation_id: mm::OperationId("operation-after-failed-start".to_string()),
            provider_turn_correlation: "provider-after-failed-start".to_string(),
            delegation_identity_present: true,
            actionable_input_present: true,
            exact_join: true,
        },
    )
    .expect("failed start cannot wedge the channel");
}

#[test]
fn stale_fence_and_ambiguous_context_retry_are_rejected() {
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    enqueue_mirror_row(&mut authority, "context-1", 1);

    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: mm::FenceToken(fence().0 + 1),
                generation: generation(),
                append_id: "context-1".to_string(),
                previous_cursor: 0,
                next_cursor: 1,
            },
        )
        .is_err()
    );

    let authorized = apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-1".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
        },
    )
    .expect("exact cursor edge receives pre-send authority");
    assert!(authorized.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveContextAppendAuthorized {
            append_id,
            previous_cursor: 0,
            next_cursor: 1,
            ..
        } if append_id == "context-1"
    )));

    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-1".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
            replacement_channel_id: "channel-live-recovery".to_string(),
            canonical_seed_cursor: 1,
            observation: mm::LiveContextAppendObservation::Ambiguous,
        },
    )
    .expect("first ambiguous observation records a no-retry fence");

    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::ResolveLiveContextAppend {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                append_id: "context-1".to_string(),
                previous_cursor: 0,
                next_cursor: 1,
                replacement_channel_id: String::new(),
                canonical_seed_cursor: 0,
                observation: mm::LiveContextAppendObservation::Delivered,
            },
        )
        .is_err()
    );
}

#[test]
fn ambiguity_recovery_answer_and_seed_binding_commit_atomically() {
    assert_ambiguity_recovery_answer_and_seed_binding(false, false);
}

#[test]
fn concurrent_context_recovery_reserves_pin_without_claiming_provider_delivery() {
    assert_ambiguity_recovery_answer_and_seed_binding(true, false);
}

#[test]
fn causal_recovery_retires_covered_outbox_only_on_exact_summary_ack() {
    assert_ambiguity_recovery_answer_and_seed_binding(true, true);
}

fn assert_ambiguity_recovery_answer_and_seed_binding(concurrent: bool, covered_tail: bool) {
    const REPLACEMENT: &str = "channel-live-recovery-atomic";
    let source_cursor = if covered_tail { 3 } else { 1 };
    let delivered_seed = if concurrent { 0 } else { source_cursor };
    let mut authority = opened_authority();
    if covered_tail {
        stage_bootstrap(&mut authority, 0);
        activate_bootstrap(&mut authority);
        let observation_id = record_source(
            &mut authority,
            CHANNEL,
            "bootstrap-job",
            "delayed-pre-ack-causal",
        );
        authorize_bootstrap(&mut authority, 0);
        resolve_bootstrap(
            &mut authority,
            0,
            mm::LiveContextAppendObservation::Delivered,
        )
        .expect("initial summary ACK");
        apply(
            &mut authority,
            mm::MeerkatMachineInput::EnqueueLiveContextRow {
                channel_id: CHANNEL.into(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                append_id: "context-recovery-atomic".into(),
                canonical_cursor: 1,
                content_digest: "causal-correction".into(),
                commit_authority_token: "causal-commit".into(),
                disposition: mm::LiveContextRowDisposition::AlreadyPresentInLiveChannel,
                payload_availability: mm::LiveContextPayloadAvailability::Materializable,
                row_source: mm::LiveContextRowSource::Conversation,
                row_author: mm::LiveContextRowAuthor::User,
                observation_id: Some(observation_id),
            },
        )
        .expect("queue causal correction");
        assert_eq!(
            authority.state().live_context_queued_disposition_by_append["context-recovery-atomic"],
            mm::LiveContextRowDisposition::ReassertCausalTail
        );
        enqueue_mirror_row(&mut authority, "covered-two", 2);
        enqueue_mirror_row(&mut authority, "covered-three", 3);
    } else {
        bind_experimental(&mut authority, 0);
        enqueue_mirror_row(&mut authority, "context-recovery-atomic", 1);
    }
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-recovery-atomic".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
        },
    )
    .expect("exact append is authorized before ambiguous delivery");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-recovery-atomic".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
            replacement_channel_id: REPLACEMENT.to_string(),
            canonical_seed_cursor: source_cursor,
            observation: mm::LiveContextAppendObservation::Ambiguous,
        },
    )
    .expect("ambiguity creates an exact replacement obligation");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
        },
    )
    .expect("ambiguous transport is closed before replacement open");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: REPLACEMENT.to_string(),
            llm_identity: identity(),
            member_turn_reasoning: None,
        },
    )
    .expect("exact replacement receives ordinary open admission");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveExecutionModeAdmission {
            session_id: SESSION.to_string(),
            channel_id: REPLACEMENT.to_string(),
            profile_id: "test-function-bridge".to_string(),
            requested_mode: mm::LiveExecutionMode::FunctionBridge,
            function_bridge_available: true,
            client_context_available: false,
        },
    )
    .expect("context recovery mode is independently qualified");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::StageExperimentalLiveExecution {
            session_id: SESSION.to_string(),
            channel_id: REPLACEMENT.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor: delivered_seed,
            pending_receipt: "context-recovery-pending".to_string(),
        },
    )
    .expect("exact recovery replacement is staged before provider answer");
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::BindLiveContextRecoveryChannel {
                activation_receipt: "unready-context-activation".to_string(),
                session_id: SESSION.to_string(),
                closing_channel_id: CHANNEL.to_string(),
                replacement_channel_id: REPLACEMENT.to_string(),
                answer_observation_sequence: 9,
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                append_id: "context-recovery-atomic".to_string(),
                canonical_seed_cursor: 1,
            }
        )
        .is_err(),
        "context recovery cannot activate before playback readiness"
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RegisterLivePlaybackOwner {
            session_id: SESSION.to_string(),
            channel_id: REPLACEMENT.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            owner_id: "context-recovery-owner".to_string(),
            readiness_id: "context-recovery-readiness".to_string(),
            pending_receipt: "context-recovery-pending".to_string(),
        },
    )
    .expect("context replacement playback readiness");

    if concurrent {
        for reserved_cursor in [source_cursor + 1, source_cursor] {
            let result = apply(
                &mut authority,
                mm::MeerkatMachineInput::BeginLiveContextPreparation {
                    session_id: SESSION.into(),
                    channel_id: REPLACEMENT.into(),
                    lease_id: "recovery-summary".into(),
                    reserved_cursor,
                    runtime_id: runtime_id(),
                    fence_token: fence(),
                    generation: generation(),
                },
            );
            if reserved_cursor == source_cursor {
                result.expect("reserve pinned source");
            } else {
                assert!(result.is_err(), "capture must match exact recovery pin");
            }
        }
        if covered_tail {
            assert_eq!(
                authority.state().live_context_queued_append_by_cursor.len(),
                0,
                "the recovery authorization ended the rows the replacement's seed carries"
            );
            apply(
                &mut authority,
                mm::MeerkatMachineInput::EnqueueLiveContextRow {
                    channel_id: REPLACEMENT.into(),
                    runtime_id: runtime_id(),
                    fence_token: fence(),
                    generation: generation(),
                    append_id: "new-tail-four".into(),
                    canonical_cursor: 4,
                    content_digest: "new-tail".into(),
                    commit_authority_token: "new-tail-commit".into(),
                    disposition: mm::LiveContextRowDisposition::MirrorParentText,
                    payload_availability: mm::LiveContextPayloadAvailability::Materializable,
                    row_source: mm::LiveContextRowSource::Conversation,
                    row_author: mm::LiveContextRowAuthor::User,
                    observation_id: None,
                },
            )
            .expect("new tail arrives after capture");
        }
    }

    let transition = apply(
        &mut authority,
        mm::MeerkatMachineInput::BindLiveContextRecoveryChannel {
            activation_receipt: "context-recovery-activation".to_string(),
            session_id: SESSION.to_string(),
            closing_channel_id: CHANNEL.to_string(),
            replacement_channel_id: REPLACEMENT.to_string(),
            answer_observation_sequence: 9,
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-recovery-atomic".to_string(),
            canonical_seed_cursor: delivered_seed,
        },
    )
    .expect("provider answer truth and acknowledged recovery seed bind atomically");

    assert!(transition.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveContextRecoveryChannelBound {
            replacement_channel_id,
            status: mm::LiveWebrtcAnswerPublicStatus::Answered,
            answered: true,
            answer_observation_sequence: 9,
            canonical_seed_cursor,
            ..
        } if replacement_channel_id == REPLACEMENT && *canonical_seed_cursor == delivered_seed
    )));
    assert_eq!(
        authority
            .state()
            .live_context_cursor_by_channel
            .get(REPLACEMENT),
        Some(&delivered_seed)
    );
    assert_eq!(
        authority
            .state()
            .live_webrtc_answer_status_by_channel
            .get(REPLACEMENT),
        Some(&mm::LiveWebrtcAnswerPublicStatus::Answered)
    );
    assert_eq!(
        authority
            .state()
            .live_experimental_pending_receipt_by_channel
            .get(REPLACEMENT)
            .map(String::as_str),
        Some("context-recovery-pending")
    );
    if concurrent {
        if covered_tail {
            assert_eq!(
                authority.state().live_context_queued_append_by_cursor.len(),
                1,
                "binding provider zero keeps the newer tail"
            );
        }
        acknowledge_recovery_bootstrap(&mut authority, REPLACEMENT, source_cursor);
        if covered_tail {
            for retired in ["covered-two", "covered-three"] {
                assert!(
                    !authority
                        .state()
                        .live_context_queued_session_by_append
                        .contains_key(retired)
                );
                assert!(
                    !authority
                        .state()
                        .live_context_queued_cursor_by_append
                        .contains_key(retired)
                );
                assert!(
                    !authority
                        .state()
                        .live_context_queued_digest_by_append
                        .contains_key(retired)
                );
                assert!(
                    !authority
                        .state()
                        .live_context_queued_commit_token_by_append
                        .contains_key(retired)
                );
                assert!(
                    !authority
                        .state()
                        .live_context_queued_disposition_by_append
                        .contains_key(retired)
                );
            }
            assert_eq!(
                authority.state().live_context_queued_append_by_cursor.len(),
                1
            );
            assert_eq!(
                authority.state().live_context_queued_append_by_cursor[&4],
                "new-tail-four"
            );
        }
    }
    assert_eq!(
        authority
            .state()
            .live_activation_receipt_by_channel
            .get(REPLACEMENT)
            .map(String::as_str),
        Some("context-recovery-activation")
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RevokeLiveChannelCloseCustody {
            session_id: SESSION.to_string(),
            channel_id: REPLACEMENT.to_string(),
            pending_receipt: Some("context-recovery-pending".to_string()),
            activation_receipt: None,
        },
    )
    .expect("original pending receipt still revokes an activated context replacement");
}

fn acknowledge_recovery_bootstrap(
    authority: &mut mm::MeerkatMachineAuthority,
    channel: &str,
    reserved_cursor: u64,
) {
    assert!(
        authority
            .state()
            .live_activation_receipt_by_channel
            .contains_key(channel)
    );
    assert!(
        authority
            .state()
            .live_experimental_pending_receipt_by_channel
            .contains_key(channel)
    );
    assert_eq!(authority.state().live_context_cursor_by_channel[channel], 0);
    assert_eq!(
        authority.state().live_context_reserved_cursor_by_channel[channel],
        reserved_cursor
    );
    apply(
        authority,
        mm::MeerkatMachineInput::GenerateLiveContextPreparation {
            session_id: SESSION.into(),
            channel_id: channel.into(),
            lease_id: "recovery-summary".into(),
        },
    )
    .expect("generate exact recovery source");
    // The recovery summary is released like any startup history: once the
    // conversation starts on this channel (guard
    // `conversation_started_on_channel`), never into the replacement's
    // silence.
    user_speaks_on(authority, channel);
    apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextBootstrapAppend {
            session_id: SESSION.into(),
            channel_id: channel.into(),
            lease_id: "recovery-summary".into(),
            append_id: "recovery-summary-append".into(),
            content_digest: "exact-summary".into(),
            reserved_cursor,
        },
    )
    .expect("authorize reserved-prefix append after empty media binds");
    record_bootstrap_cut(
        authority,
        channel,
        "recovery-summary",
        "recovery-summary-append",
        "exact-summary",
        reserved_cursor,
    )
    .expect("linearize exact native ACK cut");
    assert_eq!(authority.state().live_context_cursor_by_channel[channel], 0);
    if authority
        .state()
        .live_context_queued_append_by_cursor
        .keys()
        .any(|cursor| *cursor <= reserved_cursor)
        && authority
            .state()
            .live_context_queued_append_by_cursor
            .keys()
            .any(|cursor| *cursor > reserved_cursor)
    {
        let mut keeps_covered = bootstrap_resolution_input(
            authority,
            channel,
            "recovery-summary",
            "recovery-summary-append",
            "exact-summary",
            reserved_cursor,
            mm::LiveContextAppendObservation::Rejected,
        );
        if let mm::MeerkatMachineInput::ResolveLiveContextBootstrapAppend { observation, .. } =
            &mut keeps_covered
        {
            *observation = mm::LiveContextAppendObservation::Delivered;
        }
        assert!(
            apply(authority, keeps_covered).is_err(),
            "ACK cannot leave covered obligations behind"
        );
        let mut deletes_new_tail = bootstrap_resolution_input(
            authority,
            channel,
            "recovery-summary",
            "recovery-summary-append",
            "exact-summary",
            reserved_cursor,
            mm::LiveContextAppendObservation::Delivered,
        );
        if let mm::MeerkatMachineInput::ResolveLiveContextBootstrapAppend {
            retained_sessions,
            retained_cursors,
            retained_digests,
            retained_commits,
            retained_dispositions,
            retained_append_by_cursor,
            ..
        } = &mut deletes_new_tail
        {
            retained_sessions.clear();
            retained_cursors.clear();
            retained_digests.clear();
            retained_commits.clear();
            retained_dispositions.clear();
            retained_append_by_cursor.clear();
        }
        assert!(
            apply(authority, deletes_new_tail).is_err(),
            "ACK cannot retire new tail beyond its reserved source"
        );
        assert_eq!(authority.state().live_context_cursor_by_channel[channel], 0);
    }
    let input = bootstrap_resolution_input(
        authority,
        channel,
        "recovery-summary",
        "recovery-summary-append",
        "exact-summary",
        reserved_cursor,
        mm::LiveContextAppendObservation::Delivered,
    );
    apply(authority, input).expect("only exact summary ACK covers the prefix");
    assert_eq!(
        authority.state().live_context_cursor_by_channel[channel],
        reserved_cursor
    );
}

#[test]
fn concurrent_result_recovery_validates_nonzero_pin_but_binds_empty_provider_context() {
    const REPLACEMENT: &str = "result-recovery-concurrent";
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 3);
    admit_provider_turn_delegation(&mut authority);
    prepare_confirmed_completed_worker(&mut authority);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.into(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.into(),
        },
    )
    .expect("release completed result");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.into(),
            operation_id: operation_id(),
            provider_turn_correlation: PROVIDER_TURN.into(),
            result_digest: "result-digest".into(),
            disposition: mm::LiveDelegationResultDisposition::OpenTurn,
        },
    )
    .expect("authorize result send");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationResultDelivery {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: operation_id(),
            result_digest: "result-digest".into(),
            replacement_channel_id: REPLACEMENT.into(),
            canonical_seed_cursor: 3,
            observation: mm::LiveDelegationResultDeliveryObservation::Ambiguous,
        },
    )
    .expect("pin result recovery source");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveOpenAdmission {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
        },
    )
    .expect("close old result channel");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveOpenAdmission {
            session_id: SESSION.into(),
            channel_id: REPLACEMENT.into(),
            llm_identity: identity(),
            member_turn_reasoning: None,
        },
    )
    .expect("open recovery replacement");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveExecutionModeAdmission {
            session_id: SESSION.into(),
            channel_id: REPLACEMENT.into(),
            profile_id: "test-function-bridge".into(),
            requested_mode: mm::LiveExecutionMode::FunctionBridge,
            function_bridge_available: true,
            client_context_available: false,
        },
    )
    .expect("resolve replacement mode");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::StageExperimentalLiveExecution {
            session_id: SESSION.into(),
            channel_id: REPLACEMENT.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor: 0,
            pending_receipt: "result-recovery-pending".into(),
        },
    )
    .expect("stage empty media");
    for reserved_cursor in [4, 3] {
        let result = apply(
            &mut authority,
            mm::MeerkatMachineInput::BeginLiveContextPreparation {
                session_id: SESSION.into(),
                channel_id: REPLACEMENT.into(),
                lease_id: "recovery-summary".into(),
                reserved_cursor,
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
            },
        );
        if reserved_cursor == 3 {
            result.expect("reserve exact result recovery source");
        } else {
            assert!(result.is_err(), "wrong source cannot satisfy recovery");
        }
    }
    let bind =
        |canonical_seed_cursor| mm::MeerkatMachineInput::BindLiveDelegationResultRecoveryChannel {
            session_id: SESSION.into(),
            closing_channel_id: CHANNEL.into(),
            replacement_channel_id: REPLACEMENT.into(),
            answer_observation_sequence: 1,
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: operation_id(),
            result_digest: "result-digest".into(),
            canonical_seed_cursor,
            activation_receipt: "result-recovery-active".into(),
        };
    assert!(
        apply(&mut authority, bind(0)).is_err(),
        "even an exact empty provider seed requires registered playback ownership"
    );
    register_recovery_playback_owner(&mut authority, REPLACEMENT, "result-recovery-pending");
    assert!(
        apply(&mut authority, bind(3)).is_err(),
        "reserved source is not delivered seed"
    );
    apply(&mut authority, bind(0)).expect("bind exactly acknowledged empty context");
    assert_eq!(
        authority
            .state()
            .live_activation_receipt_by_channel
            .get(REPLACEMENT)
            .map(String::as_str),
        Some("result-recovery-active")
    );
    assert_eq!(
        authority
            .state()
            .live_experimental_pending_receipt_by_channel
            .get(REPLACEMENT)
            .map(String::as_str),
        Some("result-recovery-pending")
    );
    acknowledge_recovery_bootstrap(&mut authority, REPLACEMENT, 3);
}

#[test]
fn ambiguous_context_recovery_seeds_all_committed_rows_without_claiming_acknowledgement() {
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    enqueue_mirror_row(&mut authority, "queued-first", 1);
    enqueue_mirror_row(&mut authority, "queued-later", 2);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "queued-first".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
        },
    )
    .expect("authorize exact first edge");
    for canonical_seed_cursor in [1, 3] {
        assert!(
            apply(
                &mut authority,
                mm::MeerkatMachineInput::ResolveLiveContextAppend {
                    channel_id: CHANNEL.to_string(),
                    runtime_id: runtime_id(),
                    fence_token: fence(),
                    generation: generation(),
                    append_id: "queued-first".to_string(),
                    previous_cursor: 0,
                    next_cursor: 1,
                    replacement_channel_id: "fresh-recovery".to_string(),
                    canonical_seed_cursor,
                    observation: mm::LiveContextAppendObservation::Ambiguous,
                }
            )
            .is_err(),
            "recovery cannot omit or invent canonical rows"
        );
    }
    let resolved = apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "queued-first".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
            replacement_channel_id: "fresh-recovery".to_string(),
            canonical_seed_cursor: 2,
            observation: mm::LiveContextAppendObservation::Ambiguous,
        },
    )
    .expect("canonical recovery includes queued undelivered rows");
    assert!(resolved.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveContextAmbiguityRecoveryAuthorized {
            canonical_seed_cursor: 2,
            ..
        }
    )));
    assert_eq!(
        authority
            .state()
            .live_context_cursor_by_channel
            .get(CHANNEL),
        Some(&0),
        "a recovery seed is not a provider acknowledgement"
    );
}

#[test]
fn context_resolution_without_pre_send_authority_is_rejected() {
    let mut authority = opened_authority();
    bind_only(&mut authority);

    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::ResolveLiveContextAppend {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                append_id: "never-authorized".to_string(),
                previous_cursor: 0,
                next_cursor: 1,
                replacement_channel_id: String::new(),
                canonical_seed_cursor: 0,
                observation: mm::LiveContextAppendObservation::Delivered,
            },
        )
        .is_err()
    );
}

#[test]
fn close_interrupted_context_spends_attempt_without_retry_or_replacement() {
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    enqueue_mirror_row(&mut authority, "context-interrupted", 1);
    let request = mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
        channel_id: CHANNEL.to_string(),
        runtime_id: runtime_id(),
        fence_token: fence(),
        generation: generation(),
        append_id: "context-interrupted".to_string(),
        previous_cursor: 0,
        next_cursor: 1,
    };
    apply(&mut authority, request.clone()).expect("pre-send authority");
    let interrupted = apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-interrupted".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
            replacement_channel_id: String::new(),
            canonical_seed_cursor: 0,
            observation: mm::LiveContextAppendObservation::InterruptedByClose,
        },
    )
    .expect("interrupted append settles without claiming zero consumption");
    assert!(interrupted.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveContextAppendResolved {
            cursor: 0,
            observation: mm::LiveContextAppendObservation::InterruptedByClose,
            retry_allowed: false,
            ..
        }
    )));
    assert!(
        !interrupted.effects().iter().any(|effect| matches!(
            effect,
            mm::MeerkatMachineEffect::LiveContextAmbiguityRecoveryAuthorized { .. }
        )),
        "an explicit close cannot trigger automatic replacement"
    );
    assert!(
        authority
            .state()
            .live_context_ambiguous_no_retry
            .contains("context-interrupted")
    );
    assert!(
        apply(&mut authority, request).is_err(),
        "interrupted attempt is permanently spent"
    );
}

/// The ambiguous resolution of `append_id`'s pending edge as the runtime
/// submits it: with a fresh replacement identity, and the edge's own next
/// cursor as the seed (nothing else is queued).
fn ambiguous_resolution(
    append_id: &str,
    previous_cursor: u64,
    next_cursor: u64,
) -> mm::MeerkatMachineInput {
    mm::MeerkatMachineInput::ResolveLiveContextAppend {
        channel_id: CHANNEL.to_string(),
        runtime_id: runtime_id(),
        fence_token: fence(),
        generation: generation(),
        append_id: append_id.to_string(),
        previous_cursor,
        next_cursor,
        replacement_channel_id: "fresh-recovery".to_string(),
        canonical_seed_cursor: next_cursor,
        observation: mm::LiveContextAppendObservation::Ambiguous,
    }
}

/// A channel whose history summary failed during the call: its reserved
/// prefix of three rows is forgone, and the row committed during the call
/// (`typed-tail`, cursor 4) is authorized, its append in flight.
fn failed_summary_with_append_in_flight() -> mm::MeerkatMachineAuthority {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    activate_bootstrap(&mut authority);
    user_speaks(&mut authority);
    enqueue_mirror_row(&mut authority, "typed-tail", 4);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::FailLiveContextPreparation {
            session_id: SESSION.into(),
            channel_id: CHANNEL.into(),
            lease_id: "bootstrap-job".into(),
            reason: mm::LiveContextPreparationFailure::Generation,
        },
    )
    .expect("the generation failure is recorded");
    let forgo = bootstrap_forgo_input(&authority, CHANNEL, "bootstrap-job", 3);
    apply(&mut authority, forgo).expect("the failed bootstrap forgoes its reserved prefix");
    authorize_typed_tail(&mut authority, 3, 4);
    authority
}

fn authorize_typed_tail(
    authority: &mut mm::MeerkatMachineAuthority,
    previous_cursor: u64,
    next_cursor: u64,
) {
    apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.into(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "typed-tail".into(),
            previous_cursor,
            next_cursor,
        },
    )
    .expect("the row committed during the call is authorized");
}

/// The first step of an explicit close: the channel's close custody is
/// revoked under its pending receipt.
fn revoke_close_custody(authority: &mut mm::MeerkatMachineAuthority) {
    apply(
        authority,
        mm::MeerkatMachineInput::RevokeLiveChannelCloseCustody {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            pending_receipt: Some("pending-receipt".to_string()),
            activation_receipt: None,
        },
    )
    .expect("the close revokes the channel's custody");
}

/// An append that is in flight when an explicit close revokes its channel's
/// custody, and is then answered ambiguous, is spent without retry like a
/// close interruption. It authorizes no replacement: the channel is ending,
/// and the replacement identity and seed the resolution names are not used.
#[test]
fn an_ambiguous_append_on_a_revoked_channel_authorizes_no_replacement() {
    for summary_failed in [true, false] {
        let (mut authority, previous_cursor, next_cursor) = if summary_failed {
            (failed_summary_with_append_in_flight(), 3, 4)
        } else {
            let mut authority = opened_authority();
            bind_experimental(&mut authority, 0);
            enqueue_mirror_row(&mut authority, "typed-tail", 1);
            authorize_typed_tail(&mut authority, 0, 1);
            (authority, 0, 1)
        };
        revoke_close_custody(&mut authority);

        let resolved = apply(
            &mut authority,
            ambiguous_resolution("typed-tail", previous_cursor, next_cursor),
        )
        .expect("the ambiguous append is resolved on the closing channel");
        assert!(
            resolved.effects().iter().any(|effect| matches!(
                effect,
                mm::MeerkatMachineEffect::LiveContextAppendResolved {
                    cursor,
                    observation: mm::LiveContextAppendObservation::Ambiguous,
                    retry_allowed: false,
                    ..
                } if *cursor == previous_cursor
            )),
            "summary failed {summary_failed}: the append is spent where it stood"
        );
        assert!(
            !resolved.effects().iter().any(|effect| matches!(
                effect,
                mm::MeerkatMachineEffect::LiveContextAmbiguityRecoveryAuthorized { .. }
            )),
            "summary failed {summary_failed}: a closing channel is given no replacement"
        );
        let state = authority.state();
        assert!(
            state
                .live_context_recovery_replacement_by_channel
                .is_empty()
                && state.live_context_recovery_source_by_replacement.is_empty(),
            "summary failed {summary_failed}: no recovery is recorded"
        );
        assert!(
            !state
                .live_channel_session_by_channel
                .contains_key("fresh-recovery"),
            "summary failed {summary_failed}: the named replacement is not admitted"
        );
        assert!(state.live_context_ambiguous_no_retry.contains("typed-tail"));
        assert!(
            !state
                .live_context_pending_append_by_channel
                .contains_key(CHANNEL),
            "summary failed {summary_failed}: no append stays pending"
        );
        assert_eq!(
            state.live_context_cursor_by_channel.get(CHANNEL),
            Some(&previous_cursor),
            "summary failed {summary_failed}: an ambiguous append is not an acknowledgement"
        );
        assert!(
            apply(
                &mut authority,
                ambiguous_resolution("typed-tail", previous_cursor, next_cursor),
            )
            .is_err(),
            "summary failed {summary_failed}: the spent append is resolved once"
        );
    }
}

/// Control: the same ambiguous append on a channel whose custody is not
/// revoked still authorizes its replacement, and a close that begins
/// afterwards cancels that replacement.
#[test]
fn an_ambiguous_append_on_a_channel_that_is_not_revoked_still_authorizes_its_replacement() {
    let mut authority = failed_summary_with_append_in_flight();
    let resolved = apply(&mut authority, ambiguous_resolution("typed-tail", 3, 4))
        .expect("the ambiguous append authorizes its recovery");
    assert!(resolved.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveContextAmbiguityRecoveryAuthorized {
            canonical_seed_cursor: 4,
            ..
        }
    )));
    assert_eq!(
        authority
            .state()
            .live_context_recovery_replacement_by_channel
            .get(CHANNEL)
            .map(String::as_str),
        Some("fresh-recovery")
    );
    revoke_close_custody(&mut authority);
    assert!(
        authority
            .state()
            .live_cancelled_recovery_channels
            .contains("fresh-recovery"),
        "a close that begins after the recovery cancels its replacement"
    );
}

#[test]
fn rejected_context_append_clears_pending_edge_without_advancing_cursor() {
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    enqueue_mirror_row(&mut authority, "context-rejected", 1);

    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-rejected".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
        },
    )
    .expect("pre-send authority");
    let rejected = apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-rejected".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
            replacement_channel_id: String::new(),
            canonical_seed_cursor: 0,
            observation: mm::LiveContextAppendObservation::Rejected,
        },
    )
    .expect("known rejection resolves without advancing");
    assert!(rejected.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveContextAppendResolved {
            cursor: 0,
            observation: mm::LiveContextAppendObservation::Rejected,
            retry_allowed: true,
            ..
        }
    )));

    enqueue_mirror_row(&mut authority, "context-retry", 1);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-retry".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
        },
    )
    .expect("new append identity can retry the unadvanced edge");
}

#[test]
fn active_turn_defers_context_without_loss_and_rows_send_in_canonical_order() {
    let mut authority = opened_authority();
    bind_experimental(&mut authority, 0);
    enqueue_mirror_row(&mut authority, "context-first", 1);
    enqueue_mirror_row(&mut authority, "context-second", 2);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("provider turn is active");

    let deferred = apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-first".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
        },
    )
    .expect("active turn produces typed deferral without issuing send authority");
    assert!(deferred.effects().iter().any(|effect| matches!(effect,
        mm::MeerkatMachineEffect::LiveContextAppendDeferred { append_id, .. }
            if append_id == "context-first")));
    assert!(!deferred.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveContextAppendAuthorized { .. }
    )));
    assert_eq!(
        authority
            .state()
            .live_context_queued_append_by_cursor
            .get(&1)
            .map(String::as_str),
        Some("context-first"),
        "deferred row remains in generated custody"
    );

    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::CompleteLiveInteraction {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                provider_turn_ref: "unrelated-provider-turn".to_string(),
            },
        )
        .is_err(),
        "an unrelated provider turn cannot open the context boundary"
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("provider turn reaches safe boundary");

    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                append_id: "context-second".to_string(),
                previous_cursor: 1,
                next_cursor: 2,
            },
        )
        .is_err(),
        "row two cannot overtake the canonical outbox head"
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-first".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
        },
    )
    .expect("first row authorizes once at safe boundary");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-first".to_string(),
            previous_cursor: 0,
            next_cursor: 1,
            replacement_channel_id: String::new(),
            canonical_seed_cursor: 0,
            observation: mm::LiveContextAppendObservation::Delivered,
        },
    )
    .expect("first row acknowledgement advances cursor exactly once");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveContextAppend {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            append_id: "context-second".to_string(),
            previous_cursor: 1,
            next_cursor: 2,
        },
    )
    .expect("second row authorizes only after first acknowledgement");
}

fn bridge_operation_id() -> mm::OperationId {
    mm::OperationId("bridge-operation-live-authority".to_string())
}

fn activate_experimental_channel(
    authority: &mut mm::MeerkatMachineAuthority,
    channel_id: &str,
    pending_receipt: &str,
    owner_id: &str,
    readiness_id: &str,
    activation_receipt: &str,
    answer_observation_sequence: u64,
) {
    apply(
        authority,
        mm::MeerkatMachineInput::ResolveLiveExecutionModeAdmission {
            session_id: SESSION.to_string(),
            channel_id: channel_id.to_string(),
            profile_id: "test-function-bridge".to_string(),
            requested_mode: mm::LiveExecutionMode::FunctionBridge,
            function_bridge_available: true,
            client_context_available: false,
        },
    )
    .expect("function bridge mode is qualified for the exact channel");
    apply(
        authority,
        mm::MeerkatMachineInput::StageExperimentalLiveExecution {
            session_id: SESSION.to_string(),
            channel_id: channel_id.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor: 0,
            pending_receipt: pending_receipt.to_string(),
        },
    )
    .expect("exact channel execution is staged");
    apply(
        authority,
        mm::MeerkatMachineInput::RegisterLivePlaybackOwner {
            session_id: SESSION.to_string(),
            channel_id: channel_id.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            owner_id: owner_id.to_string(),
            readiness_id: readiness_id.to_string(),
            pending_receipt: pending_receipt.to_string(),
        },
    )
    .expect("exact channel playback owner is ready");
    apply(
        authority,
        mm::MeerkatMachineInput::RecordLiveWebrtcAnswerAcceptedAndBindExecution {
            session_id: SESSION.to_string(),
            channel_id: channel_id.to_string(),
            answer_observation_sequence,
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor: 0,
            activation_receipt: activation_receipt.to_string(),
        },
    )
    .expect("exact channel execution becomes active");
}

fn observe_live_bridge_lineage(
    authority: &mut mm::MeerkatMachineAuthority,
    channel_id: &str,
    interaction_id: &str,
    provider_turn_ref: &str,
) {
    apply(
        authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: channel_id.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: interaction_id.to_string(),
            provider_turn_ref: provider_turn_ref.to_string(),
        },
    )
    .expect("exact channel provider turn establishes structural lineage");
}

#[allow(clippy::too_many_arguments)]
fn admit_live_bridge_on_channel(
    authority: &mut mm::MeerkatMachineAuthority,
    channel_id: &str,
    interaction_id: &str,
    operation_id: mm::OperationId,
    provider_turn_ref: &str,
    provider_delegation_ref: &str,
    provider_call_ref: &str,
    request_digest: &str,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    apply(
        authority,
        mm::MeerkatMachineInput::AdmitLiveBridgeOperation {
            session_id: SESSION.to_string(),
            channel_id: channel_id.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: interaction_id.to_string(),
            operation_id,
            provider_turn_ref: provider_turn_ref.to_string(),
            provider_delegation_ref: provider_delegation_ref.to_string(),
            provider_call_ref: provider_call_ref.to_string(),
            agent_identity: mm::AgentIdentity("durable-agent".to_string()),
            canonical_context_revision: "canonical-revision".to_string(),
            request_digest: request_digest.to_string(),
            original_work: "test-original-work".to_string(),
            structural_lineage_proven: true,
        },
    )
}

fn prepare_live_bridge_lineage(authority: &mut mm::MeerkatMachineAuthority) {
    bind_experimental(authority, 0);
    apply(
        authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("provider turn establishes structural lineage");
}

fn admit_live_bridge(authority: &mut mm::MeerkatMachineAuthority) {
    apply(
        authority,
        mm::MeerkatMachineInput::AdmitLiveBridgeOperation {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
            provider_delegation_ref: "opaque-delegation".to_string(),
            provider_call_ref: "opaque-call".to_string(),
            agent_identity: mm::AgentIdentity("durable-agent".to_string()),
            canonical_context_revision: "canonical-revision".to_string(),
            request_digest: "request-digest-without-text-equivalence".to_string(),
            original_work: "test-original-work".to_string(),
            structural_lineage_proven: true,
        },
    )
    .expect("structurally correlated durable-member bridge is admitted");
}

fn issue_and_consume_live_bridge_effect(
    authority: &mut mm::MeerkatMachineAuthority,
    authority_id: &str,
    kind: mm::LiveBridgeEffectKind,
) {
    apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveBridgeEffect {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            authority_id: authority_id.to_string(),
            kind,
        },
    )
    .expect("effect authority is issued");
    apply(
        authority,
        mm::MeerkatMachineInput::ConsumeLiveBridgeEffectAuthority {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: bridge_operation_id(),
            authority_id: authority_id.to_string(),
            kind,
        },
    )
    .expect("effect authority is consumed into in-flight custody");
}

#[test]
fn live_bridge_provider_refs_are_channel_scoped_and_stale_callbacks_are_fenced() {
    const CHANNEL_B: &str = "channel-live-authority-b";
    const INTERACTION_A: &str = "interaction-live-authority-a";
    const INTERACTION_B: &str = "interaction-live-authority-b";
    const PROVIDER_TURN_A: &str = "opaque-provider-turn-a";
    const PROVIDER_TURN_B: &str = "opaque-provider-turn-b";
    const SHARED_DELEGATION_REF: &str = "provider-local-delegation-1";
    const SHARED_CALL_REF: &str = "provider-local-call-1";

    let operation_a = mm::OperationId("bridge-operation-channel-a".to_string());
    let operation_b = mm::OperationId("bridge-operation-channel-b".to_string());
    let mut authority = opened_authority();

    activate_experimental_channel(
        &mut authority,
        CHANNEL,
        "pending-a",
        "owner-a",
        "readiness-a",
        "activation-a",
        1,
    );
    observe_live_bridge_lineage(&mut authority, CHANNEL, INTERACTION_A, PROVIDER_TURN_A);
    admit_live_bridge_on_channel(
        &mut authority,
        CHANNEL,
        INTERACTION_A,
        operation_a.clone(),
        PROVIDER_TURN_A,
        SHARED_DELEGATION_REF,
        SHARED_CALL_REF,
        "request-a",
    )
    .expect("channel A accepts its provider-local refs");

    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
        },
    )
    .expect("channel A is revoked before replacement");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL_B.to_string(),
            llm_identity: identity(),
            member_turn_reasoning: None,
        },
    )
    .expect("channel B becomes the current fenced channel");
    activate_experimental_channel(
        &mut authority,
        CHANNEL_B,
        "pending-b",
        "owner-b",
        "readiness-b",
        "activation-b",
        1,
    );
    observe_live_bridge_lineage(&mut authority, CHANNEL_B, INTERACTION_B, PROVIDER_TURN_B);
    admit_live_bridge_on_channel(
        &mut authority,
        CHANNEL_B,
        INTERACTION_B,
        operation_b.clone(),
        PROVIDER_TURN_B,
        SHARED_DELEGATION_REF,
        SHARED_CALL_REF,
        "request-b",
    )
    .expect("channel B may reuse opaque provider-local refs from revoked channel A");

    assert_eq!(
        authority
            .state()
            .live_bridge_operation_by_channel
            .get(CHANNEL_B),
        Some(&operation_b),
        "current bridge custody is keyed by the fenced channel"
    );
    assert_eq!(
        authority
            .state()
            .live_bridge_provider_delegation_by_operation
            .get(&operation_b)
            .map(String::as_str),
        Some(SHARED_DELEGATION_REF)
    );
    assert_eq!(
        authority
            .state()
            .live_bridge_provider_call_by_operation
            .get(&operation_b)
            .map(String::as_str),
        Some(SHARED_CALL_REF)
    );

    assert!(
        admit_live_bridge_on_channel(
            &mut authority,
            CHANNEL,
            INTERACTION_A,
            operation_a,
            PROVIDER_TURN_A,
            SHARED_DELEGATION_REF,
            SHARED_CALL_REF,
            "request-a",
        )
        .is_err(),
        "a stale channel A callback is rejected after channel B takes custody"
    );
    assert_eq!(
        authority
            .state()
            .live_bridge_operation_by_channel
            .get(CHANNEL_B),
        Some(&operation_b),
        "stale channel A input cannot alter channel B custody"
    );
}

#[test]
fn live_bridge_effect_outcomes_are_terminal_exact_and_cancellation_stable() {
    let mut authority = opened_authority();
    prepare_live_bridge_lineage(&mut authority);
    admit_live_bridge(&mut authority);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ConfirmLiveBridgeFinalInput {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("final input unlocks consequential effect classes");

    for authority_id in [
        "effect-committed",
        "effect-failed",
        "effect-unknown",
        "effect-cancelled-in-flight",
    ] {
        issue_and_consume_live_bridge_effect(
            &mut authority,
            authority_id,
            mm::LiveBridgeEffectKind::ToolDispatch,
        );
        assert!(
            authority
                .state()
                .live_bridge_in_flight_effect_authorities
                .contains(authority_id),
            "every consumed authority is explicitly in flight"
        );
    }

    let committed = apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveBridgeEffectOutcome {
            channel_id: CHANNEL.to_string(),
            operation_id: bridge_operation_id(),
            authority_id: "effect-committed".to_string(),
            kind: mm::LiveBridgeEffectKind::ToolDispatch,
            outcome: mm::LiveBridgeEffectOutcome::Committed,
        },
    )
    .expect("successful dispatch records committed exactly once");
    assert!(committed.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveBridgeEffectOutcomeRecorded {
            outcome: mm::LiveBridgeEffectOutcome::Committed,
            replay: false,
            ..
        }
    )));
    let replay = apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveBridgeEffectOutcome {
            channel_id: CHANNEL.to_string(),
            operation_id: bridge_operation_id(),
            authority_id: "effect-committed".to_string(),
            kind: mm::LiveBridgeEffectKind::ToolDispatch,
            outcome: mm::LiveBridgeEffectOutcome::Committed,
        },
    )
    .expect("exact same-outcome replay is idempotent");
    assert!(replay.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveBridgeEffectOutcomeRecorded {
            outcome: mm::LiveBridgeEffectOutcome::Committed,
            replay: true,
            ..
        }
    )));
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::RecordLiveBridgeEffectOutcome {
                channel_id: CHANNEL.to_string(),
                operation_id: bridge_operation_id(),
                authority_id: "effect-committed".to_string(),
                kind: mm::LiveBridgeEffectKind::ToolDispatch,
                outcome: mm::LiveBridgeEffectOutcome::Failed,
            },
        )
        .is_err(),
        "a terminal outcome cannot be relabeled"
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveBridgeEffectOutcome {
            channel_id: CHANNEL.to_string(),
            operation_id: bridge_operation_id(),
            authority_id: "effect-failed".to_string(),
            kind: mm::LiveBridgeEffectKind::ToolDispatch,
            outcome: mm::LiveBridgeEffectOutcome::Failed,
        },
    )
    .expect("definite dispatch failure is terminally recorded");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveBridgeEffectOutcome {
            channel_id: CHANNEL.to_string(),
            operation_id: bridge_operation_id(),
            authority_id: "effect-unknown".to_string(),
            kind: mm::LiveBridgeEffectKind::ToolDispatch,
            outcome: mm::LiveBridgeEffectOutcome::Unknown,
        },
    )
    .expect("dropped or unprovable dispatch records terminal unknown");

    apply(
        &mut authority,
        mm::MeerkatMachineInput::CancelLiveBridgeOperation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            reason: mm::LiveBridgeCancellationReason::BargeIn,
        },
    )
    .expect("operation cancellation is independent of effect settlement");
    assert_eq!(
        authority
            .state()
            .live_bridge_effect_outcome_by_authority
            .get("effect-committed"),
        Some(&mm::LiveBridgeEffectOutcome::Committed),
        "cancellation does not rewrite a recorded outcome"
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveBridgeEffectOutcome {
            channel_id: CHANNEL.to_string(),
            operation_id: bridge_operation_id(),
            authority_id: "effect-cancelled-in-flight".to_string(),
            kind: mm::LiveBridgeEffectKind::ToolDispatch,
            outcome: mm::LiveBridgeEffectOutcome::Unknown,
        },
    )
    .expect("an effect already dispatched before cancellation still settles exactly");
}

#[test]
fn live_bridge_is_prefinal_fail_closed_and_submission_recovery_never_resends() {
    let mut authority = opened_authority();
    prepare_live_bridge_lineage(&mut authority);

    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AdmitLiveBridgeOperation {
                session_id: SESSION.to_string(),
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: INTERACTION.to_string(),
                operation_id: bridge_operation_id(),
                provider_turn_ref: PROVIDER_TURN.to_string(),
                provider_delegation_ref: "opaque-delegation".to_string(),
                provider_call_ref: "opaque-call".to_string(),
                agent_identity: mm::AgentIdentity("durable-agent".to_string()),
                canonical_context_revision: "canonical-revision".to_string(),
                request_digest: "request-digest-without-text-equivalence".to_string(),
                original_work: "test-original-work".to_string(),
                structural_lineage_proven: false,
            },
        )
        .is_err(),
        "caller assertion cannot substitute for structural lineage"
    );
    admit_live_bridge(&mut authority);
    assert_eq!(
        authority
            .state()
            .live_bridge_agent_identity_by_operation
            .get(&bridge_operation_id()),
        Some(&mm::AgentIdentity("durable-agent".to_string()))
    );
    assert_eq!(
        authority
            .state()
            .live_bridge_context_revision_by_operation
            .get(&bridge_operation_id())
            .map(String::as_str),
        Some("canonical-revision")
    );

    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveBridgeEffect {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: INTERACTION.to_string(),
                operation_id: bridge_operation_id(),
                authority_id: "prefinal-tool".to_string(),
                kind: mm::LiveBridgeEffectKind::ToolDispatch,
            },
        )
        .is_err(),
        "pre-final inference denies consequential effects"
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveBridgeEffect {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            authority_id: "prefinal-model".to_string(),
            kind: mm::LiveBridgeEffectKind::ModelComputation,
        },
    )
    .expect("one restricted model computation is allowed pre-final");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ConsumeLiveBridgeEffectAuthority {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: bridge_operation_id(),
            authority_id: "prefinal-model".to_string(),
            kind: mm::LiveBridgeEffectKind::ModelComputation,
        },
    )
    .expect("effect authority is consumed exactly once");
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::ConsumeLiveBridgeEffectAuthority {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                operation_id: bridge_operation_id(),
                authority_id: "prefinal-model".to_string(),
                kind: mm::LiveBridgeEffectKind::ModelComputation,
            },
        )
        .is_err(),
        "consumed effect authority cannot be replayed"
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::ConfirmLiveBridgeFinalInput {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("canonical evidence authorizes final input structurally");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveBridgeEffect {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            authority_id: "final-tool".to_string(),
            kind: mm::LiveBridgeEffectKind::ToolDispatch,
        },
    )
    .expect("final-input authority unlocks consequential effect selection");

    let start = apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveBridgeExecutionStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            request_digest: "request-digest-without-text-equivalence".to_string(),
        },
    )
    .expect("generated authority marks exact durable execution start");
    assert!(start.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveBridgeExecutionStartAuthorized {
            phase: mm::LiveBridgeOperationPhase::ExecutionRunning,
            ..
        }
    )));

    issue_and_consume_live_bridge_effect(
        &mut authority,
        "running-tool",
        mm::LiveBridgeEffectKind::ToolDispatch,
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveBridgeEffectOutcome {
            channel_id: CHANNEL.to_string(),
            operation_id: bridge_operation_id(),
            authority_id: "running-tool".to_string(),
            kind: mm::LiveBridgeEffectKind::ToolDispatch,
            outcome: mm::LiveBridgeEffectOutcome::Committed,
        },
    )
    .expect("a tool dispatched during execution records its physical outcome");

    let terminal = apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveBridgeExecutionTerminal {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            terminal: mm::MeerkatExecutionTerminal::Completed,
            result_digest: Some("result-digest".to_string()),
        },
    )
    .expect("Meerkat execution terminal settles independently");
    assert!(terminal.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveBridgeExecutionTerminalRecorded { replay: false, .. }
    )));
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveBridgeEffect {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: INTERACTION.to_string(),
                operation_id: bridge_operation_id(),
                authority_id: "late-tool".to_string(),
                kind: mm::LiveBridgeEffectKind::ToolDispatch,
            },
        )
        .is_err(),
        "execution terminal closes new effect authority"
    );
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::ConsumeLiveBridgeEffectAuthority {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                operation_id: bridge_operation_id(),
                authority_id: "final-tool".to_string(),
                kind: mm::LiveBridgeEffectKind::ToolDispatch,
            },
        )
        .is_err(),
        "execution terminal fences authority issued before execution started"
    );
    let terminal_replay = apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveBridgeExecutionTerminal {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            terminal: mm::MeerkatExecutionTerminal::Completed,
            result_digest: Some("result-digest".to_string()),
        },
    )
    .expect("exact terminal replay reconciles without mutation");
    assert!(terminal_replay.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveBridgeExecutionTerminalRecorded { replay: true, .. }
    )));
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::RecordLiveBridgeExecutionTerminal {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: INTERACTION.to_string(),
                operation_id: bridge_operation_id(),
                terminal: mm::MeerkatExecutionTerminal::Completed,
                result_digest: Some("different-result-digest".to_string()),
            },
        )
        .is_err(),
        "terminal replay with a different digest is rejected"
    );
    assert!(
        !authority
            .state()
            .live_bridge_submission_state_by_operation
            .contains_key(&bridge_operation_id()),
        "execution terminal does not pretend provider output settled"
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveBridgeSubmission {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            provider_call_ref: "opaque-call".to_string(),
            output_kind: mm::LiveBridgeOutputKind::Success,
            output_digest: "result-digest".to_string(),
        },
    )
    .expect("exact terminal result authorizes one provider submission");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ClaimLiveBridgeSubmissionAttempt {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: bridge_operation_id(),
            provider_call_ref: "opaque-call".to_string(),
            output_digest: "result-digest".to_string(),
        },
    )
    .expect("durable send claim commits before transport IO");
    let recovered = apply(
        &mut authority,
        mm::MeerkatMachineInput::RecoverLiveBridgeSubmission {
            operation_id: bridge_operation_id(),
        },
    )
    .expect("claimed submission recovers as ambiguous");
    assert!(recovered.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveBridgeSubmissionRecoveredAmbiguous {
            state: mm::LiveBridgeSubmissionState::SubmissionAmbiguous,
            retry_allowed: false,
            ..
        }
    )));
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::ClaimLiveBridgeSubmissionAttempt {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                operation_id: bridge_operation_id(),
                provider_call_ref: "opaque-call".to_string(),
                output_digest: "result-digest".to_string(),
            },
        )
        .is_err(),
        "recovery never reissues transport authority"
    );
}

#[test]
fn revoked_running_bridge_reconciles_physical_terminal_without_submission_authority() {
    let mut authority = opened_authority();
    prepare_live_bridge_lineage(&mut authority);
    admit_live_bridge(&mut authority);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ConfirmLiveBridgeFinalInput {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            provider_turn_ref: PROVIDER_TURN.to_string(),
        },
    )
    .expect("confirm exact final input");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveBridgeExecutionStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            request_digest: "request-digest-without-text-equivalence".to_string(),
        },
    )
    .expect("cross exact durable execution start boundary");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveOpenAdmission {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
        },
    )
    .expect("revoke provider channel while physical execution remains running");
    assert_eq!(
        authority
            .state()
            .live_bridge_phase_by_operation
            .get(&bridge_operation_id()),
        Some(&mm::LiveBridgeOperationPhase::ExecutionRunning)
    );
    assert_eq!(
        authority
            .state()
            .live_bridge_cancellation_reason_by_operation
            .get(&bridge_operation_id()),
        Some(&mm::LiveBridgeCancellationReason::ChannelClose)
    );
    assert!(
        !authority
            .state()
            .live_bridge_execution_terminal_by_operation
            .contains_key(&bridge_operation_id()),
        "source cancellation must not fabricate a physical executor terminal"
    );

    let recovered = apply(
        &mut authority,
        mm::MeerkatMachineInput::ReconcileRevokedLiveBridgeExecutionTerminal {
            channel_id: CHANNEL.to_string(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            request_digest: "request-digest-without-text-equivalence".to_string(),
            terminal: mm::MeerkatExecutionTerminal::Completed,
            result_digest: Some("recovered-result-digest".to_string()),
        },
    )
    .expect("reconcile exact late physical terminal");
    assert!(recovered.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveBridgeExecutionTerminalRecorded { replay: false, .. }
    )));
    let replay = apply(
        &mut authority,
        mm::MeerkatMachineInput::ReconcileRevokedLiveBridgeExecutionTerminal {
            channel_id: CHANNEL.to_string(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            request_digest: "request-digest-without-text-equivalence".to_string(),
            terminal: mm::MeerkatExecutionTerminal::Completed,
            result_digest: Some("recovered-result-digest".to_string()),
        },
    )
    .expect("exact late terminal replay is idempotent");
    assert!(replay.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveBridgeExecutionTerminalRecorded { replay: true, .. }
    )));
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveBridgeSubmission {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: INTERACTION.to_string(),
                operation_id: bridge_operation_id(),
                provider_call_ref: "opaque-call".to_string(),
                output_kind: mm::LiveBridgeOutputKind::Success,
                output_digest: "recovered-result-digest".to_string(),
            },
        )
        .is_err(),
        "late terminal reconciliation cannot mint provider submission authority"
    );
}

#[test]
fn bridge_cancellation_and_owner_revocation_never_retire_the_durable_member() {
    let mut authority = opened_authority();
    prepare_live_bridge_lineage(&mut authority);
    admit_live_bridge(&mut authority);

    apply(
        &mut authority,
        mm::MeerkatMachineInput::CancelLiveBridgeOperation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: INTERACTION.to_string(),
            operation_id: bridge_operation_id(),
            reason: mm::LiveBridgeCancellationReason::BargeIn,
        },
    )
    .expect("bridge cancellation addresses only the exact operation");
    assert_eq!(
        authority.state().lifecycle_phase,
        mm::MeerkatPhase::Idle,
        "bridge cancellation cannot retire the durable member runtime"
    );
    assert_eq!(
        authority
            .state()
            .live_channel_identity_by_channel
            .get(CHANNEL),
        Some(&identity())
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::RevokeLivePlaybackOwner {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            owner_id: "playback-owner".to_string(),
            readiness_id: "playback-readiness".to_string(),
        },
    )
    .expect("owner loss revokes channel authority");
    assert_eq!(
        authority
            .state()
            .live_experimental_pending_receipt_by_channel
            .get(CHANNEL)
            .map(String::as_str),
        Some("pending-receipt"),
        "opaque pending custody survives revocation for stateless status"
    );
    assert_eq!(authority.state().lifecycle_phase, mm::MeerkatPhase::Idle);

    apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveCloseClosed {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            close_observation_sequence: 1,
        },
    )
    .expect("closed status settles channel custody without member retirement");
    assert_eq!(
        authority
            .state()
            .live_experimental_pending_receipt_by_channel
            .get(CHANNEL)
            .map(String::as_str),
        Some("pending-receipt"),
        "opaque pending custody survives close for stateless status"
    );
    assert_eq!(
        authority
            .state()
            .live_activation_receipt_by_channel
            .get(CHANNEL)
            .map(String::as_str),
        Some("activation-receipt"),
        "inactive activation custody survives close for stateless status"
    );
    let replay = apply(
        &mut authority,
        mm::MeerkatMachineInput::RevokeLiveChannelCloseCustody {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            pending_receipt: None,
            activation_receipt: Some("activation-receipt".to_string()),
        },
    )
    .expect("lost close response replays from exact closed tombstone");
    assert!(replay.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveChannelCloseCustodyRevoked {
            already_closed: true,
            ..
        }
    )));
    assert_eq!(
        replay.effects().len(),
        1,
        "closed replay mints no new provider effect"
    );
    assert_eq!(authority.state().lifecycle_phase, mm::MeerkatPhase::Idle);
}

#[test]
fn close_custody_accepts_pending_or_activation_receipt_without_owner_echo() {
    let mut pending = opened_authority();
    apply(
        &mut pending,
        mm::MeerkatMachineInput::ResolveLiveExecutionModeAdmission {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            profile_id: "test-function-bridge".to_string(),
            requested_mode: mm::LiveExecutionMode::FunctionBridge,
            function_bridge_available: true,
            client_context_available: false,
        },
    )
    .expect("mode resolves before pending close");
    apply(
        &mut pending,
        mm::MeerkatMachineInput::StageExperimentalLiveExecution {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            canonical_seed_cursor: 0,
            pending_receipt: "pending-receipt".to_string(),
        },
    )
    .expect("pending close can occur before owner registration");
    apply(
        &mut pending,
        mm::MeerkatMachineInput::RevokeLiveChannelCloseCustody {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            pending_receipt: Some("pending-receipt".to_string()),
            activation_receipt: None,
        },
    )
    .expect("exact pending receipt revokes close custody without owner echo");
    assert_eq!(
        pending.state().live_execution_phase_by_channel.get(CHANNEL),
        Some(&mm::LiveExecutionChannelPhase::Revoked)
    );
    assert_eq!(
        pending
            .state()
            .live_experimental_pending_receipt_by_channel
            .get(CHANNEL)
            .map(String::as_str),
        Some("pending-receipt")
    );

    let mut active = opened_authority();
    prepare_live_bridge_lineage(&mut active);
    admit_live_bridge(&mut active);
    apply(
        &mut active,
        mm::MeerkatMachineInput::RevokeLiveChannelCloseCustody {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            pending_receipt: None,
            activation_receipt: Some("activation-receipt".to_string()),
        },
    )
    .expect("exact activation receipt revokes active close custody");
    assert!(
        !active
            .state()
            .live_playback_owner_by_channel
            .contains_key(CHANNEL)
    );
    assert!(
        !active
            .state()
            .live_playback_readiness_by_channel
            .contains_key(CHANNEL)
    );
    assert_eq!(
        active
            .state()
            .live_activation_receipt_by_channel
            .get(CHANNEL)
            .map(String::as_str),
        Some("activation-receipt"),
        "inactive activation tombstone remains valid for close and status"
    );
    assert_eq!(
        active
            .state()
            .live_bridge_execution_terminal_by_operation
            .get(&bridge_operation_id()),
        Some(&mm::MeerkatExecutionTerminal::Cancelled)
    );
    assert_eq!(
        active
            .state()
            .live_bridge_cancellation_reason_by_operation
            .get(&bridge_operation_id()),
        Some(&mm::LiveBridgeCancellationReason::ChannelClose)
    );
    assert_eq!(active.state().lifecycle_phase, mm::MeerkatPhase::Idle);
    assert_eq!(
        active.state().live_channel_identity_by_channel.get(CHANNEL),
        Some(&identity()),
        "channel close custody never retires the durable member"
    );
}

// ---------------------------------------------------------------------------
// Parallel live delegation: several items per channel, a generated worker
// cap, blocked-worker requeue, queued cancellation, and templated narration.
// ---------------------------------------------------------------------------

fn channel_operation(index: usize) -> mm::OperationId {
    mm::OperationId(format!("operation-live-parallel-{index}"))
}

fn channel_interaction(index: usize) -> String {
    format!("interaction-live-parallel-{index}")
}

fn channel_provider_turn(index: usize) -> String {
    format!("opaque-provider-turn-parallel-{index}")
}

fn channel_worker(index: usize) -> String {
    format!("live-worker-parallel-{index}")
}

/// Admit the `index`th delegation on the shared channel: provider user turn,
/// delegation join, turn completion, and canonical transcript confirmation.
fn admit_parallel_delegation(authority: &mut mm::MeerkatMachineAuthority, index: usize) {
    admit_parallel_delegation_with_turn(authority, index, true);
}

/// Like [`admit_parallel_delegation`] but optionally leaves the provider
/// user turn open (the interaction stays active) for abandonment tests.
fn admit_parallel_delegation_with_turn(
    authority: &mut mm::MeerkatMachineAuthority,
    index: usize,
    complete_turn: bool,
) {
    apply(
        authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(index),
            provider_turn_ref: channel_provider_turn(index),
        },
    )
    .expect("provider user turn starts while earlier delegations keep running");
    apply(
        authority,
        mm::MeerkatMachineInput::AdmitLiveDelegation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(index),
            operation_id: channel_operation(index),
            provider_turn_correlation: channel_provider_turn(index),
            delegation_identity_present: true,
            actionable_input_present: true,
            exact_join: true,
        },
    )
    .expect("a further delegation is admitted on a channel with pending work");
    if complete_turn {
        apply(
            authority,
            mm::MeerkatMachineInput::CompleteLiveInteraction {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                provider_turn_ref: channel_provider_turn(index),
            },
        )
        .expect("provider user turn completes");
    }
    apply(
        authority,
        mm::MeerkatMachineInput::ReconcileLiveDelegationTranscript {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(index),
            operation_id: channel_operation(index),
            provider_turn_correlation: channel_provider_turn(index),
            final_transcript_committed: true,
            normalized_digest_matches: true,
        },
    )
    .expect("canonical transcript confirms the queued delegation");
}

fn authorize_parallel_worker(
    authority: &mut mm::MeerkatMachineAuthority,
    index: usize,
    worker: &str,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(index),
            operation_id: channel_operation(index),
            provider_turn_correlation: channel_provider_turn(index),
            worker_identity: worker.to_string(),
            worker_ownership: mm::LiveDelegationWorkerOwnership::OwnedMember,
        },
    )
}

fn start_parallel_worker(authority: &mut mm::MeerkatMachineAuthority, index: usize) {
    authorize_parallel_worker(authority, index, &channel_worker(index))
        .expect("worker slot is available");
    apply(
        authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(index),
            operation_id: channel_operation(index),
            worker_identity: channel_worker(index),
            started: true,
        },
    )
    .expect("worker start resolves");
}

fn record_parallel_terminal(
    authority: &mut mm::MeerkatMachineAuthority,
    index: usize,
    worker: &str,
    terminal: mm::LiveDelegationWorkerTerminalKind,
) -> mm::MeerkatMachineTransition {
    apply(
        authority,
        mm::MeerkatMachineInput::RecordLiveDelegationWorkerTerminal {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(index),
            operation_id: channel_operation(index),
            worker_identity: worker.to_string(),
            terminal,
        },
    )
    .expect("worker terminal is recorded")
}

fn retire_parallel_worker(authority: &mut mm::MeerkatMachineAuthority, index: usize, worker: &str) {
    apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(index),
            operation_id: channel_operation(index),
            worker_identity: worker.to_string(),
        },
    )
    .expect("terminal worker retirement is authorized");
    apply(
        authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerRetirement {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(index),
            operation_id: channel_operation(index),
            worker_identity: worker.to_string(),
            retired: true,
        },
    )
    .expect("worker is retired");
}

fn narrate(
    authority: &mut mm::MeerkatMachineAuthority,
    index: usize,
    kind: mm::LiveDelegationNarrationKind,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationNarration {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(index),
            operation_id: channel_operation(index),
            provider_turn_correlation: channel_provider_turn(index),
            kind,
        },
    )
}

fn steer(
    authority: &mut mm::MeerkatMachineAuthority,
    index: usize,
    continuation_id: &str,
    continuation_digest: &str,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    apply(
        authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationSteer {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(index),
            operation_id: channel_operation(index),
            provider_turn_correlation: channel_provider_turn(index),
            continuation_id: continuation_id.to_string(),
            continuation_digest: continuation_digest.to_string(),
        },
    )
}

fn schedule_state(
    authority: &mm::MeerkatMachineAuthority,
    index: usize,
) -> Option<mm::LiveDelegationScheduleState> {
    authority
        .state()
        .live_delegation_schedule_state_by_operation
        .get(&channel_operation(index))
        .copied()
}

fn active_worker_count(authority: &mm::MeerkatMachineAuthority) -> u64 {
    authority
        .state()
        .live_delegation_active_worker_count_by_channel
        .get(CHANNEL)
        .copied()
        .unwrap_or(0)
}

#[test]
fn generated_initial_state_carries_the_runtime_worker_cap() {
    assert_eq!(
        meerkat_machine_kernels::generated::meerkat::initial_state()
            .live_delegation_channel_worker_cap,
        meerkat_runtime::live_execution::LIVE_DELEGATION_CHANNEL_WORKER_CAP
    );
    assert_eq!(
        meerkat_runtime::live_execution::LIVE_DELEGATION_CHANNEL_WORKER_CAP,
        4
    );
}

#[test]
fn several_delegations_coexist_per_channel_and_arrival_cancels_nothing() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    for index in 1..=3 {
        admit_parallel_delegation(&mut authority, index);
        assert_eq!(
            schedule_state(&authority, index),
            Some(mm::LiveDelegationScheduleState::Created)
        );
    }
    start_parallel_worker(&mut authority, 1);
    admit_parallel_delegation(&mut authority, 4);
    assert_eq!(
        schedule_state(&authority, 1),
        Some(mm::LiveDelegationScheduleState::Running),
        "a later arrival leaves the running worker untouched"
    );
    assert!(
        authority
            .state()
            .live_delegation_cancellation_reason_by_operation
            .is_empty()
    );
    let state = authority.state();
    assert_eq!(
        state.live_delegation_operation_by_interaction.len(),
        4,
        "every interaction owns exactly one delegation"
    );
    assert!(
        state
            .live_delegation_channel_by_operation
            .values()
            .all(|channel| channel == CHANNEL)
    );
}

#[test]
fn worker_cap_bounds_concurrent_workers_and_a_terminal_frees_the_slot() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    for index in 1..=5 {
        admit_parallel_delegation(&mut authority, index);
    }
    for index in 1..=4 {
        start_parallel_worker(&mut authority, index);
    }
    assert_eq!(active_worker_count(&authority), 4);
    assert!(
        authorize_parallel_worker(&mut authority, 5, &channel_worker(5)).is_err(),
        "the fifth worker exceeds the generated per-channel cap"
    );
    assert_eq!(
        schedule_state(&authority, 5),
        Some(mm::LiveDelegationScheduleState::Created)
    );

    let terminal = record_parallel_terminal(
        &mut authority,
        2,
        &channel_worker(2),
        mm::LiveDelegationWorkerTerminalKind::Completed,
    );
    assert!(terminal.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationWorkerTerminalRecorded {
            result_eligible: true,
            late: false,
            ..
        }
    )));
    assert_eq!(active_worker_count(&authority), 3);
    assert_eq!(
        schedule_state(&authority, 2),
        Some(mm::LiveDelegationScheduleState::Completed)
    );
    start_parallel_worker(&mut authority, 5);
    assert_eq!(active_worker_count(&authority), 4);
    assert_eq!(
        schedule_state(&authority, 5),
        Some(mm::LiveDelegationScheduleState::Running)
    );

    // A failed start releases its slot without any terminal.
    admit_parallel_delegation(&mut authority, 6);
    record_parallel_terminal(
        &mut authority,
        1,
        &channel_worker(1),
        mm::LiveDelegationWorkerTerminalKind::Failed,
    );
    authorize_parallel_worker(&mut authority, 6, &channel_worker(6))
        .expect("slot freed by failure");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(6),
            operation_id: channel_operation(6),
            worker_identity: channel_worker(6),
            started: false,
        },
    )
    .expect("failed start resolves");
    assert_eq!(
        schedule_state(&authority, 6),
        Some(mm::LiveDelegationScheduleState::Failed)
    );
    assert_eq!(active_worker_count(&authority), 3);
}

#[test]
fn blocked_worker_is_never_result_eligible_and_requeues_only_after_retirement() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    admit_parallel_delegation(&mut authority, 1);
    start_parallel_worker(&mut authority, 1);
    let terminal = record_parallel_terminal(
        &mut authority,
        1,
        &channel_worker(1),
        mm::LiveDelegationWorkerTerminalKind::Blocked,
    );
    assert!(terminal.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationWorkerTerminalRecorded {
            terminal: mm::LiveDelegationWorkerTerminalKind::Blocked,
            result_eligible: false,
            ..
        }
    )));
    assert_eq!(
        schedule_state(&authority, 1),
        Some(mm::LiveDelegationScheduleState::Blocked)
    );
    assert_eq!(active_worker_count(&authority), 0);
    let requeue = |authority: &mut mm::MeerkatMachineAuthority| {
        apply(
            authority,
            mm::MeerkatMachineInput::RequeueLiveDelegation {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: channel_interaction(1),
                operation_id: channel_operation(1),
            },
        )
    };
    assert!(
        requeue(&mut authority).is_err(),
        "requeue waits for the blocked worker's physical retirement"
    );
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: channel_interaction(1),
                operation_id: channel_operation(1),
                provider_turn_correlation: channel_provider_turn(1),
            },
        )
        .is_err(),
        "a blocked worker has no result to release"
    );
    retire_parallel_worker(&mut authority, 1, &channel_worker(1));
    let requeued = requeue(&mut authority).expect("retired blocked worker requeues");
    assert!(requeued.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationRequeued { operation_id, .. }
            if operation_id == &channel_operation(1)
    )));
    assert_eq!(
        schedule_state(&authority, 1),
        Some(mm::LiveDelegationScheduleState::Created)
    );
    assert!(
        !authority
            .state()
            .live_delegation_worker_identity_by_operation
            .contains_key(&channel_operation(1))
    );
    assert!(
        requeue(&mut authority).is_err(),
        "requeue is not repeatable"
    );

    // The same exact operation binds a fresh worker and completes normally.
    authorize_parallel_worker(&mut authority, 1, "live-worker-parallel-1-second")
        .expect("fresh worker binds to the requeued operation");
    assert_eq!(
        authority
            .state()
            .live_delegation_worker_identity_by_operation
            .get(&channel_operation(1))
            .map(String::as_str),
        Some("live-worker-parallel-1-second")
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(1),
            operation_id: channel_operation(1),
            worker_identity: "live-worker-parallel-1-second".to_string(),
            started: true,
        },
    )
    .expect("second worker runs");
    assert_eq!(active_worker_count(&authority), 1);
    let terminal = record_parallel_terminal(
        &mut authority,
        1,
        "live-worker-parallel-1-second",
        mm::LiveDelegationWorkerTerminalKind::Completed,
    );
    assert!(terminal.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationWorkerTerminalRecorded {
            result_eligible: true,
            ..
        }
    )));
    assert_eq!(
        schedule_state(&authority, 1),
        Some(mm::LiveDelegationScheduleState::Completed)
    );
}

#[test]
fn queued_cancellation_refuses_running_workers_and_closes_the_item_for_scheduling() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    admit_parallel_delegation(&mut authority, 1);
    admit_parallel_delegation(&mut authority, 2);
    start_parallel_worker(&mut authority, 1);
    let cancel = |authority: &mut mm::MeerkatMachineAuthority, index: usize| {
        apply(
            authority,
            mm::MeerkatMachineInput::CancelQueuedLiveDelegation {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: channel_interaction(index),
                operation_id: channel_operation(index),
            },
        )
    };
    assert!(
        cancel(&mut authority, 1).is_err(),
        "a running worker is never cancelled here"
    );
    let cancelled = cancel(&mut authority, 2).expect("queued item cancels");
    assert!(cancelled.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationQueuedCancelled { operation_id, .. }
            if operation_id == &channel_operation(2)
    )));
    assert_eq!(
        schedule_state(&authority, 2),
        Some(mm::LiveDelegationScheduleState::Cancelled)
    );
    assert!(
        authorize_parallel_worker(&mut authority, 2, &channel_worker(2)).is_err(),
        "a cancelled item never binds a worker"
    );
    assert!(
        cancel(&mut authority, 2).is_err(),
        "cancellation is not repeatable"
    );
    assert_eq!(
        schedule_state(&authority, 1),
        Some(mm::LiveDelegationScheduleState::Running)
    );
}

#[test]
fn failed_narration_is_released_once_for_failed_or_cancelled_items_only() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    admit_parallel_delegation(&mut authority, 1);
    admit_parallel_delegation(&mut authority, 2);
    assert!(
        narrate(&mut authority, 1, mm::LiveDelegationNarrationKind::Failed).is_err(),
        "a queued item is never narrated as failed"
    );
    // A queued item the shell retires (unstartable) is cancelled, then spoken.
    apply(
        &mut authority,
        mm::MeerkatMachineInput::CancelQueuedLiveDelegation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(1),
            operation_id: channel_operation(1),
        },
    )
    .expect("queued item cancels");
    let failed = narrate(&mut authority, 1, mm::LiveDelegationNarrationKind::Failed)
        .expect("a cancelled queued item narrates as failed");
    assert!(failed.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationNarrationAuthorized {
            kind: mm::LiveDelegationNarrationKind::Failed,
            operation_id,
            ..
        } if operation_id == &channel_operation(1)
    )));
    assert!(
        narrate(&mut authority, 1, mm::LiveDelegationNarrationKind::Failed).is_err(),
        "the failure is spoken once"
    );
    // A worker whose turn ends Failed is spoken as failed, never as completed.
    start_parallel_worker(&mut authority, 2);
    assert!(
        narrate(&mut authority, 2, mm::LiveDelegationNarrationKind::Failed).is_err(),
        "a running item is never narrated as failed"
    );
    record_parallel_terminal(
        &mut authority,
        2,
        &channel_worker(2),
        mm::LiveDelegationWorkerTerminalKind::Failed,
    );
    assert_eq!(
        schedule_state(&authority, 2),
        Some(mm::LiveDelegationScheduleState::Failed)
    );
    assert!(
        narrate(
            &mut authority,
            2,
            mm::LiveDelegationNarrationKind::Completed
        )
        .is_err(),
        "a failed worker is never narrated as finished"
    );
    narrate(&mut authority, 2, mm::LiveDelegationNarrationKind::Failed)
        .expect("failed worker narrates as failed");
    assert_eq!(active_worker_count(&authority), 0);
}

fn reconcile_steer(
    authority: &mut mm::MeerkatMachineAuthority,
    index: usize,
    continuation_id: &str,
    committed: bool,
    digest_matches: bool,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    apply(
        authority,
        mm::MeerkatMachineInput::ReconcileLiveDelegationSteer {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: channel_operation(index),
            continuation_id: continuation_id.to_string(),
            continuation_committed: committed,
            committed_digest_matches: digest_matches,
        },
    )
}

fn steer_reconciliation(
    authority: &mm::MeerkatMachineAuthority,
    continuation_id: &str,
) -> Option<mm::LiveDelegationReconciliation> {
    authority
        .state()
        .live_delegation_steer_reconciliation_by_continuation
        .get(continuation_id)
        .copied()
}

/// A continuation of the user's utterance reaches the delegation's worker
/// only while the worker accepts input, each continuation at most once, and
/// provisionally: its canonical row commits later (after an existing member's
/// turn ends) and is reconciled then.
#[test]
fn a_continuation_steers_a_worker_that_accepts_input_once() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    admit_parallel_delegation(&mut authority, 1);
    assert!(
        steer(&mut authority, 1, "continuation-a", "digest-a").is_err(),
        "a queued delegation has no worker to steer"
    );
    authorize_parallel_worker(&mut authority, 1, &channel_worker(1)).expect("worker start");
    assert!(
        steer(&mut authority, 1, "", "digest-a").is_err(),
        "a continuation needs an identity"
    );
    assert!(
        steer(&mut authority, 1, "continuation-a", "").is_err(),
        "a continuation needs its transcript digest"
    );
    let authorized = steer(&mut authority, 1, "continuation-a", "digest-a")
        .expect("a start-authorized worker accepts the continuation");
    assert!(authorized.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationSteerAuthorized {
            operation_id,
            continuation_id,
            ..
        } if operation_id == &channel_operation(1) && continuation_id == "continuation-a"
    )));
    assert_eq!(
        steer_reconciliation(&authority, "continuation-a"),
        Some(mm::LiveDelegationReconciliation::Provisional)
    );
    assert!(
        steer(&mut authority, 1, "continuation-a", "digest-a").is_err(),
        "each continuation steers once"
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(1),
            operation_id: channel_operation(1),
            worker_identity: channel_worker(1),
            started: true,
        },
    )
    .expect("worker start resolves");
    steer(&mut authority, 1, "continuation-b", "digest-b").expect("a running worker accepts input");
    steer(&mut authority, 1, "continuation-c", "digest-c").expect("a running worker accepts input");
    record_parallel_terminal(
        &mut authority,
        1,
        &channel_worker(1),
        mm::LiveDelegationWorkerTerminalKind::Completed,
    );
    assert!(
        steer(&mut authority, 1, "continuation-d", "digest-d").is_err(),
        "a terminal worker takes no more input"
    );

    // The runtime's boundary delivery resolves exactly once per steer.
    let delivery = |authority: &mut mm::MeerkatMachineAuthority, id: &str, delivered: bool| {
        apply(
            authority,
            mm::MeerkatMachineInput::ResolveLiveDelegationSteerDelivery {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                operation_id: channel_operation(1),
                continuation_id: id.to_string(),
                delivered,
            },
        )
    };
    let resolved = delivery(&mut authority, "continuation-a", true).expect("delivered");
    assert!(resolved.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationSteerDeliveryResolved {
            delivered: true,
            ..
        }
    )));
    assert!(
        delivery(&mut authority, "continuation-a", false).is_err(),
        "one delivery outcome per steer"
    );
    delivery(&mut authority, "continuation-b", false).expect("not delivered");
    assert!(
        delivery(&mut authority, "continuation-unknown", true).is_err(),
        "only an authorized steer has a delivery"
    );

    // Each provisional steer is reconciled exactly once, after the worker's
    // turn ended and its canonical row committed (or did not).
    let confirmed = reconcile_steer(&mut authority, 1, "continuation-a", true, true)
        .expect("committed with the steered text");
    assert!(confirmed.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationSteerReconciled {
            reconciliation: mm::LiveDelegationReconciliation::Confirmed,
            ..
        }
    )));
    assert!(
        reconcile_steer(&mut authority, 1, "continuation-a", true, true).is_err(),
        "reconciled once"
    );
    reconcile_steer(&mut authority, 1, "continuation-b", true, false)
        .expect("committed with different text");
    reconcile_steer(&mut authority, 1, "continuation-c", false, false).expect("never committed");
    assert_eq!(
        steer_reconciliation(&authority, "continuation-b"),
        Some(mm::LiveDelegationReconciliation::MaterialConflict)
    );
    assert_eq!(
        steer_reconciliation(&authority, "continuation-c"),
        Some(mm::LiveDelegationReconciliation::Missing)
    );
    assert!(
        reconcile_steer(&mut authority, 2, "continuation-unknown", true, true).is_err(),
        "only a recorded steer reconciles"
    );
}

#[test]
fn narration_follows_the_schedule_state_and_releases_each_kind_once() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    admit_parallel_delegation(&mut authority, 1);
    assert!(
        narrate(&mut authority, 1, mm::LiveDelegationNarrationKind::Claimed).is_err(),
        "a queued item cannot be narrated as started"
    );
    let queued = narrate(&mut authority, 1, mm::LiveDelegationNarrationKind::Queued)
        .expect("queued narration");
    assert!(queued.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationNarrationAuthorized {
            kind: mm::LiveDelegationNarrationKind::Queued,
            operation_id,
            ..
        } if operation_id == &channel_operation(1)
    )));
    assert!(
        narrate(&mut authority, 1, mm::LiveDelegationNarrationKind::Queued).is_err(),
        "the same kind is released once per pass"
    );
    start_parallel_worker(&mut authority, 1);
    narrate(&mut authority, 1, mm::LiveDelegationNarrationKind::Claimed)
        .expect("running item narrates as started");
    assert!(
        narrate(
            &mut authority,
            1,
            mm::LiveDelegationNarrationKind::Completed
        )
        .is_err(),
        "completion narration waits for the recorded terminal"
    );
    record_parallel_terminal(
        &mut authority,
        1,
        &channel_worker(1),
        mm::LiveDelegationWorkerTerminalKind::Completed,
    );
    narrate(
        &mut authority,
        1,
        mm::LiveDelegationNarrationKind::Completed,
    )
    .expect("completed item narrates as finished");
    assert!(
        narrate(&mut authority, 1, mm::LiveDelegationNarrationKind::Blocked).is_err(),
        "a completed item is never narrated as blocked"
    );
}

/// #1820 A2: the session is told a delegation finished while its result
/// waits (`FinishedPending`) only while the item's work is completed and its
/// result has not been handed to delivery (here another result holds the
/// channel's one result slot), and never twice in a row.
#[test]
fn finished_pending_is_authorized_only_for_completed_work_whose_result_waits() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    admit_parallel_delegation(&mut authority, 1);
    admit_parallel_delegation(&mut authority, 2);
    let finished_pending = |authority: &mut mm::MeerkatMachineAuthority, index: usize| {
        narrate(
            authority,
            index,
            mm::LiveDelegationNarrationKind::FinishedPending,
        )
    };
    let release = |authority: &mut mm::MeerkatMachineAuthority, index: usize| {
        apply(
            authority,
            mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: channel_interaction(index),
                operation_id: channel_operation(index),
                provider_turn_correlation: channel_provider_turn(index),
            },
        )
    };
    assert!(
        finished_pending(&mut authority, 1).is_err(),
        "a queued item has not finished"
    );
    start_parallel_worker(&mut authority, 1);
    start_parallel_worker(&mut authority, 2);
    assert!(
        finished_pending(&mut authority, 1).is_err(),
        "a running item has not finished"
    );
    for index in [1, 2] {
        record_parallel_terminal(
            &mut authority,
            index,
            &channel_worker(index),
            mm::LiveDelegationWorkerTerminalKind::Completed,
        );
    }
    release(&mut authority, 1).expect("the first result takes the channel's result slot");
    assert!(
        release(&mut authority, 2).is_err(),
        "the second result waits while the slot is held"
    );
    let noted = finished_pending(&mut authority, 2).expect("finished work whose result waits");
    assert!(noted.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationNarrationAuthorized {
            kind: mm::LiveDelegationNarrationKind::FinishedPending,
            operation_id,
            ..
        } if operation_id == &channel_operation(2)
    )));
    assert!(
        finished_pending(&mut authority, 2).is_err(),
        "never twice in a row"
    );
    // A released result still waits until it is handed to
    // delivery; this binding never authorizes a delivery.
    finished_pending(&mut authority, 1)
        .expect("a released result not yet handed to delivery still waits");
}

/// #1820: a result released while the bootstrap summary is not
/// acknowledged waits on the result barrier before its delivery is
/// authorized, so it has not reached the session either. `FinishedPending`
/// is authorized until the result is handed to delivery and refused from
/// then on. The result's `Completed` announcement still follows a finished
/// notice.
#[test]
fn finished_pending_is_authorized_until_the_result_is_handed_to_delivery() {
    let mut authority = opened_authority();
    stage_bootstrap(&mut authority, 3);
    activate_bootstrap(&mut authority);
    admit_parallel_delegation(&mut authority, 1);
    start_parallel_worker(&mut authority, 1);
    record_parallel_terminal(
        &mut authority,
        1,
        &channel_worker(1),
        mm::LiveDelegationWorkerTerminalKind::Completed,
    );
    let release = apply(
        &mut authority,
        mm::MeerkatMachineInput::AuthorizeLiveDelegationResultRelease {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(1),
            operation_id: channel_operation(1),
            provider_turn_correlation: channel_provider_turn(1),
        },
    )
    .expect("the result takes the channel's result slot");
    let disposition = release
        .effects()
        .iter()
        .find_map(|effect| match effect {
            mm::MeerkatMachineEffect::LiveDelegationResultReleaseAuthorized {
                disposition, ..
            } => Some(*disposition),
            _ => None,
        })
        .expect("the release names its disposition");
    let deliver = |authority: &mut mm::MeerkatMachineAuthority| {
        apply(
            authority,
            mm::MeerkatMachineInput::AuthorizeLiveDelegationResultDelivery {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: channel_interaction(1),
                operation_id: channel_operation(1),
                provider_turn_correlation: channel_provider_turn(1),
                result_digest: "bootstrap-held-result-digest".to_string(),
                disposition,
            },
        )
    };
    assert!(
        deliver(&mut authority).is_err(),
        "the result's delivery waits for the summary's acknowledgement"
    );
    narrate(
        &mut authority,
        1,
        mm::LiveDelegationNarrationKind::FinishedPending,
    )
    .expect("a released result held at the bootstrap barrier has not reached the session");
    authorize_bootstrap(&mut authority, 3);
    resolve_bootstrap(
        &mut authority,
        3,
        mm::LiveContextAppendObservation::Delivered,
    )
    .expect("the summary is acknowledged");
    deliver(&mut authority).expect("the result follows the summary's acknowledgement");
    narrate(
        &mut authority,
        1,
        mm::LiveDelegationNarrationKind::Completed,
    )
    .expect("the result's Completed announcement follows its finished notice");
    assert!(
        narrate(
            &mut authority,
            1,
            mm::LiveDelegationNarrationKind::FinishedPending
        )
        .is_err(),
        "a result handed to delivery is never noted as waiting"
    );
    // The provider acknowledges the result: its delivery channel and digest
    // entries leave, so only the delivery observation still records that
    // the result was handed over.
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationResultDelivery {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            operation_id: channel_operation(1),
            result_digest: "bootstrap-held-result-digest".to_string(),
            replacement_channel_id: String::new(),
            canonical_seed_cursor: 0,
            observation: mm::LiveDelegationResultDeliveryObservation::Delivered,
        },
    )
    .expect("the provider acknowledges the result");
    {
        let state = authority.state();
        assert!(
            !state
                .live_result_delivery_channel_by_operation
                .contains_key(&channel_operation(1))
                && !state
                    .live_result_delivery_digest_by_operation
                    .contains_key(&channel_operation(1)),
            "a resolved delivery keeps no channel or digest entry"
        );
        assert_eq!(
            state
                .live_delegation_last_narration_by_operation
                .get(&channel_operation(1))
                .copied(),
            Some(mm::LiveDelegationNarrationKind::Completed),
            "the last narration is the Completed announcement"
        );
    }
    assert!(
        narrate(
            &mut authority,
            1,
            mm::LiveDelegationNarrationKind::FinishedPending
        )
        .is_err(),
        "a delivered result is never noted as waiting"
    );
}

/// #1820: a completion recorded after the work's cancellation is
/// a late terminal. Its schedule state is `Completed`, but its result never
/// becomes eligible, so the session is never told a result is on its way.
#[test]
fn finished_pending_is_refused_for_a_completion_after_cancellation() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    admit_parallel_delegation(&mut authority, 1);
    start_parallel_worker(&mut authority, 1);
    let next_interaction = "interaction-live-parallel-next";
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: next_interaction.to_string(),
            provider_turn_ref: "opaque-provider-turn-parallel-next".to_string(),
        },
    )
    .expect("the next provider turn starts");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::SupersedeLiveInteraction {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(1),
            superseding_interaction_id: next_interaction.to_string(),
            operation_id: channel_operation(1),
            worker_identity: channel_worker(1),
        },
    )
    .expect("the running worker of the completed turn is cancelled");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationCancellation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(1),
            operation_id: channel_operation(1),
            worker_identity: channel_worker(1),
            outcome: mm::LiveDelegationCancellationOutcome::Cancelled,
        },
    )
    .expect("the cancellation outcome is recorded");
    let terminal = record_parallel_terminal(
        &mut authority,
        1,
        &channel_worker(1),
        mm::LiveDelegationWorkerTerminalKind::Completed,
    );
    assert!(terminal.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationWorkerTerminalRecorded {
            late: true,
            result_eligible: false,
            ..
        }
    )));
    assert_eq!(
        authority
            .state()
            .live_delegation_schedule_state_by_operation
            .get(&channel_operation(1))
            .copied(),
        Some(mm::LiveDelegationScheduleState::Completed),
        "the late completion still completes the schedule item"
    );
    assert!(
        !authority
            .state()
            .live_abandoned_interactions
            .contains(&channel_interaction(1)),
        "the supersession abandons nothing, so only eligibility refuses"
    );
    assert!(
        narrate(
            &mut authority,
            1,
            mm::LiveDelegationNarrationKind::FinishedPending
        )
        .is_err(),
        "a late completion has no result on its way"
    );
}

#[test]
fn busy_source_start_failure_requeues_without_abandoning_the_interaction() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    admit_parallel_delegation(&mut authority, 1);
    authorize_parallel_worker(&mut authority, 1, &channel_worker(1)).expect("worker slot");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::ResolveLiveDelegationWorkerStart {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(1),
            operation_id: channel_operation(1),
            worker_identity: channel_worker(1),
            started: false,
        },
    )
    .expect("busy source records a failed start");
    assert_eq!(
        schedule_state(&authority, 1),
        Some(mm::LiveDelegationScheduleState::Failed)
    );
    assert_eq!(active_worker_count(&authority), 0);
    let requeued = apply(
        &mut authority,
        mm::MeerkatMachineInput::RequeueLiveDelegation {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(1),
            operation_id: channel_operation(1),
        },
    )
    .expect("unstarted worker requeues without retirement");
    assert!(requeued.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationRequeued { operation_id, .. }
            if operation_id == &channel_operation(1)
    )));
    assert_eq!(
        schedule_state(&authority, 1),
        Some(mm::LiveDelegationScheduleState::Created)
    );
    assert!(
        !authority
            .state()
            .live_abandoned_interactions
            .contains(&channel_interaction(1)),
        "a busy source never abandons the user's interaction"
    );
    narrate(
        &mut authority,
        1,
        mm::LiveDelegationNarrationKind::SourceBusy,
    )
    .expect("queued item narrates the busy source");
    assert!(
        narrate(
            &mut authority,
            1,
            mm::LiveDelegationNarrationKind::SourceBusy
        )
        .is_err(),
        "busy narration is released once per pass"
    );
    start_parallel_worker(&mut authority, 1);
    assert_eq!(
        schedule_state(&authority, 1),
        Some(mm::LiveDelegationScheduleState::Running)
    );
    let terminal = record_parallel_terminal(
        &mut authority,
        1,
        &channel_worker(1),
        mm::LiveDelegationWorkerTerminalKind::Completed,
    );
    assert!(terminal.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveDelegationWorkerTerminalRecorded {
            result_eligible: true,
            ..
        }
    )));
}

#[test]
fn abandoned_delegation_refuses_worker_start_before_and_after_recovery() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    admit_parallel_delegation_with_turn(&mut authority, 0, false);

    let mut allowed = mm::MeerkatMachineAuthority::recover_from_state(authority.state().clone())
        .expect("the queued delegation is recoverable before abandonment");
    let authorized = authorize_parallel_worker(&mut allowed, 0, &channel_worker(0))
        .expect("the same queued delegation may start while its interaction is not abandoned");
    assert!(matches!(
        authorized.effects(),
        [mm::MeerkatMachineEffect::LiveDelegationWorkerStartAuthorized {
            operation_id,
            worker_identity,
            ..
        }] if operation_id == &channel_operation(0) && worker_identity == &channel_worker(0)
    ));
    let recovered_allowed =
        mm::MeerkatMachineAuthority::recover_from_state(allowed.state().clone())
            .expect("the authorized control remains recoverable");
    assert_eq!(recovered_allowed.state(), allowed.state());

    let abandoned = apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: channel_interaction(0),
        },
    )
    .expect("a queued delegation can abandon its still-open interaction");
    assert_eq!(
        abandoned.effects(),
        &[mm::MeerkatMachineEffect::LiveInteractionAbandoned {
            channel_id: CHANNEL.to_string(),
            interaction_id: channel_interaction(0),
        }]
    );
    assert_eq!(
        schedule_state(&authority, 0),
        Some(mm::LiveDelegationScheduleState::Created)
    );
    assert_eq!(active_worker_count(&authority), 0);
    let before = authority.state().clone();
    assert!(
        before
            .live_abandoned_interactions
            .contains(&channel_interaction(0))
    );
    let recovered = mm::MeerkatMachineAuthority::recover_from_state(before.clone())
        .expect("the abandoned queued delegation is valid recoverable state");

    for mut rejected in [Box::new(authority), Box::new(recovered)] {
        assert!(matches!(
            authorize_parallel_worker(&mut rejected, 0, &channel_worker(0)),
            Err(mm::MeerkatMachineTransitionError::GuardRejected { .. })
        ));
        assert_eq!(
            rejected.state(),
            &before,
            "refusing an abandoned interaction must leave all authority state unchanged"
        );
        let recovered_again =
            mm::MeerkatMachineAuthority::recover_from_state(rejected.state().clone())
                .expect("the refused start must not create invalid worker custody");
        assert_eq!(recovered_again.state(), &before);
    }
}

#[test]
fn cancellation_resolution_is_accepted_after_the_worker_terminal_races_it() {
    for (index, physical_retire) in [(1usize, false), (2usize, true)] {
        let mut authority = opened_authority();
        bind_only(&mut authority);
        admit_parallel_delegation_with_turn(&mut authority, index, false);
        start_parallel_worker(&mut authority, index);
        let abandoned = apply(
            &mut authority,
            mm::MeerkatMachineInput::AbandonLiveInteraction {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: channel_interaction(index),
            },
        )
        .expect("abandoning the interaction authorizes the running worker's cancellation");
        assert!(abandoned.effects().iter().any(|effect| matches!(
            effect,
            mm::MeerkatMachineEffect::LiveDelegationCancellationAuthorized {
                reason: mm::LiveDelegationCancellationReason::Abandoned,
                ..
            }
        )));
        // The bounded turn terminalizes before the shell reports the
        // cancellation outcome: the terminal lands first.
        record_parallel_terminal(
            &mut authority,
            index,
            &channel_worker(index),
            mm::LiveDelegationWorkerTerminalKind::Cancelled,
        );
        if physical_retire {
            retire_parallel_worker(&mut authority, index, &channel_worker(index));
        }
        let resolved = apply(
            &mut authority,
            mm::MeerkatMachineInput::ResolveLiveDelegationCancellation {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                interaction_id: channel_interaction(index),
                operation_id: channel_operation(index),
                worker_identity: channel_worker(index),
                outcome: mm::LiveDelegationCancellationOutcome::Cancelled,
            },
        )
        .expect("a late cancellation outcome is accepted after the recorded terminal");
        assert!(resolved.effects().iter().any(|effect| matches!(
            effect,
            mm::MeerkatMachineEffect::LiveDelegationCancellationResolved {
                operation_id,
                outcome: mm::LiveDelegationCancellationOutcome::Cancelled,
                ..
            } if operation_id == &channel_operation(index)
        )));
        let expected_phase = if physical_retire {
            mm::LiveDelegationWorkerPhase::Retired
        } else {
            mm::LiveDelegationWorkerPhase::Terminal
        };
        assert_eq!(
            authority
                .state()
                .live_delegation_worker_phase_by_operation
                .get(&channel_operation(index))
                .copied(),
            Some(expected_phase),
            "a late resolution never rewinds the settled worker"
        );
        // The abandoned user turn still completes on the provider side.
        apply(
            &mut authority,
            mm::MeerkatMachineInput::CompleteLiveInteraction {
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: generation(),
                provider_turn_ref: channel_provider_turn(index),
            },
        )
        .expect("abandoned provider turn completes");
        // A resolution for a worker that was never cancelled is still refused.
        admit_parallel_delegation(&mut authority, index + 10);
        start_parallel_worker(&mut authority, index + 10);
        record_parallel_terminal(
            &mut authority,
            index + 10,
            &channel_worker(index + 10),
            mm::LiveDelegationWorkerTerminalKind::Completed,
        );
        assert!(
            apply(
                &mut authority,
                mm::MeerkatMachineInput::ResolveLiveDelegationCancellation {
                    channel_id: CHANNEL.to_string(),
                    runtime_id: runtime_id(),
                    fence_token: fence(),
                    generation: generation(),
                    interaction_id: channel_interaction(index + 10),
                    operation_id: channel_operation(index + 10),
                    worker_identity: channel_worker(index + 10),
                    outcome: mm::LiveDelegationCancellationOutcome::Cancelled,
                },
            )
            .is_err(),
            "no cancellation authority means no cancellation resolution"
        );
    }
}

fn request_media_health(
    authority: &mut mm::MeerkatMachineAuthority,
    output_id: &str,
    assistant_transcript_nonempty: bool,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    apply(
        authority,
        mm::MeerkatMachineInput::RequestLiveMediaHealth {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            output_id: output_id.to_string(),
            assistant_transcript_nonempty,
        },
    )
}

fn observe_media_health(
    authority: &mut mm::MeerkatMachineAuthority,
    output_id: &str,
    audible_frames: u64,
    max_rms_micros: u64,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    apply(
        authority,
        mm::MeerkatMachineInput::ObserveLiveChannelMediaHealth {
            session_id: SESSION.to_string(),
            channel_id: CHANNEL.to_string(),
            output_id: output_id.to_string(),
            decoded_frames: 48_000,
            audible_frames,
            max_rms_micros,
        },
    )
}

fn media_health_judged(transition: &mm::MeerkatMachineTransition) -> Option<(bool, bool)> {
    transition.effects().iter().find_map(|effect| match effect {
        mm::MeerkatMachineEffect::LiveChannelMediaHealthJudged {
            channel_id,
            output_id,
            media_faulted,
            reopen_recommended,
            ..
        } if channel_id == CHANNEL && output_id == "output-1" => {
            Some((*media_faulted, *reopen_recommended))
        }
        _ => None,
    })
}

/// A live channel serves an attached runtime: the media-health edges run in
/// Attached and Running only.
fn opened_attached_authority() -> mm::MeerkatMachineAuthority {
    let mut state = opened_authority().state().clone();
    state.lifecycle_phase = mm::MeerkatPhase::Attached;
    mm::MeerkatMachineAuthority::recover_from_state(state)
        .expect("seed state satisfies generated invariants")
}

/// The runtime requests media health for a channel's first assistant output
/// only, only for a non-empty transcript on the exact active binding, and
/// judges exactly that output once.
#[test]
fn media_health_judges_only_the_first_output_of_an_active_channel_once() {
    let mut authority = opened_attached_authority();
    assert!(
        request_media_health(&mut authority, "output-1", true).is_err(),
        "a channel without an active execution binding is never judged"
    );
    bind_only(&mut authority);
    assert!(
        request_media_health(&mut authority, "output-1", false).is_err(),
        "an output with an empty transcript proves nothing about media"
    );
    assert!(
        apply(
            &mut authority,
            mm::MeerkatMachineInput::RequestLiveMediaHealth {
                session_id: SESSION.to_string(),
                channel_id: CHANNEL.to_string(),
                runtime_id: runtime_id(),
                fence_token: fence(),
                generation: mm::Generation(generation().0 + 1),
                output_id: "output-1".to_string(),
                assistant_transcript_nonempty: true,
            },
        )
        .is_err(),
        "a stale runtime generation cannot request"
    );
    let requested =
        request_media_health(&mut authority, "output-1", true).expect("first output requested");
    assert!(requested.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveMediaHealthRequested { channel_id, output_id, .. }
            if channel_id == CHANNEL && output_id == "output-1"
    )));
    assert!(
        request_media_health(&mut authority, "output-2", true).is_err(),
        "only the channel's first output is judged"
    );
    assert!(
        observe_media_health(&mut authority, "output-2", 10, 50_000).is_err(),
        "a report for an output the runtime never requested is refused"
    );
    let judged =
        observe_media_health(&mut authority, "output-1", 10, 50_000).expect("audible report");
    assert_eq!(media_health_judged(&judged), Some((false, false)));
    assert!(
        observe_media_health(&mut authority, "output-1", 0, 0).is_err(),
        "an output is judged once"
    );
    assert!(
        authority
            .state()
            .live_media_fault_reopen_recommended_by_channel
            .is_empty()
    );
}

/// An output with a transcript but no audible frame is a media fault. The
/// session's first fault recommends a reopen, and the channel's status
/// carries the fact when it reports closed.
#[test]
fn a_silent_first_output_is_a_media_fault_that_recommends_one_reopen() {
    let mut authority = opened_attached_authority();
    bind_only(&mut authority);
    request_media_health(&mut authority, "output-1", true).expect("requested");
    let judged = observe_media_health(&mut authority, "output-1", 0, 400).expect("silent report");
    assert_eq!(media_health_judged(&judged), Some((true, true)));
    assert_eq!(
        authority
            .state()
            .live_media_fault_reopens_by_session
            .get(SESSION)
            .copied(),
        Some(1)
    );
    let status = apply(
        &mut authority,
        mm::MeerkatMachineInput::RecordLiveChannelStatus {
            channel_id: CHANNEL.to_string(),
            status: mm::LiveChannelPublicStatus::Closed,
            status_observation_sequence: 7,
            degradation_reason: None,
            degradation_detail: None,
        },
    )
    .expect("closed status");
    assert!(status.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveChannelStatusResolved {
            media_fault_reopen_recommended: Some(true),
            ..
        }
    )));
}

/// A media fault after the session spent its reopen closes without the
/// recommendation, so a broken media path never loops.
#[test]
fn a_second_media_fault_on_a_session_does_not_recommend_another_reopen() {
    let mut state = opened_attached_authority().state().clone();
    state
        .live_media_fault_reopens_by_session
        .insert(SESSION.to_string(), 1);
    let mut authority = mm::MeerkatMachineAuthority::recover_from_state(state)
        .expect("seed state satisfies generated invariants");
    bind_only(&mut authority);
    request_media_health(&mut authority, "output-1", true).expect("requested");
    let judged = observe_media_health(&mut authority, "output-1", 0, 0).expect("silent report");
    assert_eq!(media_health_judged(&judged), Some((true, false)));
    assert_eq!(
        authority
            .state()
            .live_media_fault_reopen_recommended_by_channel
            .get(CHANNEL)
            .copied(),
        Some(false)
    );
}

/// Media health is per session lifetime: once the runtime stops and the
/// stopped session resumes with a fresh runtime binding, the media-health
/// state is cleared and a new first output earns the reopen again.
#[test]
fn a_resumed_session_earns_its_media_fault_reopen_again() {
    let mut authority = opened_attached_authority();
    bind_only(&mut authority);
    request_media_health(&mut authority, "output-1", true).expect("requested");
    let first = observe_media_health(&mut authority, "output-1", 0, 0).expect("silent");
    assert_eq!(media_health_judged(&first), Some((true, true)));

    apply(
        &mut authority,
        mm::MeerkatMachineInput::StopRuntimeExecutor {
            reason: "stop".to_string(),
        },
    )
    .expect("stop requested");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RuntimeExecutorExited,
    )
    .expect("executor exits to stopped");
    assert_eq!(authority.state().lifecycle_phase, mm::MeerkatPhase::Stopped);
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RegisterSession {
            session_id: mm::SessionId(SESSION.to_string()),
            runtime_epoch_id: None,
            initial_run_start_holds: std::collections::BTreeSet::new(),
        },
    )
    .expect("the stopped session resumes");
    let state = authority.state();
    assert!(state.live_media_fault_reopens_by_session.is_empty());
    assert!(
        state
            .live_media_fault_reopen_recommended_by_channel
            .is_empty()
    );
    assert!(state.live_media_health_judged_channels.is_empty());
    assert!(
        state
            .live_media_health_requested_output_by_channel
            .is_empty()
    );

    apply(
        &mut authority,
        mm::MeerkatMachineInput::PrepareBindings {
            agent_runtime_id: runtime_id(),
            fence_token: fence(),
            generation: Some(generation()),
            runtime_epoch_id: None,
            session_id: mm::SessionId(SESSION.to_string()),
            residency_owner: mm::SessionResidencyOwner::Session,
        },
    )
    .expect("a fresh runtime binding");
    request_media_health(&mut authority, "output-2", true)
        .expect("the new lifetime's first output is requested");
    let second = observe_media_health(&mut authority, "output-2", 0, 0).expect("silent again");
    assert!(second.effects().iter().any(|effect| matches!(
        effect,
        mm::MeerkatMachineEffect::LiveChannelMediaHealthJudged {
            output_id,
            media_faulted: true,
            reopen_recommended: true,
            ..
        } if output_id == "output-2"
    )));
}

// ---------------------------------------------------------------------------
// A user turn start on a channel that still records another user turn open.
//
// A provider holds one user turn open per channel, so the start of a new turn
// says the held turn has ended, whether or not its end reached the machine: an
// end told while the runtime is stopped is refused, and nothing tells it
// again. The machine takes the new start, abandons the held turn's interaction
// (it is never recorded as finished), and keeps refusing the start while a
// worker of the held turn is running.
// ---------------------------------------------------------------------------

const HELD_INTERACTION: &str = "33333333-3333-4333-8333-333333333333";
const HELD_TURN: &str = "provider-user-turn-held";
const NEXT_INTERACTION: &str = "44444444-4444-4444-8444-444444444444";
const NEXT_TURN: &str = "provider-user-turn-next";

fn observe_user_turn_started(
    authority: &mut mm::MeerkatMachineAuthority,
    interaction: &str,
    turn: &str,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    apply(
        authority,
        mm::MeerkatMachineInput::ObserveLiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: interaction.to_string(),
            provider_turn_ref: turn.to_string(),
        },
    )
}

fn observe_user_turn_finished(
    authority: &mut mm::MeerkatMachineAuthority,
    turn: &str,
) -> Result<mm::MeerkatMachineTransition, mm::MeerkatMachineTransitionError> {
    apply(
        authority,
        mm::MeerkatMachineInput::CompleteLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            provider_turn_ref: turn.to_string(),
        },
    )
}

/// The channel's open user turn and active interaction, as recorded.
fn open_turn_and_interaction(
    authority: &mm::MeerkatMachineAuthority,
) -> (Option<String>, Option<String>) {
    let state = authority.state();
    (
        state.live_provider_turn_by_channel.get(CHANNEL).cloned(),
        state
            .live_active_interaction_by_channel
            .get(CHANNEL)
            .cloned(),
    )
}

/// A user turn is open when the runtime's executor stops. Its end, told while
/// the runtime is stopped, is refused, and the session then registers again
/// with the channel still bound. The user's next turn starts: the held turn
/// is abandoned, its late end stays refused, and the channel goes on taking
/// turns.
#[test]
fn a_turn_held_open_across_an_executor_stop_does_not_refuse_the_next_turn_start() {
    let mut authority = opened_attached_authority();
    bind_only(&mut authority);
    observe_user_turn_started(&mut authority, HELD_INTERACTION, HELD_TURN)
        .expect("the user's turn starts on the bound channel");

    apply(
        &mut authority,
        mm::MeerkatMachineInput::StopRuntimeExecutor {
            reason: "the executor stops while the user speaks".to_string(),
        },
    )
    .expect("stop requested");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RuntimeExecutorExited,
    )
    .expect("the executor exits to stopped");
    assert_eq!(authority.state().lifecycle_phase, mm::MeerkatPhase::Stopped);
    assert!(
        observe_user_turn_finished(&mut authority, HELD_TURN).is_err(),
        "premise: the turn's end is refused while the runtime is stopped"
    );
    apply(
        &mut authority,
        mm::MeerkatMachineInput::RegisterSession {
            session_id: mm::SessionId(SESSION.to_string()),
            runtime_epoch_id: None,
            initial_run_start_holds: std::collections::BTreeSet::new(),
        },
    )
    .expect("the stopped session registers again");
    assert_eq!(
        open_turn_and_interaction(&authority),
        (
            Some(HELD_TURN.to_string()),
            Some(HELD_INTERACTION.to_string())
        ),
        "premise: the channel still records the turn as open after the session registered again"
    );

    observe_user_turn_started(&mut authority, NEXT_INTERACTION, NEXT_TURN).expect(
        "the user's next turn starts on a channel that still records the earlier turn open",
    );
    assert_eq!(
        open_turn_and_interaction(&authority),
        (
            Some(NEXT_TURN.to_string()),
            Some(NEXT_INTERACTION.to_string())
        ),
        "the channel's open turn and active interaction are the new turn's"
    );
    let state = authority.state();
    assert!(
        state.live_abandoned_interactions.contains(HELD_INTERACTION),
        "the held turn's interaction is abandoned"
    );
    assert!(
        !state.live_abandoned_interactions.contains(NEXT_INTERACTION),
        "the new turn's interaction is not"
    );
    assert!(
        !state
            .live_awaiting_assistant_interaction_by_channel
            .contains_key(CHANNEL),
        "the held turn is not recorded as finished: no assistant answer is awaited for it"
    );

    let before_the_late_end = authority.state().clone();
    assert!(
        observe_user_turn_finished(&mut authority, HELD_TURN).is_err(),
        "the held turn's end, arriving late, is refused"
    );
    assert_eq!(
        authority.state(),
        &before_the_late_end,
        "and it changes nothing"
    );

    observe_user_turn_finished(&mut authority, NEXT_TURN).expect("the new turn ends");
    assert_eq!(
        authority
            .state()
            .live_awaiting_assistant_interaction_by_channel
            .get(CHANNEL)
            .map(String::as_str),
        Some(NEXT_INTERACTION),
        "the assistant's answer is awaited for the new turn"
    );
    observe_user_turn_started(
        &mut authority,
        "55555555-5555-4555-8555-555555555555",
        "provider-user-turn-third",
    )
    .expect("the channel goes on taking turns");
}

/// The same start with no stop in between: any start of a fresh turn on a
/// channel that still records another turn open supersedes the held turn,
/// and the transition says so with an effect of its own beside the turn's
/// start.
#[test]
fn a_turn_start_over_a_held_turn_abandons_the_held_turn() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    observe_user_turn_started(&mut authority, HELD_INTERACTION, HELD_TURN)
        .expect("the first turn starts");

    let superseding = observe_user_turn_started(&mut authority, NEXT_INTERACTION, NEXT_TURN)
        .expect("a fresh turn starts over the held one");
    assert_eq!(
        open_turn_and_interaction(&authority),
        (
            Some(NEXT_TURN.to_string()),
            Some(NEXT_INTERACTION.to_string())
        )
    );
    assert!(
        authority
            .state()
            .live_abandoned_interactions
            .contains(HELD_INTERACTION)
    );
    assert_eq!(
        superseding.effects(),
        &[
            mm::MeerkatMachineEffect::LiveProviderTurnStarted {
                channel_id: CHANNEL.to_string(),
                interaction_id: NEXT_INTERACTION.to_string(),
                provider_turn_ref: NEXT_TURN.to_string(),
            },
            mm::MeerkatMachineEffect::LiveHeldProviderTurnAbandoned {
                channel_id: CHANNEL.to_string(),
                superseding_interaction_id: NEXT_INTERACTION.to_string(),
                superseding_provider_turn_ref: NEXT_TURN.to_string(),
            },
        ],
        "the turn's start, then the fact that it took a held turn's place"
    );
}

/// A start on a channel with no open turn is what it was: nothing is
/// abandoned, and the transition emits the turn's start alone.
#[test]
fn a_turn_start_on_a_channel_with_no_open_turn_abandons_nothing() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    let first = observe_user_turn_started(&mut authority, HELD_INTERACTION, HELD_TURN)
        .expect("the first turn starts");
    assert!(authority.state().live_abandoned_interactions.is_empty());
    assert_eq!(
        first.effects(),
        &[mm::MeerkatMachineEffect::LiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            interaction_id: HELD_INTERACTION.to_string(),
            provider_turn_ref: HELD_TURN.to_string(),
        }],
    );
    observe_user_turn_finished(&mut authority, HELD_TURN).expect("the first turn ends");
    let second = observe_user_turn_started(&mut authority, NEXT_INTERACTION, NEXT_TURN)
        .expect("the second turn starts after the first ended");
    assert!(
        authority.state().live_abandoned_interactions.is_empty(),
        "a turn that follows a finished turn abandons nothing"
    );
    assert_eq!(
        second.effects(),
        &[mm::MeerkatMachineEffect::LiveProviderTurnStarted {
            channel_id: CHANNEL.to_string(),
            interaction_id: NEXT_INTERACTION.to_string(),
            provider_turn_ref: NEXT_TURN.to_string(),
        }],
    );
}

/// The held turn's interaction was abandoned before the new turn starts (an
/// abandon removes the channel's active interaction and leaves the turn
/// recorded as open). The new turn's start is taken all the same.
#[test]
fn a_turn_start_over_a_held_turn_whose_interaction_was_abandoned_starts() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    observe_user_turn_started(&mut authority, HELD_INTERACTION, HELD_TURN)
        .expect("the first turn starts");
    apply(
        &mut authority,
        mm::MeerkatMachineInput::AbandonLiveInteraction {
            channel_id: CHANNEL.to_string(),
            runtime_id: runtime_id(),
            fence_token: fence(),
            generation: generation(),
            interaction_id: HELD_INTERACTION.to_string(),
        },
    )
    .expect("the open turn's interaction is abandoned");
    assert_eq!(
        open_turn_and_interaction(&authority),
        (Some(HELD_TURN.to_string()), None),
        "premise: the turn stays recorded as open with no active interaction"
    );

    observe_user_turn_started(&mut authority, NEXT_INTERACTION, NEXT_TURN)
        .expect("a fresh turn starts over the turn whose interaction was abandoned");
    assert_eq!(
        open_turn_and_interaction(&authority),
        (
            Some(NEXT_TURN.to_string()),
            Some(NEXT_INTERACTION.to_string())
        )
    );
    assert!(
        authority
            .state()
            .live_abandoned_interactions
            .contains(HELD_INTERACTION)
    );
}

/// An interaction other than the held turn's own, active on the channel
/// while the turn is still recorded as open, is a state the machine cannot
/// be in. No transition leads there (every arm that sets a channel's active
/// interaction either sets it with the turn or requires that no turn is
/// recorded), and the generated invariant
/// `live_provider_turn_occupancy_has_exact_interaction` refuses a recovered
/// state that has it. The new arm's guard on the active interaction restates
/// that invariant; it is never the only thing that stands between such a
/// state and a turn start.
#[test]
fn another_interaction_active_over_a_held_turn_is_no_state_of_the_machine() {
    const OTHER_INTERACTION: &str = "66666666-6666-4666-8666-666666666666";
    let mut seed = opened_authority();
    bind_only(&mut seed);
    observe_user_turn_started(&mut seed, HELD_INTERACTION, HELD_TURN)
        .expect("the first turn starts");
    let mut state = seed.state().clone();
    state
        .live_interaction_channel_by_id
        .insert(OTHER_INTERACTION.to_string(), CHANNEL.to_string());
    state
        .live_active_interaction_by_channel
        .insert(CHANNEL.to_string(), OTHER_INTERACTION.to_string());

    let refusal = mm::MeerkatMachineAuthority::recover_from_state(state)
        .map(|_| ())
        .expect_err("a state with another interaction active over a held turn is refused");
    assert!(
        matches!(
            &refusal,
            mm::MeerkatMachineTransitionError::RecoveredStateInvariantRejected { invariant, .. }
                if *invariant == "live_provider_turn_occupancy_has_exact_interaction"
        ),
        "{refusal:?}"
    );
}

/// A start that names the held turn again, or the held turn's interaction,
/// is a replay and not a new turn: it is refused and changes nothing.
#[test]
fn a_replayed_start_of_the_held_turn_is_refused_and_changes_nothing() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    observe_user_turn_started(&mut authority, HELD_INTERACTION, HELD_TURN)
        .expect("the first turn starts");
    let held = authority.state().clone();

    assert!(
        observe_user_turn_started(&mut authority, HELD_INTERACTION, HELD_TURN).is_err(),
        "the same start told again is refused"
    );
    assert!(
        observe_user_turn_started(&mut authority, NEXT_INTERACTION, HELD_TURN).is_err(),
        "the held turn under another interaction is refused"
    );
    assert!(
        observe_user_turn_started(&mut authority, HELD_INTERACTION, NEXT_TURN).is_err(),
        "another turn under the held turn's interaction is refused"
    );
    assert_eq!(authority.state(), &held, "none of them changed anything");
}

/// The held turn has handed off a request: its delegation was admitted and
/// nobody claimed it. Abandoning that interaction would leave a queued
/// delegation behind an abandoned interaction, so the new turn's start stays
/// refused and changes nothing, and the delegation is what it was.
#[test]
fn a_turn_start_over_a_held_turn_with_a_queued_delegation_stays_refused() {
    let mut authority = opened_authority();
    bind_only(&mut authority);
    admit_parallel_delegation_with_turn(&mut authority, 0, false);
    assert_eq!(
        schedule_state(&authority, 0),
        Some(mm::LiveDelegationScheduleState::Created),
        "premise: the delegation was admitted and nobody claimed it"
    );
    let before = authority.state().clone();

    assert!(
        observe_user_turn_started(&mut authority, NEXT_INTERACTION, NEXT_TURN).is_err(),
        "a turn start over a held turn that handed off a request is refused"
    );
    assert_eq!(authority.state(), &before, "and it changes nothing");
    assert!(
        authority.state().live_abandoned_interactions.is_empty(),
        "the held interaction is not abandoned"
    );

    // The delegation is what it was: it may still be narrated, and its
    // worker may still start.
    narrate(&mut authority, 0, mm::LiveDelegationNarrationKind::Queued)
        .expect("the queued delegation of the held turn may still be narrated");
    authorize_parallel_worker(&mut authority, 0, &channel_worker(0))
        .expect("and its worker may still start");
}

/// The held turn's delegation has a worker bound to it: authorized to start,
/// running, or ended. The new turn's start stays refused there as before and
/// changes nothing. Only a held turn that handed off nothing is superseded.
#[test]
fn a_turn_start_over_a_held_turn_whose_delegation_has_a_worker_stays_refused() {
    // Start authorized, not yet running.
    let mut authorized = opened_authority();
    bind_only(&mut authorized);
    admit_parallel_delegation_with_turn(&mut authorized, 0, false);
    authorize_parallel_worker(&mut authorized, 0, &channel_worker(0))
        .expect("the worker's start is authorized while the turn is open");
    let before = authorized.state().clone();
    assert!(
        observe_user_turn_started(&mut authorized, NEXT_INTERACTION, NEXT_TURN).is_err(),
        "a turn start over a held turn whose worker may start is refused"
    );
    assert_eq!(authorized.state(), &before, "and it changes nothing");

    // Running.
    let mut running = opened_authority();
    bind_only(&mut running);
    admit_parallel_delegation_with_turn(&mut running, 0, false);
    start_parallel_worker(&mut running, 0);
    let before = running.state().clone();
    assert!(
        observe_user_turn_started(&mut running, NEXT_INTERACTION, NEXT_TURN).is_err(),
        "a turn start over a held turn whose worker runs is refused"
    );
    assert_eq!(running.state(), &before, "and it changes nothing");

    // Ended: the worker recorded its terminal while the turn stayed open.
    let mut ended = opened_authority();
    bind_only(&mut ended);
    admit_parallel_delegation_with_turn(&mut ended, 0, false);
    start_parallel_worker(&mut ended, 0);
    record_parallel_terminal(
        &mut ended,
        0,
        &channel_worker(0),
        mm::LiveDelegationWorkerTerminalKind::Completed,
    );
    let before = ended.state().clone();
    assert!(
        observe_user_turn_started(&mut ended, NEXT_INTERACTION, NEXT_TURN).is_err(),
        "a turn start over a held turn whose worker ended is refused"
    );
    assert_eq!(ended.state(), &before, "and it changes nothing");
}

/// A start of the held turn told again after another turn took its place is
/// refused like any replay, under its own interaction and under a fresh one,
/// and so is the held turn's end: the held turn's ids stay recorded, so none
/// of them can take the new turn's place in its turn.
#[test]
fn a_replayed_start_of_a_superseded_turn_does_not_take_the_new_turns_place() {
    const LATE_INTERACTION: &str = "77777777-7777-4777-8777-777777777777";
    let mut authority = opened_authority();
    bind_only(&mut authority);
    observe_user_turn_started(&mut authority, HELD_INTERACTION, HELD_TURN)
        .expect("the first turn starts");
    observe_user_turn_started(&mut authority, NEXT_INTERACTION, NEXT_TURN)
        .expect("a fresh turn starts over the held one");
    let superseded = authority.state().clone();

    assert!(
        observe_user_turn_started(&mut authority, HELD_INTERACTION, HELD_TURN).is_err(),
        "the held turn's start told again is refused"
    );
    assert!(
        observe_user_turn_started(&mut authority, LATE_INTERACTION, HELD_TURN).is_err(),
        "the held turn under a fresh interaction is refused"
    );
    assert!(
        observe_user_turn_finished(&mut authority, HELD_TURN).is_err(),
        "the held turn's end, arriving late, is refused"
    );
    assert_eq!(
        authority.state(),
        &superseded,
        "none of them changed anything"
    );
    assert_eq!(
        open_turn_and_interaction(&authority),
        (
            Some(NEXT_TURN.to_string()),
            Some(NEXT_INTERACTION.to_string())
        ),
        "the channel's open turn is still the one that took the held turn's place"
    );
    observe_user_turn_finished(&mut authority, NEXT_TURN).expect("the new turn ends");
}
