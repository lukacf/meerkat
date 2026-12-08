---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MarkSessionInitialTurnPending " \o IF ((SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:StartSessionInitialTurn " \o IF ((SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:StageSessionInitialPrompt " \o IF ((BOOLEAN) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:StageSessionToolResults " \o IF ((0..2) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConsumeSessionDeferredInputs " \o IF ((SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RestoreSessionConsumedInputs " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverSessionFirstTurnPhase " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (SessionFirstTurnPhaseValues) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveSessionFirstTurnOverridesAllowed " \o IF ((SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeItemObserved " \o IF ((BOOLEAN) # {} /\ (RealtimeTranscriptRoleKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeItemSkipped " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeUserTranscriptFinal " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeUserContentFinal " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeUserContentIdentity " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeUserContentBlobStage " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeUserContentBlobRecovery " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeUserContentBlobFinalize " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeAssistantDelta " \o IF ((BOOLEAN) # {} /\ (RealtimeTranscriptLaneKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeAssistantTextReplacement " \o IF ((BOOLEAN) # {} /\ (RealtimeTranscriptLaneKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeAssistantTurnCompleted " \o IF ((BOOLEAN) # {} /\ (RealtimeTranscriptStopReasonKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeAssistantTurnInterrupted " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeAssistantPlaybackSnapshot " \o IF ((BOOLEAN) # {} /\ (RealtimeTranscriptLaneKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRealtimeMaterializeCandidate " \o IF ((BOOLEAN) # {} /\ (RealtimeTranscriptRoleKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RestoreRealtimeTranscriptState " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AdmitLiveInteractionTranscript " \o IF ((SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:StageLiveProvisionalUserTranscript " \o IF ((BOOLEAN) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReconcileLiveFinalUserTranscript " \o IF ((LiveTranscriptReconciliationValues) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CompleteLiveInteractionTranscript " \o IF ((SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AdmitLiveAssistantPlaybackTarget " \o IF ((0..2) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverLiveAssistantPlaybackTarget " \o IF ((0..2) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveLiveAssistantPlaybackOnChannelClose " \o IF ((0..2) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveLiveAssistantPlaybackSnapshot " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveLiveAssistantPlaybackFinal " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (LiveAssistantPlaybackTerminalObservationValues) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverLiveAssistantPlaybackFinal " \o IF ((0..2) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveLiveAssistantPlaybackTerminal " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (LiveAssistantPlaybackTerminalObservationValues) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverLiveAssistantPlaybackTerminal " \o IF ((0..2) # {} /\ (LiveAssistantPlaybackTerminalObservationValues) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyLiveContextCommittedRow " \o IF ((0..2) # {} /\ (LiveContextCommittedRowKindValues) # {} /\ (LiveContextCommittedTextProvenanceValues) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AuthorizeSessionMetadataPersist " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AuthorizeSessionBuildStatePersist " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RestoreSessionBuildState " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolvePendingContinuation " \o IF ((0..2) # {} /\ (ObservedSessionTailKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AuthorizeSessionResumeOverrides " \o IF ((BOOLEAN) # {} /\ (SessionFirstTurnPhaseValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyLiveSessionAuthority " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverSessionFromStore " \o IF ((BOOLEAN) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRuntimeCheckpointProjection " \o IF ((SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveSessionDocumentLifecycleMerge " \o IF ((BOOLEAN) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyDurableTail " \o IF ((BOOLEAN) # {} /\ (DurableHeadRelationValues) # {} /\ (DurableTailRunCursorValues) # {} /\ (DurableTailStopReasonValues) # {} /\ (InputSamples_ClassifyDurableTail_dangling_tool_use_count) # {} /\ (InputSamples_ClassifyDurableTail_orphan_tool_result_count) # {} /\ (RecoveryCandidateIdValues) # {} /\ (RunIdCardinalityValues) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ApplyPendingToolResults " \o IF ((0..2) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:TranscriptEdit " \o IF ((SessionIdValues) # {} /\ (TranscriptEditKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverSessionLifecycleTerminal " \o IF ((SessionDocumentLifecycleValues) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReviveArchivedSessionDocument " \o IF ((SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ArchiveSessionDocument " \o IF ((BOOLEAN) # {} /\ (SessionArchiveRuntimeObservationValues) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverSessionInstructionState " \o IF ((InputSamples_RecoverSessionInstructionState_entry_sequence) # {} /\ (InputSamples_RecoverSessionInstructionState_target_generation) # {} /\ (InstructionTargetOwnerValues) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverSessionInstructionTarget " \o IF ((MapStringInstructionEffectValues) # {} /\ (MapStringStringValues) # {} /\ (MapStringU64Values) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverSessionInstructionEffective " \o IF ((InputSamples_RecoverSessionInstructionEffective_generation) # {} /\ (InputSamples_RecoverSessionInstructionEffective_last_entry_sequence) # {} /\ (MapStringInstructionEffectValues) # {} /\ (MapStringStringValues) # {} /\ (MapStringU64Values) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordInstructionTarget " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (MapStringInstructionEffectValues) # {} /\ (MapStringStringValues) # {} /\ (MapStringU64Values) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SetSessionInstruction " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (InputSamples_SetSessionInstruction_body_bytes) # {} /\ (InstructionEffectValues) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RebindInstructionOwner " \o IF ((BOOLEAN) # {} /\ (InstructionTargetOwnerValues) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReleaseInstructionTarget " \o IF ((SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRunStartInstructions " \o IF ((InstructionLoweringValues) # {} /\ (InstructionRunStartValues) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AuthorizeInstructionFold " \o IF ((BOOLEAN) # {} /\ (InstructionLoweringValues) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverSessionActivationBodies " \o IF ((MapStringActivationHeadOriginValues) # {} /\ (MapStringU64Values) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AuthorizeActivationBodyRetirement " \o IF ((SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverSessionGuidance " \o IF ((InputSamples_RecoverSessionGuidance_records) # {} /\ (MapStringGuidanceStatusValues) # {} /\ (MapStringOptionStringValues) # {} /\ (MapStringStringValues) # {} /\ (MapStringU64Values) # {} /\ (SessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveGuidanceAtBuild " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (GuidanceBuildRoadValues) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:GiveGuidanceAtRunStart " \o IF ((GuidanceBuildRoadValues) # {} /\ (InstructionRunStartValues) # {} /\ (OptionStringValues) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:FoldGuidance " \o IF ((SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CarryGuidanceAtFork " \o IF ((BOOLEAN) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReplaceGuidancePrompt " \o IF ((BOOLEAN) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CloseGuidanceAtRunStart " \o IF ((GuidanceBuildRoadValues) # {} /\ (InstructionRunStartValues) # {} /\ (SessionIdValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_MarkSessionInitialTurnPendingInactiveOrPending(session_id) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_first_turn_phase) /\ (IF ((session_first_turn_phase)[session_id] = "Inactive") THEN TRUE ELSE (session_id \in DOMAIN session_first_turn_phase))) /\ (IF ((session_first_turn_phase)[session_id] = "Inactive") THEN TRUE ELSE ((session_first_turn_phase)[session_id] = "Pending")))

GuardEnabled_MarkSessionInitialTurnPendingConsumed(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_first_turn_phase) /\ ((session_first_turn_phase)[session_id] = "Consumed"))

GuardEnabled_StartSessionInitialTurnPending(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_first_turn_phase) /\ ((session_first_turn_phase)[session_id] = "Pending"))

GuardEnabled_StartSessionInitialTurnInactive(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_first_turn_phase) /\ ((session_first_turn_phase)[session_id] = "Inactive"))

GuardEnabled_StartSessionInitialTurnConsumed(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_first_turn_phase) /\ ((session_first_turn_phase)[session_id] = "Consumed"))

GuardEnabled_ResolveSessionFirstTurnOverridesAllowed(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_first_turn_phase) /\ phase_allows_initial_turn_overrides((session_first_turn_phase)[session_id]))

GuardEnabled_ResolveSessionFirstTurnOverridesDenied(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_first_turn_phase) /\ (phase_allows_initial_turn_overrides((session_first_turn_phase)[session_id]) = FALSE))

GuardEnabled_StageSessionInitialPromptStore(session_id, prompt_has_content) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_first_turn_phase) /\ should_store_initial_prompt((session_first_turn_phase)[session_id], prompt_has_content))

GuardEnabled_StageSessionInitialPromptClear(session_id, prompt_has_content) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_first_turn_phase) /\ (should_store_initial_prompt((session_first_turn_phase)[session_id], prompt_has_content) = FALSE))

GuardEnabled_StageSessionToolResults(session_id) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_first_turn_phase) /\ (IF ((session_first_turn_phase)[session_id] = "Inactive") THEN TRUE ELSE ((session_id \in DOMAIN session_first_turn_phase) /\ (IF ((session_first_turn_phase)[session_id] = "Pending") THEN TRUE ELSE (session_id \in DOMAIN session_first_turn_phase))))) /\ (IF ((session_first_turn_phase)[session_id] = "Inactive") THEN TRUE ELSE (IF ((session_first_turn_phase)[session_id] = "Pending") THEN TRUE ELSE ((session_first_turn_phase)[session_id] = "Consumed"))))

GuardEnabled_ConsumeSessionDeferredInputsPending(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_first_turn_phase) /\ ((session_first_turn_phase)[session_id] = "Pending"))

GuardEnabled_ConsumeSessionDeferredInputsInactive(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_first_turn_phase) /\ ((session_first_turn_phase)[session_id] = "Inactive"))

GuardEnabled_ConsumeSessionDeferredInputsConsumed(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_first_turn_phase) /\ ((session_first_turn_phase)[session_id] = "Consumed"))

GuardEnabled_RestoreSessionConsumedInputs(restore_first_turn_pending) ==
    /\ phase = "Ready"
    /\ restore_first_turn_pending

GuardEnabled_RestoreSessionConsumedInputsNoPhaseRollback(restore_first_turn_pending) ==
    /\ phase = "Ready"
    /\ (restore_first_turn_pending = FALSE)

GuardEnabled_RecoverSessionFirstTurnPhase(arg_phase) ==
    /\ phase = "Ready"
    /\ (IF (arg_phase = "Inactive") THEN TRUE ELSE (IF (arg_phase = "Pending") THEN TRUE ELSE (arg_phase = "Consumed")))

GuardEnabled_ResolveRealtimeItemObservedDiscardedAssistant(role, response_discarded) ==
    /\ phase = "Ready"
    /\ ((role = "Assistant") /\ response_discarded)

GuardEnabled_ResolveRealtimeItemObservedPresent(role, response_discarded) ==
    /\ phase = "Ready"
    /\ (IF (role # "Assistant") THEN TRUE ELSE (response_discarded = FALSE))

GuardEnabled_ResolveRealtimeItemSkipped ==
    /\ phase = "Ready"

GuardEnabled_ResolveRealtimeUserTranscriptFinalEmpty(text_present) ==
    /\ phase = "Ready"
    /\ (text_present = FALSE)

GuardEnabled_ResolveRealtimeUserTranscriptFinalStore(text_present, segment_empty) ==
    /\ phase = "Ready"
    /\ (text_present /\ segment_empty)

GuardEnabled_ResolveRealtimeUserTranscriptFinalReplayOrConflict(text_present, segment_empty) ==
    /\ phase = "Ready"
    /\ (text_present /\ (segment_empty = FALSE))

GuardEnabled_ResolveRealtimeUserContentIdentityInvalid(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present) ==
    /\ phase = "Ready"
    /\ (IF (identity_fields_valid = FALSE) THEN TRUE ELSE ((key_tombstoned = FALSE) /\ predecessor_materialized /\ (existing_identity_present = FALSE) /\ target_item_id_available /\ reducer_commit_proof_required /\ (reducer_commit_proof_present = FALSE)))

GuardEnabled_ResolveRealtimeUserContentIdentityUnmaterializedPredecessor(identity_fields_valid, key_tombstoned, predecessor_materialized) ==
    /\ phase = "Ready"
    /\ (identity_fields_valid /\ (key_tombstoned = FALSE) /\ (predecessor_materialized = FALSE))

GuardEnabled_ResolveRealtimeUserContentIdentityConflict(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available) ==
    /\ phase = "Ready"
    /\ (identity_fields_valid /\ (IF key_tombstoned THEN TRUE ELSE (predecessor_materialized /\ (IF (existing_identity_present /\ (existing_payload_matches = FALSE)) THEN TRUE ELSE ((existing_identity_present = FALSE) /\ (target_item_id_available = FALSE))))))

GuardEnabled_ResolveRealtimeUserContentIdentityReplay(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches) ==
    /\ phase = "Ready"
    /\ (identity_fields_valid /\ (key_tombstoned = FALSE) /\ predecessor_materialized /\ existing_identity_present /\ existing_payload_matches)

GuardEnabled_ResolveRealtimeUserContentIdentityCommitNew(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present) ==
    /\ phase = "Ready"
    /\ (identity_fields_valid /\ (key_tombstoned = FALSE) /\ predecessor_materialized /\ (existing_identity_present = FALSE) /\ target_item_id_available /\ (IF (reducer_commit_proof_required = FALSE) THEN TRUE ELSE reducer_commit_proof_present))

GuardEnabled_ResolveRealtimeUserContentBlobStageNew(pending_present) ==
    /\ phase = "Ready"
    /\ (pending_present = FALSE)

GuardEnabled_ResolveRealtimeUserContentBlobStageReuseExact(pending_present, pending_matches_request) ==
    /\ phase = "Ready"
    /\ (pending_present /\ pending_matches_request)

GuardEnabled_ResolveRealtimeUserContentBlobStageRejectOccupied(pending_present, pending_matches_request) ==
    /\ phase = "Ready"
    /\ (pending_present /\ (pending_matches_request = FALSE))

GuardEnabled_ResolveRealtimeUserContentBlobRecoveryNone(pending_present) ==
    /\ phase = "Ready"
    /\ (pending_present = FALSE)

GuardEnabled_ResolveRealtimeUserContentBlobRecoveryExact(pending_present, request_matches_pending) ==
    /\ phase = "Ready"
    /\ (pending_present /\ request_matches_pending)

GuardEnabled_ResolveRealtimeUserContentBlobRecoveryCommitVerified(pending_present, request_matches_pending, pending_blob_valid) ==
    /\ phase = "Ready"
    /\ (pending_present /\ (request_matches_pending = FALSE) /\ pending_blob_valid)

GuardEnabled_ResolveRealtimeUserContentBlobRecoveryClearInvalid(pending_present, request_matches_pending, pending_blob_valid) ==
    /\ phase = "Ready"
    /\ (pending_present /\ (request_matches_pending = FALSE) /\ (pending_blob_valid = FALSE))

GuardEnabled_ResolveRealtimeUserContentBlobFinalizeNone(pending_present) ==
    /\ phase = "Ready"
    /\ (pending_present = FALSE)

GuardEnabled_ResolveRealtimeUserContentBlobFinalizeClearCommitted(pending_present, pending_matches_committed) ==
    /\ phase = "Ready"
    /\ (pending_present /\ pending_matches_committed)

GuardEnabled_ResolveRealtimeUserContentBlobFinalizeRejectMismatch(pending_present, pending_matches_committed) ==
    /\ phase = "Ready"
    /\ (pending_present /\ (pending_matches_committed = FALSE))

GuardEnabled_ResolveRealtimeUserContentFinalEmpty(content_present) ==
    /\ phase = "Ready"
    /\ (content_present = FALSE)

GuardEnabled_ResolveRealtimeUserContentFinalStore(content_present, segment_empty) ==
    /\ phase = "Ready"
    /\ (content_present /\ segment_empty)

GuardEnabled_ResolveRealtimeUserContentFinalReplayOrConflict(content_present, segment_empty) ==
    /\ phase = "Ready"
    /\ (content_present /\ (segment_empty = FALSE))

GuardEnabled_ResolveRealtimeAssistantDeltaInvalidOrDuplicate(response_id_valid, delta_id_present, delta_id_seen) ==
    /\ phase = "Ready"
    /\ (IF (response_id_valid = FALSE) THEN TRUE ELSE realtime_delta_is_duplicate(delta_id_present, delta_id_seen))

GuardEnabled_ResolveRealtimeAssistantDeltaDiscarded(response_id_valid, response_discarded, delta_id_present, delta_id_seen) ==
    /\ phase = "Ready"
    /\ (response_id_valid /\ response_discarded)
    /\ (realtime_delta_is_duplicate(delta_id_present, delta_id_seen) = FALSE)

GuardEnabled_ResolveRealtimeAssistantDeltaLaneConflict(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane) ==
    /\ phase = "Ready"
    /\ (response_id_valid /\ (response_discarded = FALSE) /\ (realtime_delta_is_duplicate(delta_id_present, delta_id_seen) = FALSE) /\ (realtime_lane_accepts(item_has_text, current_lane, requested_lane) = FALSE))

GuardEnabled_ResolveRealtimeAssistantDeltaAccepted(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane) ==
    /\ phase = "Ready"
    /\ (response_id_valid /\ (response_discarded = FALSE) /\ (realtime_delta_is_duplicate(delta_id_present, delta_id_seen) = FALSE) /\ realtime_lane_accepts(item_has_text, current_lane, requested_lane))

GuardEnabled_ResolveRealtimeAssistantReplacementInvalid(response_id_valid) ==
    /\ phase = "Ready"
    /\ (response_id_valid = FALSE)

GuardEnabled_ResolveRealtimeAssistantReplacementDiscarded(response_id_valid, response_discarded) ==
    /\ phase = "Ready"
    /\ (response_id_valid /\ response_discarded)

GuardEnabled_ResolveRealtimeAssistantReplacementLocked(response_id_valid, response_discarded, item_materialized) ==
    /\ phase = "Ready"
    /\ (response_id_valid /\ (response_discarded = FALSE) /\ item_materialized)

GuardEnabled_ResolveRealtimeAssistantReplacementLaneConflict(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane) ==
    /\ phase = "Ready"
    /\ (response_id_valid /\ (response_discarded = FALSE) /\ (item_materialized = FALSE) /\ (realtime_lane_accepts(item_has_text, current_lane, requested_lane) = FALSE))

GuardEnabled_ResolveRealtimeAssistantReplacementAccepted(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane) ==
    /\ phase = "Ready"
    /\ (response_id_valid /\ (response_discarded = FALSE) /\ (item_materialized = FALSE) /\ realtime_lane_accepts(item_has_text, current_lane, requested_lane))

GuardEnabled_ResolveRealtimeAssistantTurnCompletedInvalid(response_id_valid) ==
    /\ phase = "Ready"
    /\ (response_id_valid = FALSE)

GuardEnabled_ResolveRealtimeAssistantTurnCompletedDiscard(response_id_valid, response_discarded, stop_reason) ==
    /\ phase = "Ready"
    /\ (response_id_valid /\ (IF response_discarded THEN TRUE ELSE realtime_stop_reason_discards(stop_reason)))

GuardEnabled_ResolveRealtimeAssistantTurnCompletedToolUse(response_id_valid, response_discarded, stop_reason) ==
    /\ phase = "Ready"
    /\ (response_id_valid /\ (response_discarded = FALSE) /\ realtime_stop_reason_removes_completion(stop_reason))

GuardEnabled_ResolveRealtimeAssistantTurnCompletedRecord(response_id_valid, response_discarded, stop_reason) ==
    /\ phase = "Ready"
    /\ (response_id_valid /\ (response_discarded = FALSE) /\ realtime_stop_reason_records_completion(stop_reason))

GuardEnabled_ResolveRealtimeAssistantPlaybackSnapshot(target_matches, snapshot_present, response_discarded, item_materialized, requested_lane) ==
    /\ phase = "Ready"
    /\ (target_matches /\ snapshot_present /\ (response_discarded = FALSE) /\ (item_materialized = FALSE) /\ (IF (requested_lane = "Spoken") THEN TRUE ELSE (requested_lane = "SpokenUnmeasured")))

GuardEnabled_ResolveRealtimeAssistantTurnInterruptedInvalid(response_id_valid) ==
    /\ phase = "Ready"
    /\ (response_id_valid = FALSE)

GuardEnabled_ResolveRealtimeAssistantTurnInterruptedValid(response_id_valid) ==
    /\ phase = "Ready"
    /\ response_id_valid

GuardEnabled_ResolveRealtimeMaterializeAlreadyDone(item_materialized) ==
    /\ phase = "Ready"
    /\ item_materialized

GuardEnabled_ResolveRealtimeMaterializeWaitForPredecessor(item_materialized, predecessor_materialized) ==
    /\ phase = "Ready"
    /\ ((item_materialized = FALSE) /\ (predecessor_materialized = FALSE))

GuardEnabled_ResolveRealtimeMaterializeSkipped(item_materialized, predecessor_materialized, item_skipped) ==
    /\ phase = "Ready"
    /\ ((item_materialized = FALSE) /\ predecessor_materialized /\ item_skipped)

GuardEnabled_ResolveRealtimeMaterializeWaitForReadyText(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present) ==
    /\ phase = "Ready"
    /\ ((item_materialized = FALSE) /\ predecessor_materialized /\ (item_skipped = FALSE) /\ (IF (item_ready = FALSE) THEN TRUE ELSE (item_text_present = FALSE)))

GuardEnabled_ResolveRealtimeMaterializeUser(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role) ==
    /\ phase = "Ready"
    /\ ((item_materialized = FALSE) /\ predecessor_materialized /\ (item_skipped = FALSE) /\ item_ready /\ item_text_present /\ (role = "User"))

GuardEnabled_ResolveRealtimeMaterializeAssistant(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present) ==
    /\ phase = "Ready"
    /\ ((item_materialized = FALSE) /\ predecessor_materialized /\ (item_skipped = FALSE) /\ item_ready /\ item_text_present /\ (role = "Assistant") /\ response_id_present /\ completion_present)

GuardEnabled_ResolveRealtimeMaterializeAssistantMissingCompletion(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present) ==
    /\ phase = "Ready"
    /\ ((item_materialized = FALSE) /\ predecessor_materialized /\ (item_skipped = FALSE) /\ item_ready /\ item_text_present /\ (role = "Assistant") /\ (IF (response_id_present = FALSE) THEN TRUE ELSE (completion_present = FALSE)))

GuardEnabled_AuthorizeRestoreRealtimeTranscriptState(item_count, first_seen_count, first_seen_unique_count, every_item_has_order_entry, every_order_entry_has_item, all_materialized_predecessor_references_exist, no_self_predecessor_references, causal_graph_acyclic, all_materialized_items_have_materialized_ancestry, all_identity_fields_valid, all_user_content_identity_keys_match, all_user_content_identity_fields_valid, all_user_content_identity_item_ids_unique, all_user_content_identities_reference_materialized_user_items, all_user_content_tombstones_valid, user_content_identities_and_tombstones_disjoint, pending_user_content_blob_fields_valid, pending_user_content_blob_uncommitted, all_delta_ids_valid, all_completion_response_ids_valid, all_discarded_response_ids_valid, all_materialized_items_were_ready_or_skipped, all_assistant_items_have_response_unless_skipped, all_ready_assistant_items_have_completion_or_are_skipped, all_materialized_assistant_completions_consumed, all_completed_assistant_text_items_are_ready_or_materialized_or_skipped, all_discarded_assistant_items_are_skipped_or_materialized) ==
    /\ phase = "Ready"
    /\ ((item_count = first_seen_count) /\ (first_seen_count = first_seen_unique_count) /\ every_item_has_order_entry /\ every_order_entry_has_item /\ all_materialized_predecessor_references_exist /\ no_self_predecessor_references /\ causal_graph_acyclic /\ all_materialized_items_have_materialized_ancestry /\ all_identity_fields_valid /\ all_user_content_identity_keys_match /\ all_user_content_identity_fields_valid /\ all_user_content_identity_item_ids_unique /\ all_user_content_identities_reference_materialized_user_items /\ all_user_content_tombstones_valid /\ user_content_identities_and_tombstones_disjoint /\ pending_user_content_blob_fields_valid /\ pending_user_content_blob_uncommitted /\ all_delta_ids_valid /\ all_completion_response_ids_valid /\ all_discarded_response_ids_valid /\ all_materialized_items_were_ready_or_skipped /\ all_assistant_items_have_response_unless_skipped /\ all_ready_assistant_items_have_completion_or_are_skipped /\ all_materialized_assistant_completions_consumed /\ all_completed_assistant_text_items_are_ready_or_materialized_or_skipped /\ all_discarded_assistant_items_are_skipped_or_materialized)

GuardEnabled_AdmitLiveInteractionTranscript(session_id, channel_id, interaction_id) ==
    /\ phase = "Ready"
    /\ ((channel_id # "") /\ (interaction_id # "") /\ ~((session_id \in DOMAIN session_live_interaction_id)))

GuardEnabled_StageLiveProvisionalUserTranscript(session_id, channel_id, interaction_id, provisional_has_content) ==
    /\ phase = "Ready"
    /\ ((provisional_has_content = TRUE) /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_transcript_reconciliation) THEN Some((IF session_id \in DOMAIN session_live_transcript_reconciliation THEN session_live_transcript_reconciliation[session_id] ELSE "None")) ELSE None) = Some("Provisional")) /\ ((IF (session_id \in DOMAIN session_live_provisional_transcript_present) THEN Some((IF session_id \in DOMAIN session_live_provisional_transcript_present THEN session_live_provisional_transcript_present[session_id] ELSE FALSE)) ELSE None) = Some(FALSE)))

GuardEnabled_ReconcileLiveFinalUserTranscript(session_id, channel_id, interaction_id, reconciliation) ==
    /\ phase = "Ready"
    /\ ((IF (reconciliation = "Committed") THEN TRUE ELSE (reconciliation = "Missing")) /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_transcript_reconciliation) THEN Some((IF session_id \in DOMAIN session_live_transcript_reconciliation THEN session_live_transcript_reconciliation[session_id] ELSE "None")) ELSE None) = Some("Provisional")) /\ (IF ((reconciliation = "Committed") /\ ((IF (session_id \in DOMAIN session_live_provisional_transcript_present) THEN Some((IF session_id \in DOMAIN session_live_provisional_transcript_present THEN session_live_provisional_transcript_present[session_id] ELSE FALSE)) ELSE None) = Some(TRUE))) THEN TRUE ELSE (reconciliation # "Committed")))

GuardEnabled_CompleteLiveInteractionTranscript(session_id, channel_id, interaction_id) ==
    /\ phase = "Ready"
    /\ (((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ (IF ((IF (session_id \in DOMAIN session_live_transcript_reconciliation) THEN Some((IF session_id \in DOMAIN session_live_transcript_reconciliation THEN session_live_transcript_reconciliation[session_id] ELSE "None")) ELSE None) # Some("Provisional")) THEN TRUE ELSE ((IF (session_id \in DOMAIN session_live_provisional_transcript_present) THEN Some((IF session_id \in DOMAIN session_live_provisional_transcript_present THEN session_live_provisional_transcript_present[session_id] ELSE FALSE)) ELSE None) = Some(FALSE))) /\ ~((session_id \in DOMAIN session_live_assistant_playback_response_id)))

GuardEnabled_AdmitLiveAssistantPlaybackTarget(session_id, channel_id, interaction_id, response_id, item_id) ==
    /\ phase = "Ready"
    /\ ((response_id # "") /\ (item_id # "") /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ~((session_id \in DOMAIN session_live_assistant_playback_response_id)))

GuardEnabled_RecoverLiveAssistantPlaybackTarget(session_id, channel_id, interaction_id, response_id, item_id) ==
    /\ phase = "Ready"
    /\ ((channel_id # "") /\ (interaction_id # "") /\ (response_id # "") /\ (item_id # "") /\ ~((session_id \in DOMAIN session_live_interaction_id)) /\ ~((session_id \in DOMAIN session_live_assistant_playback_response_id)))

GuardEnabled_ResolveLiveAssistantPlaybackOnChannelClose(session_id, channel_id, interaction_id, response_id, item_id, content_index) ==
    /\ phase = "Ready"
    /\ (((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_response_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_response_id THEN session_live_assistant_playback_response_id[session_id] ELSE "None")) ELSE None) = Some(response_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_item_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_item_id THEN session_live_assistant_playback_item_id[session_id] ELSE "None")) ELSE None) = Some(item_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_content_index) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_content_index THEN session_live_assistant_playback_content_index[session_id] ELSE 0)) ELSE None) = Some(content_index)))

GuardEnabled_ObserveLiveAssistantPlaybackSnapshot(session_id, channel_id, interaction_id, response_id, item_id, content_index, snapshot_chars, snapshot_digest, canonical_chars, canonical_digest, prefix_matches_snapshot, observation_only) ==
    /\ phase = "Ready"
    /\ ((snapshot_chars > 0) /\ (snapshot_digest # "") /\ (IF (observation_only /\ (canonical_chars = 0) /\ (canonical_digest = "") /\ ~(prefix_matches_snapshot)) THEN TRUE ELSE (~(observation_only) /\ prefix_matches_snapshot /\ (canonical_chars <= snapshot_chars) /\ (canonical_digest # ""))) /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_response_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_response_id THEN session_live_assistant_playback_response_id[session_id] ELSE "None")) ELSE None) = Some(response_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_item_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_item_id THEN session_live_assistant_playback_item_id[session_id] ELSE "None")) ELSE None) = Some(item_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_content_index) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_content_index THEN session_live_assistant_playback_content_index[session_id] ELSE 0)) ELSE None) = Some(content_index)) /\ ~((session_id \in DOMAIN session_live_assistant_terminal_observation)))

GuardEnabled_ObserveLiveAssistantPlaybackFinalPendingTerminal(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative) ==
    /\ phase = "Ready"
    /\ ((authoritative_assistant_chars > 0) /\ (authoritative_text_digest # "") /\ (pending_terminal_observation = "Unmeasured") /\ (pending_reported_prefix_chars = 0) /\ (pending_reported_prefix_digest = "") /\ (reported_prefix_matches_authoritative = FALSE) /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_response_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_response_id THEN session_live_assistant_playback_response_id[session_id] ELSE "None")) ELSE None) = Some(response_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_item_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_item_id THEN session_live_assistant_playback_item_id[session_id] ELSE "None")) ELSE None) = Some(item_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_content_index) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_content_index THEN session_live_assistant_playback_content_index[session_id] ELSE 0)) ELSE None) = Some(content_index)) /\ ~((session_id \in DOMAIN session_live_assistant_final_digest)) /\ ~((session_id \in DOMAIN session_live_assistant_terminal_observation)))

GuardEnabled_RecoverLiveAssistantPlaybackFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest) ==
    /\ phase = "Ready"
    /\ ((authoritative_assistant_chars > 0) /\ (authoritative_text_digest # "") /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_response_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_response_id THEN session_live_assistant_playback_response_id[session_id] ELSE "None")) ELSE None) = Some(response_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_item_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_item_id THEN session_live_assistant_playback_item_id[session_id] ELSE "None")) ELSE None) = Some(item_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_content_index) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_content_index THEN session_live_assistant_playback_content_index[session_id] ELSE 0)) ELSE None) = Some(content_index)) /\ ~((session_id \in DOMAIN session_live_assistant_final_digest)))

GuardEnabled_ObserveLiveAssistantPlaybackTerminalPendingFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative) ==
    /\ phase = "Ready"
    /\ ((IF (observation = "PlaybackComplete") THEN TRUE ELSE (observation = "ReportedPrefix")) /\ (IF ((observation = "PlaybackComplete") /\ (reported_prefix_chars = 0) /\ (reported_prefix_digest = "")) THEN TRUE ELSE ((observation = "ReportedPrefix") /\ (reported_prefix_digest # ""))) /\ (reported_prefix_matches_authoritative = FALSE) /\ (authoritative_assistant_chars = 0) /\ (authoritative_text_digest = "") /\ (authoritative_assistant_final = FALSE) /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_response_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_response_id THEN session_live_assistant_playback_response_id[session_id] ELSE "None")) ELSE None) = Some(response_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_item_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_item_id THEN session_live_assistant_playback_item_id[session_id] ELSE "None")) ELSE None) = Some(item_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_content_index) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_content_index THEN session_live_assistant_playback_content_index[session_id] ELSE 0)) ELSE None) = Some(content_index)) /\ ~((session_id \in DOMAIN session_live_assistant_final_digest)) /\ ~((session_id \in DOMAIN session_live_assistant_terminal_observation)))

GuardEnabled_RecoverLiveAssistantPlaybackTerminal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest) ==
    /\ phase = "Ready"
    /\ ((IF (observation = "PlaybackComplete") THEN TRUE ELSE (observation = "ReportedPrefix")) /\ (IF ((observation = "PlaybackComplete") /\ (reported_prefix_chars = 0) /\ (reported_prefix_digest = "")) THEN TRUE ELSE ((observation = "ReportedPrefix") /\ (reported_prefix_digest # ""))) /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_response_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_response_id THEN session_live_assistant_playback_response_id[session_id] ELSE "None")) ELSE None) = Some(response_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_item_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_item_id THEN session_live_assistant_playback_item_id[session_id] ELSE "None")) ELSE None) = Some(item_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_content_index) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_content_index THEN session_live_assistant_playback_content_index[session_id] ELSE 0)) ELSE None) = Some(content_index)) /\ ~((session_id \in DOMAIN session_live_assistant_terminal_observation)))

GuardEnabled_ObserveLiveAssistantPlaybackFinalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative) ==
    /\ phase = "Ready"
    /\ ((authoritative_assistant_chars > 0) /\ (authoritative_text_digest # "") /\ (reported_prefix_matches_authoritative = FALSE) /\ (pending_terminal_observation = "PlaybackComplete") /\ (pending_reported_prefix_chars = 0) /\ (pending_reported_prefix_digest = "") /\ ((IF (session_id \in DOMAIN session_live_assistant_terminal_observation) THEN Some((IF session_id \in DOMAIN session_live_assistant_terminal_observation THEN session_live_assistant_terminal_observation[session_id] ELSE "None")) ELSE None) = Some("PlaybackComplete")) /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_response_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_response_id THEN session_live_assistant_playback_response_id[session_id] ELSE "None")) ELSE None) = Some(response_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_item_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_item_id THEN session_live_assistant_playback_item_id[session_id] ELSE "None")) ELSE None) = Some(item_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_content_index) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_content_index THEN session_live_assistant_playback_content_index[session_id] ELSE 0)) ELSE None) = Some(content_index)) /\ ~((session_id \in DOMAIN session_live_assistant_final_digest)))

GuardEnabled_ObserveLiveAssistantPlaybackFinalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative) ==
    /\ phase = "Ready"
    /\ ((authoritative_assistant_chars > 0) /\ (authoritative_text_digest # "") /\ (reported_prefix_matches_authoritative = TRUE) /\ (pending_terminal_observation = "ReportedPrefix") /\ (pending_reported_prefix_digest # "") /\ (pending_reported_prefix_chars <= authoritative_assistant_chars) /\ ((IF (session_id \in DOMAIN session_live_assistant_terminal_observation) THEN Some((IF session_id \in DOMAIN session_live_assistant_terminal_observation THEN session_live_assistant_terminal_observation[session_id] ELSE "None")) ELSE None) = Some("ReportedPrefix")) /\ ((IF (session_id \in DOMAIN session_live_assistant_terminal_prefix_digest) THEN Some((IF session_id \in DOMAIN session_live_assistant_terminal_prefix_digest THEN session_live_assistant_terminal_prefix_digest[session_id] ELSE "None")) ELSE None) = Some(pending_reported_prefix_digest)) /\ ((IF (session_id \in DOMAIN session_live_assistant_terminal_prefix_chars) THEN Some((IF session_id \in DOMAIN session_live_assistant_terminal_prefix_chars THEN session_live_assistant_terminal_prefix_chars[session_id] ELSE 0)) ELSE None) = Some(pending_reported_prefix_chars)) /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_response_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_response_id THEN session_live_assistant_playback_response_id[session_id] ELSE "None")) ELSE None) = Some(response_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_item_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_item_id THEN session_live_assistant_playback_item_id[session_id] ELSE "None")) ELSE None) = Some(item_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_content_index) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_content_index THEN session_live_assistant_playback_content_index[session_id] ELSE 0)) ELSE None) = Some(content_index)) /\ ~((session_id \in DOMAIN session_live_assistant_final_digest)))

GuardEnabled_ObserveLiveAssistantPlaybackTerminalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative) ==
    /\ phase = "Ready"
    /\ ((observation = "PlaybackComplete") /\ (reported_prefix_chars = 0) /\ (reported_prefix_digest = "") /\ (reported_prefix_matches_authoritative = FALSE) /\ (authoritative_assistant_final = TRUE) /\ (authoritative_assistant_chars > 0) /\ (authoritative_text_digest # "") /\ ((IF (session_id \in DOMAIN session_live_assistant_final_chars) THEN Some((IF session_id \in DOMAIN session_live_assistant_final_chars THEN session_live_assistant_final_chars[session_id] ELSE 0)) ELSE None) = Some(authoritative_assistant_chars)) /\ ((IF (session_id \in DOMAIN session_live_assistant_final_digest) THEN Some((IF session_id \in DOMAIN session_live_assistant_final_digest THEN session_live_assistant_final_digest[session_id] ELSE "None")) ELSE None) = Some(authoritative_text_digest)) /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_response_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_response_id THEN session_live_assistant_playback_response_id[session_id] ELSE "None")) ELSE None) = Some(response_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_item_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_item_id THEN session_live_assistant_playback_item_id[session_id] ELSE "None")) ELSE None) = Some(item_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_content_index) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_content_index THEN session_live_assistant_playback_content_index[session_id] ELSE 0)) ELSE None) = Some(content_index)) /\ ~((session_id \in DOMAIN session_live_assistant_terminal_observation)))

GuardEnabled_ObserveLiveAssistantPlaybackTerminalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative) ==
    /\ phase = "Ready"
    /\ ((observation = "ReportedPrefix") /\ (reported_prefix_digest # "") /\ (reported_prefix_matches_authoritative = TRUE) /\ (authoritative_assistant_final = TRUE) /\ (authoritative_text_digest # "") /\ (reported_prefix_chars <= authoritative_assistant_chars) /\ ((IF (session_id \in DOMAIN session_live_assistant_final_chars) THEN Some((IF session_id \in DOMAIN session_live_assistant_final_chars THEN session_live_assistant_final_chars[session_id] ELSE 0)) ELSE None) = Some(authoritative_assistant_chars)) /\ ((IF (session_id \in DOMAIN session_live_assistant_final_digest) THEN Some((IF session_id \in DOMAIN session_live_assistant_final_digest THEN session_live_assistant_final_digest[session_id] ELSE "None")) ELSE None) = Some(authoritative_text_digest)) /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_response_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_response_id THEN session_live_assistant_playback_response_id[session_id] ELSE "None")) ELSE None) = Some(response_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_item_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_item_id THEN session_live_assistant_playback_item_id[session_id] ELSE "None")) ELSE None) = Some(item_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_content_index) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_content_index THEN session_live_assistant_playback_content_index[session_id] ELSE 0)) ELSE None) = Some(content_index)) /\ ~((session_id \in DOMAIN session_live_assistant_terminal_observation)))

GuardEnabled_ObserveLiveAssistantPlaybackUnmeasured(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative) ==
    /\ phase = "Ready"
    /\ ((observation = "Unmeasured") /\ (reported_prefix_chars = 0) /\ (reported_prefix_digest = "") /\ (reported_prefix_matches_authoritative = FALSE) /\ (IF ((authoritative_assistant_final = FALSE) /\ (authoritative_assistant_chars = 0) /\ (authoritative_text_digest = "") /\ ~((session_id \in DOMAIN session_live_assistant_final_digest))) THEN TRUE ELSE ((authoritative_assistant_final = TRUE) /\ (authoritative_assistant_chars > 0) /\ (authoritative_text_digest # "") /\ ((IF (session_id \in DOMAIN session_live_assistant_final_chars) THEN Some((IF session_id \in DOMAIN session_live_assistant_final_chars THEN session_live_assistant_final_chars[session_id] ELSE 0)) ELSE None) = Some(authoritative_assistant_chars)) /\ ((IF (session_id \in DOMAIN session_live_assistant_final_digest) THEN Some((IF session_id \in DOMAIN session_live_assistant_final_digest THEN session_live_assistant_final_digest[session_id] ELSE "None")) ELSE None) = Some(authoritative_text_digest)))) /\ ((IF (session_id \in DOMAIN session_live_channel_id) THEN Some((IF session_id \in DOMAIN session_live_channel_id THEN session_live_channel_id[session_id] ELSE "None")) ELSE None) = Some(channel_id)) /\ ((IF (session_id \in DOMAIN session_live_interaction_id) THEN Some((IF session_id \in DOMAIN session_live_interaction_id THEN session_live_interaction_id[session_id] ELSE "None")) ELSE None) = Some(interaction_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_response_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_response_id THEN session_live_assistant_playback_response_id[session_id] ELSE "None")) ELSE None) = Some(response_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_item_id) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_item_id THEN session_live_assistant_playback_item_id[session_id] ELSE "None")) ELSE None) = Some(item_id)) /\ ((IF (session_id \in DOMAIN session_live_assistant_playback_content_index) THEN Some((IF session_id \in DOMAIN session_live_assistant_playback_content_index THEN session_live_assistant_playback_content_index[session_id] ELSE 0)) ELSE None) = Some(content_index)) /\ ~((session_id \in DOMAIN session_live_assistant_terminal_observation)))

GuardEnabled_ClassifyLiveContextCommittedRow(canonical_row_sequence, content_digest, store_commit_authority) ==
    /\ phase = "Ready"
    /\ ((canonical_row_sequence > 0) /\ (content_digest # "") /\ (store_commit_authority # ""))

GuardEnabled_AuthorizeSessionMetadataPersist(schema_version, model_present) ==
    /\ phase = "Ready"
    /\ ((schema_version > 0) /\ (model_present = TRUE))

GuardEnabled_AuthorizeSessionBuildStatePersist(mob_tool_authority_context_present, mob_tool_authority_context_generated) ==
    /\ phase = "Ready"
    /\ (IF (mob_tool_authority_context_present = FALSE) THEN TRUE ELSE (mob_tool_authority_context_generated = TRUE))

GuardEnabled_RestoreSessionBuildState ==
    /\ phase = "Ready"

GuardEnabled_ResolvePendingContinuationWithBoundary(session_tail, staged_tool_result_count) ==
    /\ phase = "Ready"
    /\ has_effective_pending_boundary(session_tail, staged_tool_result_count)

GuardEnabled_ResolvePendingContinuationWithoutBoundary(session_tail, staged_tool_result_count) ==
    /\ phase = "Ready"
    /\ (has_effective_pending_boundary(session_tail, staged_tool_result_count) = FALSE)

GuardEnabled_AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present) ==
    /\ phase = "Ready"
    /\ resume_reject_provider_requires_model(provider_override_present, model_override_present)

GuardEnabled_AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ phase = "Ready"
    /\ ((resume_reject_provider_requires_model(provider_override_present, model_override_present) = FALSE) /\ resume_reject_build_only_after_first_turn(has_build_only_overrides, first_turn_phase))

GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ phase = "Ready"
    /\ (resume_overrides_admissible(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase) /\ resume_provider_recompute_from_model(model_override_present, provider_override_present) /\ (self_hosted_server_override_present = FALSE))

GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ phase = "Ready"
    /\ (resume_overrides_admissible(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase) /\ resume_provider_recompute_from_model(model_override_present, provider_override_present) /\ self_hosted_server_override_present)

GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ phase = "Ready"
    /\ (resume_overrides_admissible(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase) /\ (resume_provider_recompute_from_model(model_override_present, provider_override_present) = FALSE) /\ provider_override_present /\ (self_hosted_server_override_present = FALSE))

GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ phase = "Ready"
    /\ (resume_overrides_admissible(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase) /\ (resume_provider_recompute_from_model(model_override_present, provider_override_present) = FALSE) /\ provider_override_present /\ self_hosted_server_override_present)

GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStored(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ phase = "Ready"
    /\ (resume_overrides_admissible(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase) /\ (resume_provider_recompute_from_model(model_override_present, provider_override_present) = FALSE) /\ (provider_override_present = FALSE) /\ (self_hosted_server_override_present = FALSE))

GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ phase = "Ready"
    /\ (resume_overrides_admissible(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase) /\ (resume_provider_recompute_from_model(model_override_present, provider_override_present) = FALSE) /\ (provider_override_present = FALSE) /\ self_hosted_server_override_present)

GuardEnabled_ClassifyLiveSessionAuthorityLive(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived) ==
    /\ phase = "Ready"
    /\ ((stored_transcript_diverged = FALSE) /\ (live_has_uncommitted_transcript = FALSE) /\ (stored_is_archived = FALSE))

GuardEnabled_ClassifyLiveSessionAuthorityDurableArchived(stored_is_archived) ==
    /\ phase = "Ready"
    /\ (stored_is_archived = TRUE)

GuardEnabled_ClassifyLiveSessionAuthorityDurableUncommitted(live_has_uncommitted_transcript, stored_is_archived) ==
    /\ phase = "Ready"
    /\ ((stored_is_archived = FALSE) /\ (live_has_uncommitted_transcript = TRUE))

GuardEnabled_ClassifyLiveSessionAuthorityDurableRevision(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived) ==
    /\ phase = "Ready"
    /\ ((stored_is_archived = FALSE) /\ (live_has_uncommitted_transcript = FALSE) /\ (stored_transcript_diverged = TRUE))

GuardEnabled_RecoverSessionFromStoreAuthorized(has_metadata, has_build_state, runtime_projection_quarantined) ==
    /\ phase = "Ready"
    /\ store_projection_can_recover_authority(has_metadata, has_build_state, runtime_projection_quarantined)

GuardEnabled_RecoverSessionFromStoreUnrecoverable(has_metadata, has_build_state, runtime_projection_quarantined) ==
    /\ phase = "Ready"
    /\ (store_projection_can_recover_authority(has_metadata, has_build_state, runtime_projection_quarantined) = FALSE)

GuardEnabled_ClassifyDurableTailCompleted(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor) ==
    /\ phase = "Ready"
    /\ ((IF (relation = "VerifiedStrictDescendant") THEN TRUE ELSE (relation = "VerifiedRewriteDescendant")) /\ (run_id_cardinality = "SingleRunId") /\ (terminal_stop_reason = "EndTurn") /\ (dangling_tool_use_count = 0) /\ (orphan_tool_result_count = 0) /\ (messages_after_terminal = FALSE) /\ (run_cursor = "Absent"))

GuardEnabled_ClassifyDurableTailRepairable(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open) ==
    /\ phase = "Ready"
    /\ ((IF (relation = "VerifiedStrictDescendant") THEN TRUE ELSE (relation = "VerifiedRewriteDescendant")) /\ (IF (run_id_cardinality = "SingleRunId") THEN TRUE ELSE ((run_id_cardinality = "NoRunRows") /\ (terminal_stop_reason = "Absent") /\ (IF (relation = "VerifiedStrictDescendant") THEN TRUE ELSE (run_cursor = "Agrees")))) /\ (dangling_tool_use_count = 0) /\ (orphan_tool_result_count = 0) /\ (messages_after_terminal = FALSE) /\ (IF (terminal_stop_reason = "ToolUse") THEN TRUE ELSE (terminal_stop_reason = "Absent")) /\ (IF (run_cursor = "Absent") THEN TRUE ELSE ((run_cursor = "Agrees") /\ (cursor_inputs_open = FALSE))))

GuardEnabled_ClassifyDurableTailContinuable(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open) ==
    /\ phase = "Ready"
    /\ ((IF (relation = "VerifiedStrictDescendant") THEN TRUE ELSE (relation = "VerifiedRewriteDescendant")) /\ (IF (run_id_cardinality = "SingleRunId") THEN TRUE ELSE ((run_id_cardinality = "NoRunRows") /\ (terminal_stop_reason = "Absent") /\ (IF (relation = "VerifiedStrictDescendant") THEN TRUE ELSE (run_cursor = "Agrees")))) /\ (dangling_tool_use_count = 0) /\ (orphan_tool_result_count = 0) /\ (messages_after_terminal = FALSE) /\ (IF (terminal_stop_reason = "ToolUse") THEN TRUE ELSE (terminal_stop_reason = "Absent")) /\ (run_cursor = "Agrees") /\ (cursor_inputs_open = TRUE))

GuardEnabled_ClassifyDurableTailAmbiguous(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor) ==
    /\ phase = "Ready"
    /\ (IF ((relation # "VerifiedStrictDescendant") /\ (relation # "VerifiedRewriteDescendant")) THEN TRUE ELSE (IF ~((IF (run_id_cardinality = "SingleRunId") THEN TRUE ELSE ((run_id_cardinality = "NoRunRows") /\ (terminal_stop_reason = "Absent") /\ (IF (relation = "VerifiedStrictDescendant") THEN TRUE ELSE (run_cursor = "Agrees"))))) THEN TRUE ELSE (IF (orphan_tool_result_count # 0) THEN TRUE ELSE (IF (messages_after_terminal = TRUE) THEN TRUE ELSE (IF (terminal_stop_reason = "Other") THEN TRUE ELSE (IF (dangling_tool_use_count # 0) THEN TRUE ELSE (IF (run_cursor = "Disagrees") THEN TRUE ELSE ((terminal_stop_reason = "EndTurn") /\ (run_cursor # "Absent")))))))))

GuardEnabled_ResolveRuntimeCheckpointProjectionActive(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_lifecycle_terminal) /\ ((session_lifecycle_terminal)[session_id] = "Active"))

GuardEnabled_ResolveRuntimeCheckpointProjectionArchived(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_lifecycle_terminal) /\ ((session_lifecycle_terminal)[session_id] = "Archived"))

GuardEnabled_ResolveSessionDocumentLifecycleMergeArchivedAbsorbing(authority_archived, candidate_archived) ==
    /\ phase = "Ready"
    /\ (IF (authority_archived = TRUE) THEN TRUE ELSE (candidate_archived = TRUE))

GuardEnabled_ResolveSessionDocumentLifecycleMergeAuthority(authority_archived, candidate_archived) ==
    /\ phase = "Ready"
    /\ ((authority_archived = FALSE) /\ (candidate_archived = FALSE))

GuardEnabled_ApplyPendingToolResults ==
    /\ phase = "Ready"

GuardEnabled_TranscriptEditFork(fork_or_rewrite_directive) ==
    /\ phase = "Ready"
    /\ (fork_or_rewrite_directive = "Fork")

GuardEnabled_TranscriptEditRewrite(fork_or_rewrite_directive) ==
    /\ phase = "Ready"
    /\ (fork_or_rewrite_directive = "Rewrite")

GuardEnabled_RecoverSessionLifecycleTerminal(terminal) ==
    /\ phase = "Ready"
    /\ (IF (terminal = "Active") THEN TRUE ELSE (terminal = "Archived"))

GuardEnabled_ReviveArchivedSessionDocument(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_lifecycle_terminal) /\ ((session_lifecycle_terminal)[session_id] = "Archived"))

GuardEnabled_ArchiveSessionDocumentActive(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_lifecycle_terminal) /\ ((session_lifecycle_terminal)[session_id] = "Active"))

GuardEnabled_ArchiveSessionDocumentAlreadyArchived(session_id, runtime_observation) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_lifecycle_terminal) /\ ((session_lifecycle_terminal)[session_id] = "Archived"))
    /\ (runtime_observation # "RetirementRequired")

GuardEnabled_ArchiveSessionDocumentCompleteRetire(session_id, runtime_observation) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_lifecycle_terminal) /\ ((session_lifecycle_terminal)[session_id] = "Archived"))
    /\ (runtime_observation = "RetirementRequired")

GuardEnabled_RecoverSessionInstructionState(owner, owner_mob, target_generation) ==
    /\ phase = "Ready"
    /\ ((IF (owner # "Unowned") THEN TRUE ELSE (target_generation = 0)) /\ (IF ((owner = "Mob") /\ (owner_mob # "")) THEN TRUE ELSE ((owner # "Mob") /\ (owner_mob = ""))))

GuardEnabled_RecoverSessionInstructionTarget(session_id, revision, effect, digest, bytes) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_instruction_owner) /\ ((IF ((session_instruction_owner)[session_id] # "Unowned") THEN TRUE ELSE instruction_slot_set_empty(revision)) /\ instruction_slot_maps_consistent(revision, effect, digest, bytes) /\ instruction_slot_count_within_limit(revision) /\ (1048576 >= session_document_instruction_active_bytes(effect, bytes))))

GuardEnabled_RecoverSessionInstructionEffective(session_id, revision, effect, digest, bytes, last_entry_sequence) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_instruction_entry_sequence)) THEN TRUE ELSE (IF (last_entry_sequence >= 1) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_entry_sequence))) /\ ((session_id \in DOMAIN session_instruction_entry_sequence) /\ (IF (last_entry_sequence >= 1) THEN TRUE ELSE (IF ((session_instruction_entry_sequence)[session_id] >= 1) THEN TRUE ELSE (\A slot \in DOMAIN effect : ((IF "value" \in DOMAIN (IF (slot \in DOMAIN effect) THEN Some((IF slot \in DOMAIN effect THEN effect[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN effect) THEN Some((IF slot \in DOMAIN effect THEN effect[slot] ELSE "None")) ELSE None)["value"] ELSE None) # "Active")))) /\ instruction_slot_maps_consistent(revision, effect, digest, bytes) /\ (\A slot \in DOMAIN effect : ((IF "value" \in DOMAIN (IF (slot \in DOMAIN effect) THEN Some((IF slot \in DOMAIN effect THEN effect[slot] ELSE "None")) ELSE None) THEN (IF (slot \in DOMAIN effect) THEN Some((IF slot \in DOMAIN effect THEN effect[slot] ELSE "None")) ELSE None)["value"] ELSE None) = "Active")) /\ (1048576 >= session_document_instruction_active_bytes(effect, bytes))))

GuardEnabled_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes) ==
    /\ phase = "Ready"
    /\ ((IF ~((mob_id # "")) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_target_generation)) /\ ((mob_id # "") /\ (generation > (session_instruction_target_generation)[session_id]) /\ instruction_slot_maps_consistent(revision, effect, digest, bytes) /\ instruction_slot_count_within_limit(revision)))
    /\ (1048576 >= session_document_instruction_active_bytes(effect, bytes))
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ((session_instruction_owner)[session_id] = "Unowned") THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] = "Mob")) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_owner_mob))))) /\ (IF ((session_instruction_owner)[session_id] = "Unowned") THEN TRUE ELSE (((session_instruction_owner)[session_id] = "Mob") /\ ((session_instruction_owner_mob)[session_id] = mob_id))))

GuardEnabled_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes) ==
    /\ phase = "Ready"
    /\ ((IF ~((mob_id # "")) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_generation) /\ (IF ~((generation > (session_instruction_target_generation)[session_id])) THEN TRUE ELSE (IF ~(instruction_slot_maps_consistent(revision, effect, digest, bytes)) THEN TRUE ELSE (IF ~(instruction_slot_count_within_limit(revision)) THEN TRUE ELSE (IF ~((session_document_instruction_active_bytes(effect, bytes) > 1048576)) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_owner) /\ (IF ((session_instruction_owner)[session_id] = "Unowned") THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] = "Mob")) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_owner_mob))))))))))) /\ ((mob_id # "") /\ (generation > (session_instruction_target_generation)[session_id]) /\ instruction_slot_maps_consistent(revision, effect, digest, bytes) /\ instruction_slot_count_within_limit(revision) /\ (session_document_instruction_active_bytes(effect, bytes) > 1048576) /\ (IF ((session_instruction_owner)[session_id] = "Unowned") THEN TRUE ELSE (((session_instruction_owner)[session_id] = "Mob") /\ ((session_instruction_owner_mob)[session_id] = mob_id)))))

GuardEnabled_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes) ==
    /\ phase = "Ready"
    /\ ((IF ~((mob_id # "")) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_generation) /\ (IF ~((generation > (session_instruction_target_generation)[session_id])) THEN TRUE ELSE (IF ~(instruction_slot_maps_consistent(revision, effect, digest, bytes)) THEN TRUE ELSE (IF ~((instruction_slot_count_within_limit(revision) = FALSE)) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_owner) /\ (IF ((session_instruction_owner)[session_id] = "Unowned") THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] = "Mob")) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_owner_mob)))))))))) /\ ((mob_id # "") /\ (generation > (session_instruction_target_generation)[session_id]) /\ instruction_slot_maps_consistent(revision, effect, digest, bytes) /\ (instruction_slot_count_within_limit(revision) = FALSE) /\ (IF ((session_instruction_owner)[session_id] = "Unowned") THEN TRUE ELSE (((session_instruction_owner)[session_id] = "Mob") /\ ((session_instruction_owner_mob)[session_id] = mob_id)))))

GuardEnabled_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] = "Mob")) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_owner_mob) /\ (IF ~(((session_instruction_owner_mob)[session_id] = mob_id)) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_target_generation))))) /\ (((session_instruction_owner)[session_id] = "Mob") /\ ((session_instruction_owner_mob)[session_id] = mob_id) /\ (generation <= (session_instruction_target_generation)[session_id])))

GuardEnabled_RecordInstructionTargetOwnedBySession(session_id, member_bound) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_instruction_owner) /\ ((session_instruction_owner)[session_id] = "Session"))
    /\ (member_bound = FALSE)

GuardEnabled_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ phase = "Ready"
    /\ ((IF ~((mob_id # "")) THEN TRUE ELSE (IF ~((generation >= 1)) THEN TRUE ELSE (IF ~(instruction_slot_maps_consistent(revision, effect, digest, bytes)) THEN TRUE ELSE (IF ~(instruction_slot_count_within_limit(revision)) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_owner))))) /\ ((mob_id # "") /\ (generation >= 1) /\ instruction_slot_maps_consistent(revision, effect, digest, bytes) /\ instruction_slot_count_within_limit(revision) /\ ((session_instruction_owner)[session_id] = "Session")))
    /\ (1048576 >= session_document_instruction_active_bytes(effect, bytes))
    /\ (member_bound = TRUE)

GuardEnabled_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ phase = "Ready"
    /\ ((IF ~((mob_id # "")) THEN TRUE ELSE (IF ~((generation >= 1)) THEN TRUE ELSE (IF ~(instruction_slot_maps_consistent(revision, effect, digest, bytes)) THEN TRUE ELSE (IF ~(instruction_slot_count_within_limit(revision)) THEN TRUE ELSE (IF ~((session_document_instruction_active_bytes(effect, bytes) > 1048576)) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_owner)))))) /\ ((mob_id # "") /\ (generation >= 1) /\ instruction_slot_maps_consistent(revision, effect, digest, bytes) /\ instruction_slot_count_within_limit(revision) /\ (session_document_instruction_active_bytes(effect, bytes) > 1048576) /\ ((session_instruction_owner)[session_id] = "Session")))
    /\ (member_bound = TRUE)

GuardEnabled_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ phase = "Ready"
    /\ ((IF ~((mob_id # "")) THEN TRUE ELSE (IF ~((generation >= 1)) THEN TRUE ELSE (IF ~(instruction_slot_maps_consistent(revision, effect, digest, bytes)) THEN TRUE ELSE (IF ~((instruction_slot_count_within_limit(revision) = FALSE)) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_owner))))) /\ ((mob_id # "") /\ (generation >= 1) /\ instruction_slot_maps_consistent(revision, effect, digest, bytes) /\ (instruction_slot_count_within_limit(revision) = FALSE) /\ ((session_instruction_owner)[session_id] = "Session")))
    /\ (member_bound = TRUE)

GuardEnabled_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] = "Mob")) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_owner_mob))) /\ (((session_instruction_owner)[session_id] = "Mob") /\ ((session_instruction_owner_mob)[session_id] # mob_id)))

GuardEnabled_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] # "Mob")) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_revision) /\ (IF ~(((slot \in DOMAIN (session_instruction_target_revision)[session_id]) = FALSE)) THEN TRUE ELSE (IF ~((effect = "Active")) THEN TRUE ELSE (IF ~((digest # "")) THEN TRUE ELSE (IF ~((revision >= 1)) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_target_revision)))))))) /\ (((session_instruction_owner)[session_id] # "Mob") /\ ((slot \in DOMAIN (session_instruction_target_revision)[session_id]) = FALSE) /\ (effect = "Active") /\ (digest # "") /\ (revision >= 1) /\ (64 > Cardinality(DOMAIN (session_instruction_target_revision)[session_id]))))
    /\ (((session_id \in DOMAIN session_instruction_target_effect) /\ (session_id \in DOMAIN session_instruction_target_bytes)) /\ (1048576 >= session_document_instruction_active_bytes(session_document_instruction_slot_after_set((session_instruction_target_effect)[session_id], slot, effect), session_document_instruction_slot_after_set((session_instruction_target_bytes)[session_id], slot, body_bytes))))
    /\ (member_bound = FALSE)

GuardEnabled_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] # "Mob")) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_target_revision))) /\ (((session_instruction_owner)[session_id] # "Mob") /\ (slot \in DOMAIN (session_instruction_target_revision)[session_id]) /\ (IF ((effect = "Active") /\ (digest # "")) THEN TRUE ELSE ((effect = "Absent") /\ (digest = "") /\ (body_bytes = 0)))))
    /\ (((session_id \in DOMAIN session_instruction_target_effect) /\ (session_id \in DOMAIN session_instruction_target_bytes)) /\ (1048576 >= session_document_instruction_active_bytes(session_document_instruction_slot_after_set((session_instruction_target_effect)[session_id], slot, effect), session_document_instruction_slot_after_set((session_instruction_target_bytes)[session_id], slot, body_bytes))))
    /\ ((session_id \in DOMAIN session_instruction_target_revision) /\ (revision > (IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None)))
    /\ (member_bound = FALSE)

GuardEnabled_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] # "Mob")) THEN TRUE ELSE (IF ~((effect = "Active")) THEN TRUE ELSE (IF ~((digest # "")) THEN TRUE ELSE ((((session_id \in DOMAIN session_instruction_target_revision) /\ (IF ~(((slot \in DOMAIN (session_instruction_target_revision)[session_id]) = FALSE)) THEN TRUE ELSE (IF ~((revision >= 1)) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_target_revision)))) /\ (IF (((slot \in DOMAIN (session_instruction_target_revision)[session_id]) = FALSE) /\ (revision >= 1) /\ (64 > Cardinality(DOMAIN (session_instruction_target_revision)[session_id]))) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_revision) /\ (IF ~((slot \in DOMAIN (session_instruction_target_revision)[session_id])) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_target_revision))))) /\ (IF ~((IF (((slot \in DOMAIN (session_instruction_target_revision)[session_id]) = FALSE) /\ (revision >= 1) /\ (64 > Cardinality(DOMAIN (session_instruction_target_revision)[session_id]))) THEN TRUE ELSE ((slot \in DOMAIN (session_instruction_target_revision)[session_id]) /\ (revision > (IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None))))) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_effect) /\ (session_id \in DOMAIN session_instruction_target_bytes)))))))) /\ (((session_instruction_owner)[session_id] # "Mob") /\ (effect = "Active") /\ (digest # "") /\ (IF (((slot \in DOMAIN (session_instruction_target_revision)[session_id]) = FALSE) /\ (revision >= 1) /\ (64 > Cardinality(DOMAIN (session_instruction_target_revision)[session_id]))) THEN TRUE ELSE ((slot \in DOMAIN (session_instruction_target_revision)[session_id]) /\ (revision > (IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None)))) /\ (session_document_instruction_active_bytes(session_document_instruction_slot_after_set((session_instruction_target_effect)[session_id], slot, effect), session_document_instruction_slot_after_set((session_instruction_target_bytes)[session_id], slot, body_bytes)) > 1048576)))
    /\ (member_bound = FALSE)

GuardEnabled_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, member_bound) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] # "Mob")) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_revision) /\ (IF ~((slot \in DOMAIN (session_instruction_target_revision)[session_id])) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_revision) /\ (IF ~((revision = (IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None))) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_effect) /\ (IF ~(((IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_effect)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_effect)[session_id] THEN (session_instruction_target_effect)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_effect)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_effect)[session_id] THEN (session_instruction_target_effect)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None) = effect)) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_target_digest))))))))) /\ (((session_instruction_owner)[session_id] # "Mob") /\ (slot \in DOMAIN (session_instruction_target_revision)[session_id]) /\ (revision = (IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None)) /\ ((IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_effect)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_effect)[session_id] THEN (session_instruction_target_effect)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_effect)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_effect)[session_id] THEN (session_instruction_target_effect)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None) = effect) /\ ((IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_digest)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_digest)[session_id] THEN (session_instruction_target_digest)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_digest)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_digest)[session_id] THEN (session_instruction_target_digest)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None) = digest)))
    /\ (member_bound = FALSE)

GuardEnabled_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, member_bound) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] # "Mob")) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_revision) /\ (IF ~((slot \in DOMAIN (session_instruction_target_revision)[session_id])) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_revision) /\ (IF ~((revision = (IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None))) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_effect) /\ (IF ((IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_effect)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_effect)[session_id] THEN (session_instruction_target_effect)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_effect)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_effect)[session_id] THEN (session_instruction_target_effect)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None) # effect) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_target_digest))))))))) /\ (((session_instruction_owner)[session_id] # "Mob") /\ (slot \in DOMAIN (session_instruction_target_revision)[session_id]) /\ (revision = (IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None)) /\ (IF ((IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_effect)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_effect)[session_id] THEN (session_instruction_target_effect)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_effect)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_effect)[session_id] THEN (session_instruction_target_effect)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None) # effect) THEN TRUE ELSE ((IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_digest)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_digest)[session_id] THEN (session_instruction_target_digest)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_digest)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_digest)[session_id] THEN (session_instruction_target_digest)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None) # digest))))
    /\ (member_bound = FALSE)

GuardEnabled_SetSessionInstructionStale(session_id, slot, revision, member_bound) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] # "Mob")) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_revision) /\ (IF ~((slot \in DOMAIN (session_instruction_target_revision)[session_id])) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_target_revision))))) /\ (((session_instruction_owner)[session_id] # "Mob") /\ (slot \in DOMAIN (session_instruction_target_revision)[session_id]) /\ (revision < (IF "value" \in DOMAIN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None) THEN (IF (slot \in DOMAIN (session_instruction_target_revision)[session_id]) THEN Some((IF slot \in DOMAIN (session_instruction_target_revision)[session_id] THEN (session_instruction_target_revision)[session_id][slot] ELSE None)) ELSE None)["value"] ELSE None))))
    /\ (member_bound = FALSE)

GuardEnabled_SetSessionInstructionOwnedByMob(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_instruction_owner) /\ ((session_instruction_owner)[session_id] = "Mob"))

GuardEnabled_SetSessionInstructionMemberSession(session_id, member_bound) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_instruction_owner) /\ ((session_instruction_owner)[session_id] # "Mob"))
    /\ (member_bound = TRUE)

GuardEnabled_SetSessionInstructionSlotLimitExceeded(session_id, slot, effect, member_bound) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] # "Mob")) THEN TRUE ELSE ((session_id \in DOMAIN session_instruction_target_revision) /\ (IF ~(((slot \in DOMAIN (session_instruction_target_revision)[session_id]) = FALSE)) THEN TRUE ELSE (IF ~((effect = "Active")) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_target_revision)))))) /\ (((session_instruction_owner)[session_id] # "Mob") /\ ((slot \in DOMAIN (session_instruction_target_revision)[session_id]) = FALSE) /\ (effect = "Active") /\ (Cardinality(DOMAIN (session_instruction_target_revision)[session_id]) >= 64)))
    /\ (member_bound = FALSE)

GuardEnabled_SetSessionInstructionUnknownSlot(session_id, slot, effect, member_bound) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] # "Mob")) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_target_revision))) /\ (((session_instruction_owner)[session_id] # "Mob") /\ ((slot \in DOMAIN (session_instruction_target_revision)[session_id]) = FALSE) /\ (effect = "Absent")))
    /\ (member_bound = FALSE)

GuardEnabled_RebindInstructionOwner(session_id, owner, mob_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((owner = "Mob")) THEN TRUE ELSE (IF ~((mob_id # "")) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_effective_revision))) /\ ((owner = "Mob") /\ (mob_id # "") /\ (Cardinality(DOMAIN (session_instruction_effective_revision)[session_id]) <= 64)))
    /\ ((session_id \in DOMAIN session_instruction_owner) /\ ((session_instruction_owner)[session_id] = "Session"))

GuardEnabled_RebindInstructionOwnerUnowned(session_id, owner, mob_id, member_bound) ==
    /\ phase = "Ready"
    /\ (IF ((owner = "Session") /\ (mob_id = "") /\ (member_bound = FALSE)) THEN TRUE ELSE ((owner = "Mob") /\ (mob_id # "")))
    /\ ((session_id \in DOMAIN session_instruction_owner) /\ ((session_instruction_owner)[session_id] = "Unowned"))

GuardEnabled_RebindInstructionOwnerMemberSession(session_id, owner, mob_id, member_bound) ==
    /\ phase = "Ready"
    /\ ((owner = "Session") /\ (mob_id = ""))
    /\ (member_bound = TRUE)
    /\ ((session_id \in DOMAIN session_instruction_owner) /\ ((session_instruction_owner)[session_id] = "Unowned"))

GuardEnabled_ReleaseInstructionTarget(session_id, mob_id) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] = "Mob")) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_owner_mob))) /\ (((session_instruction_owner)[session_id] = "Mob") /\ ((session_instruction_owner_mob)[session_id] = mob_id)))

GuardEnabled_ReleaseInstructionTargetAlreadyUnowned(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_instruction_owner) /\ ((session_instruction_owner)[session_id] = "Unowned"))

GuardEnabled_ReleaseInstructionTargetOwnedByOtherMob(session_id, mob_id) ==
    /\ phase = "Ready"
    /\ (((session_id \in DOMAIN session_instruction_owner) /\ (IF ~(((session_instruction_owner)[session_id] = "Mob")) THEN TRUE ELSE (session_id \in DOMAIN session_instruction_owner_mob))) /\ (((session_instruction_owner)[session_id] = "Mob") /\ ((session_instruction_owner_mob)[session_id] # mob_id)))

GuardEnabled_ReleaseInstructionTargetOwnedBySession(session_id) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_instruction_owner) /\ ((session_instruction_owner)[session_id] = "Session"))

GuardEnabled_ResolveRunStartInstructionsApply(session_id, run_start, lowering) ==
    /\ phase = "Ready"
    /\ (((((((session_id \in DOMAIN session_instruction_target_revision) /\ (session_id \in DOMAIN session_instruction_target_effect)) /\ (session_id \in DOMAIN session_instruction_target_digest)) /\ (session_id \in DOMAIN session_instruction_effective_revision)) /\ (session_id \in DOMAIN session_instruction_effective_effect)) /\ (session_id \in DOMAIN session_instruction_effective_digest)) /\ instruction_change_pending((session_instruction_target_revision)[session_id], (session_instruction_target_effect)[session_id], (session_instruction_target_digest)[session_id], (session_instruction_effective_revision)[session_id], (session_instruction_effective_effect)[session_id], (session_instruction_effective_digest)[session_id]))
    /\ (run_start = "FreshRun")
    /\ instruction_entry_lowers(lowering)

GuardEnabled_ResolveRunStartInstructionsNoChange(session_id, run_start) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_instruction_entry_sequence)) THEN TRUE ELSE (IF (run_start # "FreshRun") THEN TRUE ELSE ((((((session_id \in DOMAIN session_instruction_target_revision) /\ (session_id \in DOMAIN session_instruction_target_effect)) /\ (session_id \in DOMAIN session_instruction_target_digest)) /\ (session_id \in DOMAIN session_instruction_effective_revision)) /\ (session_id \in DOMAIN session_instruction_effective_effect)) /\ (session_id \in DOMAIN session_instruction_effective_digest)))) /\ ((session_id \in DOMAIN session_instruction_entry_sequence) /\ (IF (run_start # "FreshRun") THEN TRUE ELSE (instruction_change_pending((session_instruction_target_revision)[session_id], (session_instruction_target_effect)[session_id], (session_instruction_target_digest)[session_id], (session_instruction_effective_revision)[session_id], (session_instruction_effective_effect)[session_id], (session_instruction_effective_digest)[session_id]) = FALSE))))

GuardEnabled_ResolveRunStartInstructionsDeferredUnavailable(session_id, run_start, lowering) ==
    /\ phase = "Ready"
    /\ ((IF ~((run_start = "FreshRun")) THEN TRUE ELSE ((((((session_id \in DOMAIN session_instruction_target_revision) /\ (session_id \in DOMAIN session_instruction_target_effect)) /\ (session_id \in DOMAIN session_instruction_target_digest)) /\ (session_id \in DOMAIN session_instruction_effective_revision)) /\ (session_id \in DOMAIN session_instruction_effective_effect)) /\ (session_id \in DOMAIN session_instruction_effective_digest))) /\ ((run_start = "FreshRun") /\ instruction_change_pending((session_instruction_target_revision)[session_id], (session_instruction_target_effect)[session_id], (session_instruction_target_digest)[session_id], (session_instruction_effective_revision)[session_id], (session_instruction_effective_effect)[session_id], (session_instruction_effective_digest)[session_id]) /\ (lowering = "Unavailable")))

GuardEnabled_AuthorizeInstructionFoldAtRunStart(session_id, at_run_start, lowering) ==
    /\ phase = "Ready"
    /\ (session_id \in DOMAIN session_instruction_entry_sequence)
    /\ (at_run_start = TRUE)
    /\ (lowering # "Unavailable")

GuardEnabled_AuthorizeInstructionFoldEffective(session_id, at_run_start, lowering) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_instruction_entry_sequence) /\ (IF (at_run_start = FALSE) THEN TRUE ELSE (lowering = "Unavailable")))

GuardEnabled_RecoverSessionActivationBodies(rows, retired, head_origin) ==
    /\ phase = "Ready"
    /\ activation_body_maps_consistent(rows, retired, head_origin)

GuardEnabled_AuthorizeActivationBodyRetirement(session_id) ==
    /\ phase = "Ready"
    /\ (session_id \in DOMAIN session_activation_rows)

GuardEnabled_RecoverSessionGuidance(records, version, digest, rendering, status) ==
    /\ phase = "Ready"
    /\ ((Cardinality(DOMAIN version) = records) /\ guidance_maps_consistent(version, digest, rendering, status))

GuardEnabled_ObserveGuidanceAtBuildBorn(session_id, version, digest, applicable, born_with) ==
    /\ phase = "Ready"
    /\ ((session_id \in DOMAIN session_guidance_status) /\ applicable /\ born_with /\ (version >= 1) /\ (digest # ""))

GuardEnabled_ObserveGuidanceAtBuildHeld(session_id, guidance, digest, applicable, born_with, road, creates) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~(applicable) THEN TRUE ELSE (IF ~((born_with = FALSE)) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance \in DOMAIN (session_guidance_status)[session_id])) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_digest) /\ (IF ~(((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) = digest)) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~(guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None))) THEN TRUE ELSE (IF ~((creates = FALSE)) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status))))))))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ applicable /\ (born_with = FALSE) /\ (guidance \in DOMAIN (session_guidance_status)[session_id]) /\ ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) = digest) /\ guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None)) /\ (IF ((creates = FALSE) /\ guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None))) THEN TRUE ELSE (road = "SkillsUnavailable"))))

GuardEnabled_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, digest, applicable, born_with, road, creates) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~(applicable) THEN TRUE ELSE (IF ~((born_with = FALSE)) THEN TRUE ELSE (IF ~((creates = FALSE)) THEN TRUE ELSE (IF ~((road = "Open")) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance \in DOMAIN (session_guidance_status)[session_id])) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_digest) /\ (IF ~(((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) = digest)) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status)))))))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ applicable /\ (born_with = FALSE) /\ (creates = FALSE) /\ (road = "Open") /\ (guidance \in DOMAIN (session_guidance_status)[session_id]) /\ ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) = digest) /\ ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) = "DeferredFolded")))

GuardEnabled_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~(applicable) THEN TRUE ELSE (IF ~((born_with = FALSE)) THEN TRUE ELSE (IF ~((creates = FALSE)) THEN TRUE ELSE (IF ~((road = "Open")) THEN TRUE ELSE (IF ~((version >= 1)) THEN TRUE ELSE (IF ~((digest # "")) THEN TRUE ELSE (((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status))) /\ (IF ~((IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # "DeferredAwaitingFirstRun"))) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_digest) /\ (IF ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # digest) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None)) = FALSE)) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status)))))))))))))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ applicable /\ (born_with = FALSE) /\ (creates = FALSE) /\ (road = "Open") /\ (version >= 1) /\ (digest # "") /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # "DeferredAwaitingFirstRun")) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (IF ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # digest) THEN TRUE ELSE ((guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None)) = FALSE) /\ ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # "DeferredFolded"))))))

GuardEnabled_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~(applicable) THEN TRUE ELSE (IF ~((born_with = FALSE)) THEN TRUE ELSE (IF ~((creates = FALSE)) THEN TRUE ELSE (IF ~((road = "GovernedHost")) THEN TRUE ELSE (IF ~((version >= 1)) THEN TRUE ELSE (IF ~((digest # "")) THEN TRUE ELSE (((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status))) /\ (IF ~((IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # "DeferredAwaitingFirstRun"))) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_digest) /\ (IF ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # digest) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status)))))))))))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ applicable /\ (born_with = FALSE) /\ (creates = FALSE) /\ (road = "GovernedHost") /\ (version >= 1) /\ (digest # "") /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # "DeferredAwaitingFirstRun")) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (IF ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # digest) THEN TRUE ELSE (guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None)) = FALSE)))))

GuardEnabled_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~(applicable) THEN TRUE ELSE (IF ~((born_with = FALSE)) THEN TRUE ELSE (IF ~((road = "SkillsUnavailable")) THEN TRUE ELSE (IF ~((version >= 1)) THEN TRUE ELSE (IF ~((digest # "")) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_digest) /\ (IF ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # digest) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status))))))))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ applicable /\ (born_with = FALSE) /\ (road = "SkillsUnavailable") /\ (version >= 1) /\ (digest # "") /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (IF ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_digest)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_digest)[session_id] THEN (session_guidance_digest)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # digest) THEN TRUE ELSE (guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None)) = FALSE)))))

GuardEnabled_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, applicable) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~((applicable = FALSE)) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance \in DOMAIN (session_guidance_status)[session_id])) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None)) = FALSE)) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status))))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (applicable = FALSE) /\ (guidance \in DOMAIN (session_guidance_status)[session_id]) /\ (guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None)) = FALSE) /\ ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # "NotApplicable")))

GuardEnabled_ObserveGuidanceAtBuildNothingDue(session_id, guidance, applicable) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~((applicable = FALSE)) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None)) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status))))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (applicable = FALSE) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (IF guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None)) THEN TRUE ELSE ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) = "NotApplicable")))))

GuardEnabled_GiveGuidanceAtRunStart(session_id, guidance, run_start, rendering, road) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance \in DOMAIN (session_guidance_status)[session_id])) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status)))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (guidance \in DOMAIN (session_guidance_status)[session_id]) /\ guidance_due_on_road((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None), road)))
    /\ (run_start = "FreshRun")
    /\ ((rendering # None) /\ (rendering # Some("")))

GuardEnabled_GiveGuidanceAtRunStartUnresolved(session_id, guidance, run_start, rendering, road) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance \in DOMAIN (session_guidance_status)[session_id])) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status)))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (guidance \in DOMAIN (session_guidance_status)[session_id]) /\ guidance_due_on_road((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None), road) /\ (run_start = "FreshRun") /\ (rendering = None)))

GuardEnabled_GiveGuidanceAtRunStartNothingDue(session_id, guidance, run_start, road) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF (run_start # "FreshRun") THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (IF (run_start # "FreshRun") THEN TRUE ELSE (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (guidance_due_on_road((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None), road) = FALSE)))))

GuardEnabled_FoldGuidance(session_id, guidance) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance \in DOMAIN (session_guidance_status)[session_id])) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status)))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (guidance \in DOMAIN (session_guidance_status)[session_id]) /\ ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) = "GivenAtRunStart")))

GuardEnabled_FoldGuidanceNothingFolded(session_id, guidance) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status)))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # "GivenAtRunStart"))))

GuardEnabled_CarryGuidanceAtForkOwed(session_id, guidance, carried) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~((carried = FALSE)) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance \in DOMAIN (session_guidance_status)[session_id])) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (carried = FALSE) /\ (guidance \in DOMAIN (session_guidance_status)[session_id]) /\ guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None))))

GuardEnabled_CarryGuidanceAtForkKept(session_id, guidance, carried) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF carried THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (IF carried THEN TRUE ELSE (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (guidance_status_given((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None)) = FALSE)))))

GuardEnabled_ReplaceGuidancePromptOwed(session_id, guidance, birth_prompt) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~(birth_prompt) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance \in DOMAIN (session_guidance_status)[session_id])) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ birth_prompt /\ (guidance \in DOMAIN (session_guidance_status)[session_id]) /\ ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) = "GivenAtBirth")))

GuardEnabled_ReplaceGuidancePromptKept(session_id, guidance, birth_prompt) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF (birth_prompt = FALSE) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (IF (birth_prompt = FALSE) THEN TRUE ELSE (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) # "GivenAtBirth")))))

GuardEnabled_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~(applicable) THEN TRUE ELSE (IF ~((born_with = FALSE)) THEN TRUE ELSE (IF ~((road # "SkillsUnavailable")) THEN TRUE ELSE (IF ~((version >= 1)) THEN TRUE ELSE (IF ~((digest # "")) THEN TRUE ELSE (IF creates THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance \in DOMAIN (session_guidance_status)[session_id])) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status)))))))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ applicable /\ (born_with = FALSE) /\ (road # "SkillsUnavailable") /\ (version >= 1) /\ (digest # "") /\ (IF creates THEN TRUE ELSE ((guidance \in DOMAIN (session_guidance_status)[session_id]) /\ ((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None) = "DeferredAwaitingFirstRun")))))

GuardEnabled_CloseGuidanceAtRunStartGovernedHost(session_id, guidance, run_start, road) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~((run_start = "FreshRun")) THEN TRUE ELSE (IF ~((road = "GovernedHost")) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance \in DOMAIN (session_guidance_status)[session_id])) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status)))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (run_start = "FreshRun") /\ (road = "GovernedHost") /\ (guidance \in DOMAIN (session_guidance_status)[session_id]) /\ guidance_status_closable((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None))))

GuardEnabled_CloseGuidanceAtRunStartSkillsUnavailable(session_id, guidance, run_start, road) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF ~((run_start = "FreshRun")) THEN TRUE ELSE (IF ~((road = "SkillsUnavailable")) THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ~((guidance \in DOMAIN (session_guidance_status)[session_id])) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status)))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (run_start = "FreshRun") /\ (road = "SkillsUnavailable") /\ (guidance \in DOMAIN (session_guidance_status)[session_id]) /\ guidance_status_closable((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None))))

GuardEnabled_CloseGuidanceAtRunStartNothingClosed(session_id, guidance, run_start, road) ==
    /\ phase = "Ready"
    /\ ((IF ~((session_id \in DOMAIN session_guidance_status)) THEN TRUE ELSE (IF (run_start # "FreshRun") THEN TRUE ELSE (IF (road = "Open") THEN TRUE ELSE ((session_id \in DOMAIN session_guidance_status) /\ (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (session_id \in DOMAIN session_guidance_status)))))) /\ ((session_id \in DOMAIN session_guidance_status) /\ (IF (run_start # "FreshRun") THEN TRUE ELSE (IF (road = "Open") THEN TRUE ELSE (IF ((guidance \in DOMAIN (session_guidance_status)[session_id]) = FALSE) THEN TRUE ELSE (guidance_status_closable((IF "value" \in DOMAIN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None) THEN (IF (guidance \in DOMAIN (session_guidance_status)[session_id]) THEN Some((IF guidance \in DOMAIN (session_guidance_status)[session_id] THEN (session_guidance_status)[session_id][guidance] ELSE None)) ELSE None)["value"] ELSE None)) = FALSE))))))

Checked_MarkSessionInitialTurnPendingInactiveOrPending(session_id) ==
    /\ GuardEnabled_MarkSessionInitialTurnPendingInactiveOrPending(session_id)
    /\ IF ((GuardEnabled_MarkSessionInitialTurnPendingConsumed(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkSessionInitialTurnPendingInactiveOrPending(session_id)
            /\ ambiguous_transition' = FALSE

Checked_MarkSessionInitialTurnPendingConsumed(session_id) ==
    /\ GuardEnabled_MarkSessionInitialTurnPendingConsumed(session_id)
    /\ IF ((GuardEnabled_MarkSessionInitialTurnPendingInactiveOrPending(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ MarkSessionInitialTurnPendingConsumed(session_id)
            /\ ambiguous_transition' = FALSE

Checked_StartSessionInitialTurnPending(session_id) ==
    /\ GuardEnabled_StartSessionInitialTurnPending(session_id)
    /\ IF ((GuardEnabled_StartSessionInitialTurnInactive(session_id)) \/ (GuardEnabled_StartSessionInitialTurnConsumed(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartSessionInitialTurnPending(session_id)
            /\ ambiguous_transition' = FALSE

Checked_StartSessionInitialTurnInactive(session_id) ==
    /\ GuardEnabled_StartSessionInitialTurnInactive(session_id)
    /\ IF ((GuardEnabled_StartSessionInitialTurnPending(session_id)) \/ (GuardEnabled_StartSessionInitialTurnConsumed(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartSessionInitialTurnInactive(session_id)
            /\ ambiguous_transition' = FALSE

Checked_StartSessionInitialTurnConsumed(session_id) ==
    /\ GuardEnabled_StartSessionInitialTurnConsumed(session_id)
    /\ IF ((GuardEnabled_StartSessionInitialTurnPending(session_id)) \/ (GuardEnabled_StartSessionInitialTurnInactive(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartSessionInitialTurnConsumed(session_id)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSessionFirstTurnOverridesAllowed(session_id) ==
    /\ GuardEnabled_ResolveSessionFirstTurnOverridesAllowed(session_id)
    /\ IF ((GuardEnabled_ResolveSessionFirstTurnOverridesDenied(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSessionFirstTurnOverridesAllowed(session_id)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSessionFirstTurnOverridesDenied(session_id) ==
    /\ GuardEnabled_ResolveSessionFirstTurnOverridesDenied(session_id)
    /\ IF ((GuardEnabled_ResolveSessionFirstTurnOverridesAllowed(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSessionFirstTurnOverridesDenied(session_id)
            /\ ambiguous_transition' = FALSE

Checked_StageSessionInitialPromptStore(session_id, prompt_has_content) ==
    /\ GuardEnabled_StageSessionInitialPromptStore(session_id, prompt_has_content)
    /\ IF ((GuardEnabled_StageSessionInitialPromptClear(session_id, prompt_has_content)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StageSessionInitialPromptStore(session_id, prompt_has_content)
            /\ ambiguous_transition' = FALSE

Checked_StageSessionInitialPromptClear(session_id, prompt_has_content) ==
    /\ GuardEnabled_StageSessionInitialPromptClear(session_id, prompt_has_content)
    /\ IF ((GuardEnabled_StageSessionInitialPromptStore(session_id, prompt_has_content)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StageSessionInitialPromptClear(session_id, prompt_has_content)
            /\ ambiguous_transition' = FALSE

Checked_StageSessionToolResults(session_id, result_count) ==
    /\ StageSessionToolResults(session_id, result_count)
    /\ ambiguous_transition' = FALSE

Checked_ConsumeSessionDeferredInputsPending(session_id) ==
    /\ GuardEnabled_ConsumeSessionDeferredInputsPending(session_id)
    /\ IF ((GuardEnabled_ConsumeSessionDeferredInputsInactive(session_id)) \/ (GuardEnabled_ConsumeSessionDeferredInputsConsumed(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeSessionDeferredInputsPending(session_id)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeSessionDeferredInputsInactive(session_id) ==
    /\ GuardEnabled_ConsumeSessionDeferredInputsInactive(session_id)
    /\ IF ((GuardEnabled_ConsumeSessionDeferredInputsPending(session_id)) \/ (GuardEnabled_ConsumeSessionDeferredInputsConsumed(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeSessionDeferredInputsInactive(session_id)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeSessionDeferredInputsConsumed(session_id) ==
    /\ GuardEnabled_ConsumeSessionDeferredInputsConsumed(session_id)
    /\ IF ((GuardEnabled_ConsumeSessionDeferredInputsPending(session_id)) \/ (GuardEnabled_ConsumeSessionDeferredInputsInactive(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeSessionDeferredInputsConsumed(session_id)
            /\ ambiguous_transition' = FALSE

Checked_RestoreSessionConsumedInputs(session_id, restore_first_turn_pending, pending_initial_prompt_present, pending_tool_result_message_count) ==
    /\ GuardEnabled_RestoreSessionConsumedInputs(restore_first_turn_pending)
    /\ IF ((GuardEnabled_RestoreSessionConsumedInputsNoPhaseRollback(restore_first_turn_pending)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreSessionConsumedInputs(session_id, restore_first_turn_pending, pending_initial_prompt_present, pending_tool_result_message_count)
            /\ ambiguous_transition' = FALSE

Checked_RestoreSessionConsumedInputsNoPhaseRollback(session_id, restore_first_turn_pending, pending_initial_prompt_present, pending_tool_result_message_count) ==
    /\ GuardEnabled_RestoreSessionConsumedInputsNoPhaseRollback(restore_first_turn_pending)
    /\ IF ((GuardEnabled_RestoreSessionConsumedInputs(restore_first_turn_pending)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreSessionConsumedInputsNoPhaseRollback(session_id, restore_first_turn_pending, pending_initial_prompt_present, pending_tool_result_message_count)
            /\ ambiguous_transition' = FALSE

Checked_RecoverSessionFirstTurnPhase(session_id, arg_phase, pending_initial_prompt_present, pending_tool_result_message_count) ==
    /\ RecoverSessionFirstTurnPhase(session_id, arg_phase, pending_initial_prompt_present, pending_tool_result_message_count)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeItemObservedDiscardedAssistant(role, response_discarded) ==
    /\ GuardEnabled_ResolveRealtimeItemObservedDiscardedAssistant(role, response_discarded)
    /\ IF ((GuardEnabled_ResolveRealtimeItemObservedPresent(role, response_discarded)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeItemObservedDiscardedAssistant(role, response_discarded)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeItemObservedPresent(role, response_discarded) ==
    /\ GuardEnabled_ResolveRealtimeItemObservedPresent(role, response_discarded)
    /\ IF ((GuardEnabled_ResolveRealtimeItemObservedDiscardedAssistant(role, response_discarded)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeItemObservedPresent(role, response_discarded)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeItemSkipped ==
    /\ ResolveRealtimeItemSkipped
    /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserTranscriptFinalEmpty(text_present, segment_empty, segment_matches) ==
    /\ GuardEnabled_ResolveRealtimeUserTranscriptFinalEmpty(text_present)
    /\ IF ((GuardEnabled_ResolveRealtimeUserTranscriptFinalStore(text_present, segment_empty)) \/ (GuardEnabled_ResolveRealtimeUserTranscriptFinalReplayOrConflict(text_present, segment_empty)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserTranscriptFinalEmpty(text_present, segment_empty, segment_matches)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserTranscriptFinalStore(text_present, segment_empty, segment_matches) ==
    /\ GuardEnabled_ResolveRealtimeUserTranscriptFinalStore(text_present, segment_empty)
    /\ IF ((GuardEnabled_ResolveRealtimeUserTranscriptFinalEmpty(text_present)) \/ (GuardEnabled_ResolveRealtimeUserTranscriptFinalReplayOrConflict(text_present, segment_empty)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserTranscriptFinalStore(text_present, segment_empty, segment_matches)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserTranscriptFinalReplayOrConflict(text_present, segment_empty, segment_matches) ==
    /\ GuardEnabled_ResolveRealtimeUserTranscriptFinalReplayOrConflict(text_present, segment_empty)
    /\ IF ((GuardEnabled_ResolveRealtimeUserTranscriptFinalEmpty(text_present)) \/ (GuardEnabled_ResolveRealtimeUserTranscriptFinalStore(text_present, segment_empty)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserTranscriptFinalReplayOrConflict(text_present, segment_empty, segment_matches)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentIdentityInvalid(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present) ==
    /\ GuardEnabled_ResolveRealtimeUserContentIdentityInvalid(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentIdentityUnmaterializedPredecessor(identity_fields_valid, key_tombstoned, predecessor_materialized)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityConflict(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityReplay(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityCommitNew(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentIdentityInvalid(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentIdentityUnmaterializedPredecessor(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present) ==
    /\ GuardEnabled_ResolveRealtimeUserContentIdentityUnmaterializedPredecessor(identity_fields_valid, key_tombstoned, predecessor_materialized)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentIdentityInvalid(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityConflict(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityReplay(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityCommitNew(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentIdentityUnmaterializedPredecessor(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentIdentityConflict(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present) ==
    /\ GuardEnabled_ResolveRealtimeUserContentIdentityConflict(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentIdentityInvalid(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityUnmaterializedPredecessor(identity_fields_valid, key_tombstoned, predecessor_materialized)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityReplay(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityCommitNew(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentIdentityConflict(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentIdentityReplay(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present) ==
    /\ GuardEnabled_ResolveRealtimeUserContentIdentityReplay(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentIdentityInvalid(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityUnmaterializedPredecessor(identity_fields_valid, key_tombstoned, predecessor_materialized)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityConflict(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityCommitNew(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentIdentityReplay(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentIdentityCommitNew(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present) ==
    /\ GuardEnabled_ResolveRealtimeUserContentIdentityCommitNew(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentIdentityInvalid(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityUnmaterializedPredecessor(identity_fields_valid, key_tombstoned, predecessor_materialized)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityConflict(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available)) \/ (GuardEnabled_ResolveRealtimeUserContentIdentityReplay(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentIdentityCommitNew(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentBlobStageNew(pending_present, pending_matches_request) ==
    /\ GuardEnabled_ResolveRealtimeUserContentBlobStageNew(pending_present)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentBlobStageReuseExact(pending_present, pending_matches_request)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobStageRejectOccupied(pending_present, pending_matches_request)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentBlobStageNew(pending_present, pending_matches_request)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentBlobStageReuseExact(pending_present, pending_matches_request) ==
    /\ GuardEnabled_ResolveRealtimeUserContentBlobStageReuseExact(pending_present, pending_matches_request)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentBlobStageNew(pending_present)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobStageRejectOccupied(pending_present, pending_matches_request)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentBlobStageReuseExact(pending_present, pending_matches_request)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentBlobStageRejectOccupied(pending_present, pending_matches_request) ==
    /\ GuardEnabled_ResolveRealtimeUserContentBlobStageRejectOccupied(pending_present, pending_matches_request)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentBlobStageNew(pending_present)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobStageReuseExact(pending_present, pending_matches_request)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentBlobStageRejectOccupied(pending_present, pending_matches_request)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentBlobRecoveryNone(pending_present, request_matches_pending, pending_blob_valid) ==
    /\ GuardEnabled_ResolveRealtimeUserContentBlobRecoveryNone(pending_present)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentBlobRecoveryExact(pending_present, request_matches_pending)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobRecoveryCommitVerified(pending_present, request_matches_pending, pending_blob_valid)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobRecoveryClearInvalid(pending_present, request_matches_pending, pending_blob_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentBlobRecoveryNone(pending_present, request_matches_pending, pending_blob_valid)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentBlobRecoveryExact(pending_present, request_matches_pending, pending_blob_valid) ==
    /\ GuardEnabled_ResolveRealtimeUserContentBlobRecoveryExact(pending_present, request_matches_pending)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentBlobRecoveryNone(pending_present)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobRecoveryCommitVerified(pending_present, request_matches_pending, pending_blob_valid)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobRecoveryClearInvalid(pending_present, request_matches_pending, pending_blob_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentBlobRecoveryExact(pending_present, request_matches_pending, pending_blob_valid)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentBlobRecoveryCommitVerified(pending_present, request_matches_pending, pending_blob_valid) ==
    /\ GuardEnabled_ResolveRealtimeUserContentBlobRecoveryCommitVerified(pending_present, request_matches_pending, pending_blob_valid)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentBlobRecoveryNone(pending_present)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobRecoveryExact(pending_present, request_matches_pending)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobRecoveryClearInvalid(pending_present, request_matches_pending, pending_blob_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentBlobRecoveryCommitVerified(pending_present, request_matches_pending, pending_blob_valid)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentBlobRecoveryClearInvalid(pending_present, request_matches_pending, pending_blob_valid) ==
    /\ GuardEnabled_ResolveRealtimeUserContentBlobRecoveryClearInvalid(pending_present, request_matches_pending, pending_blob_valid)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentBlobRecoveryNone(pending_present)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobRecoveryExact(pending_present, request_matches_pending)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobRecoveryCommitVerified(pending_present, request_matches_pending, pending_blob_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentBlobRecoveryClearInvalid(pending_present, request_matches_pending, pending_blob_valid)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentBlobFinalizeNone(pending_present, pending_matches_committed) ==
    /\ GuardEnabled_ResolveRealtimeUserContentBlobFinalizeNone(pending_present)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentBlobFinalizeClearCommitted(pending_present, pending_matches_committed)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobFinalizeRejectMismatch(pending_present, pending_matches_committed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentBlobFinalizeNone(pending_present, pending_matches_committed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentBlobFinalizeClearCommitted(pending_present, pending_matches_committed) ==
    /\ GuardEnabled_ResolveRealtimeUserContentBlobFinalizeClearCommitted(pending_present, pending_matches_committed)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentBlobFinalizeNone(pending_present)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobFinalizeRejectMismatch(pending_present, pending_matches_committed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentBlobFinalizeClearCommitted(pending_present, pending_matches_committed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentBlobFinalizeRejectMismatch(pending_present, pending_matches_committed) ==
    /\ GuardEnabled_ResolveRealtimeUserContentBlobFinalizeRejectMismatch(pending_present, pending_matches_committed)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentBlobFinalizeNone(pending_present)) \/ (GuardEnabled_ResolveRealtimeUserContentBlobFinalizeClearCommitted(pending_present, pending_matches_committed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentBlobFinalizeRejectMismatch(pending_present, pending_matches_committed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentFinalEmpty(content_present, segment_empty, segment_matches) ==
    /\ GuardEnabled_ResolveRealtimeUserContentFinalEmpty(content_present)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentFinalStore(content_present, segment_empty)) \/ (GuardEnabled_ResolveRealtimeUserContentFinalReplayOrConflict(content_present, segment_empty)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentFinalEmpty(content_present, segment_empty, segment_matches)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentFinalStore(content_present, segment_empty, segment_matches) ==
    /\ GuardEnabled_ResolveRealtimeUserContentFinalStore(content_present, segment_empty)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentFinalEmpty(content_present)) \/ (GuardEnabled_ResolveRealtimeUserContentFinalReplayOrConflict(content_present, segment_empty)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentFinalStore(content_present, segment_empty, segment_matches)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeUserContentFinalReplayOrConflict(content_present, segment_empty, segment_matches) ==
    /\ GuardEnabled_ResolveRealtimeUserContentFinalReplayOrConflict(content_present, segment_empty)
    /\ IF ((GuardEnabled_ResolveRealtimeUserContentFinalEmpty(content_present)) \/ (GuardEnabled_ResolveRealtimeUserContentFinalStore(content_present, segment_empty)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeUserContentFinalReplayOrConflict(content_present, segment_empty, segment_matches)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantDeltaInvalidOrDuplicate(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present) ==
    /\ GuardEnabled_ResolveRealtimeAssistantDeltaInvalidOrDuplicate(response_id_valid, delta_id_present, delta_id_seen)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantDeltaDiscarded(response_id_valid, response_discarded, delta_id_present, delta_id_seen)) \/ (GuardEnabled_ResolveRealtimeAssistantDeltaLaneConflict(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane)) \/ (GuardEnabled_ResolveRealtimeAssistantDeltaAccepted(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantDeltaInvalidOrDuplicate(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantDeltaDiscarded(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present) ==
    /\ GuardEnabled_ResolveRealtimeAssistantDeltaDiscarded(response_id_valid, response_discarded, delta_id_present, delta_id_seen)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantDeltaInvalidOrDuplicate(response_id_valid, delta_id_present, delta_id_seen)) \/ (GuardEnabled_ResolveRealtimeAssistantDeltaLaneConflict(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane)) \/ (GuardEnabled_ResolveRealtimeAssistantDeltaAccepted(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantDeltaDiscarded(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantDeltaLaneConflict(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present) ==
    /\ GuardEnabled_ResolveRealtimeAssistantDeltaLaneConflict(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantDeltaInvalidOrDuplicate(response_id_valid, delta_id_present, delta_id_seen)) \/ (GuardEnabled_ResolveRealtimeAssistantDeltaDiscarded(response_id_valid, response_discarded, delta_id_present, delta_id_seen)) \/ (GuardEnabled_ResolveRealtimeAssistantDeltaAccepted(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantDeltaLaneConflict(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantDeltaAccepted(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present) ==
    /\ GuardEnabled_ResolveRealtimeAssistantDeltaAccepted(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantDeltaInvalidOrDuplicate(response_id_valid, delta_id_present, delta_id_seen)) \/ (GuardEnabled_ResolveRealtimeAssistantDeltaDiscarded(response_id_valid, response_discarded, delta_id_present, delta_id_seen)) \/ (GuardEnabled_ResolveRealtimeAssistantDeltaLaneConflict(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantDeltaAccepted(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantReplacementInvalid(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present) ==
    /\ GuardEnabled_ResolveRealtimeAssistantReplacementInvalid(response_id_valid)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantReplacementDiscarded(response_id_valid, response_discarded)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementLocked(response_id_valid, response_discarded, item_materialized)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementLaneConflict(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementAccepted(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantReplacementInvalid(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantReplacementDiscarded(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present) ==
    /\ GuardEnabled_ResolveRealtimeAssistantReplacementDiscarded(response_id_valid, response_discarded)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantReplacementInvalid(response_id_valid)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementLocked(response_id_valid, response_discarded, item_materialized)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementLaneConflict(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementAccepted(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantReplacementDiscarded(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantReplacementLocked(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present) ==
    /\ GuardEnabled_ResolveRealtimeAssistantReplacementLocked(response_id_valid, response_discarded, item_materialized)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantReplacementInvalid(response_id_valid)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementDiscarded(response_id_valid, response_discarded)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementLaneConflict(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementAccepted(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantReplacementLocked(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantReplacementLaneConflict(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present) ==
    /\ GuardEnabled_ResolveRealtimeAssistantReplacementLaneConflict(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantReplacementInvalid(response_id_valid)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementDiscarded(response_id_valid, response_discarded)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementLocked(response_id_valid, response_discarded, item_materialized)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementAccepted(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantReplacementLaneConflict(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantReplacementAccepted(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present) ==
    /\ GuardEnabled_ResolveRealtimeAssistantReplacementAccepted(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantReplacementInvalid(response_id_valid)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementDiscarded(response_id_valid, response_discarded)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementLocked(response_id_valid, response_discarded, item_materialized)) \/ (GuardEnabled_ResolveRealtimeAssistantReplacementLaneConflict(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantReplacementAccepted(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantTurnCompletedInvalid(response_id_valid, response_discarded, stop_reason) ==
    /\ GuardEnabled_ResolveRealtimeAssistantTurnCompletedInvalid(response_id_valid)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantTurnCompletedDiscard(response_id_valid, response_discarded, stop_reason)) \/ (GuardEnabled_ResolveRealtimeAssistantTurnCompletedToolUse(response_id_valid, response_discarded, stop_reason)) \/ (GuardEnabled_ResolveRealtimeAssistantTurnCompletedRecord(response_id_valid, response_discarded, stop_reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantTurnCompletedInvalid(response_id_valid, response_discarded, stop_reason)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantTurnCompletedDiscard(response_id_valid, response_discarded, stop_reason) ==
    /\ GuardEnabled_ResolveRealtimeAssistantTurnCompletedDiscard(response_id_valid, response_discarded, stop_reason)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantTurnCompletedInvalid(response_id_valid)) \/ (GuardEnabled_ResolveRealtimeAssistantTurnCompletedToolUse(response_id_valid, response_discarded, stop_reason)) \/ (GuardEnabled_ResolveRealtimeAssistantTurnCompletedRecord(response_id_valid, response_discarded, stop_reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantTurnCompletedDiscard(response_id_valid, response_discarded, stop_reason)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantTurnCompletedToolUse(response_id_valid, response_discarded, stop_reason) ==
    /\ GuardEnabled_ResolveRealtimeAssistantTurnCompletedToolUse(response_id_valid, response_discarded, stop_reason)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantTurnCompletedInvalid(response_id_valid)) \/ (GuardEnabled_ResolveRealtimeAssistantTurnCompletedDiscard(response_id_valid, response_discarded, stop_reason)) \/ (GuardEnabled_ResolveRealtimeAssistantTurnCompletedRecord(response_id_valid, response_discarded, stop_reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantTurnCompletedToolUse(response_id_valid, response_discarded, stop_reason)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantTurnCompletedRecord(response_id_valid, response_discarded, stop_reason) ==
    /\ GuardEnabled_ResolveRealtimeAssistantTurnCompletedRecord(response_id_valid, response_discarded, stop_reason)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantTurnCompletedInvalid(response_id_valid)) \/ (GuardEnabled_ResolveRealtimeAssistantTurnCompletedDiscard(response_id_valid, response_discarded, stop_reason)) \/ (GuardEnabled_ResolveRealtimeAssistantTurnCompletedToolUse(response_id_valid, response_discarded, stop_reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantTurnCompletedRecord(response_id_valid, response_discarded, stop_reason)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantPlaybackSnapshot(target_matches, snapshot_present, response_discarded, item_materialized, requested_lane) ==
    /\ ResolveRealtimeAssistantPlaybackSnapshot(target_matches, snapshot_present, response_discarded, item_materialized, requested_lane)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantTurnInterruptedInvalid(response_id_valid) ==
    /\ GuardEnabled_ResolveRealtimeAssistantTurnInterruptedInvalid(response_id_valid)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantTurnInterruptedValid(response_id_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantTurnInterruptedInvalid(response_id_valid)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeAssistantTurnInterruptedValid(response_id_valid) ==
    /\ GuardEnabled_ResolveRealtimeAssistantTurnInterruptedValid(response_id_valid)
    /\ IF ((GuardEnabled_ResolveRealtimeAssistantTurnInterruptedInvalid(response_id_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeAssistantTurnInterruptedValid(response_id_valid)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeMaterializeAlreadyDone(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed) ==
    /\ GuardEnabled_ResolveRealtimeMaterializeAlreadyDone(item_materialized)
    /\ IF ((GuardEnabled_ResolveRealtimeMaterializeWaitForPredecessor(item_materialized, predecessor_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeSkipped(item_materialized, predecessor_materialized, item_skipped)) \/ (GuardEnabled_ResolveRealtimeMaterializeWaitForReadyText(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present)) \/ (GuardEnabled_ResolveRealtimeMaterializeUser(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistant(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistantMissingCompletion(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeMaterializeAlreadyDone(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeMaterializeWaitForPredecessor(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed) ==
    /\ GuardEnabled_ResolveRealtimeMaterializeWaitForPredecessor(item_materialized, predecessor_materialized)
    /\ IF ((GuardEnabled_ResolveRealtimeMaterializeAlreadyDone(item_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeSkipped(item_materialized, predecessor_materialized, item_skipped)) \/ (GuardEnabled_ResolveRealtimeMaterializeWaitForReadyText(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present)) \/ (GuardEnabled_ResolveRealtimeMaterializeUser(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistant(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistantMissingCompletion(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeMaterializeWaitForPredecessor(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeMaterializeSkipped(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed) ==
    /\ GuardEnabled_ResolveRealtimeMaterializeSkipped(item_materialized, predecessor_materialized, item_skipped)
    /\ IF ((GuardEnabled_ResolveRealtimeMaterializeAlreadyDone(item_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeWaitForPredecessor(item_materialized, predecessor_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeWaitForReadyText(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present)) \/ (GuardEnabled_ResolveRealtimeMaterializeUser(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistant(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistantMissingCompletion(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeMaterializeSkipped(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeMaterializeWaitForReadyText(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed) ==
    /\ GuardEnabled_ResolveRealtimeMaterializeWaitForReadyText(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present)
    /\ IF ((GuardEnabled_ResolveRealtimeMaterializeAlreadyDone(item_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeWaitForPredecessor(item_materialized, predecessor_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeSkipped(item_materialized, predecessor_materialized, item_skipped)) \/ (GuardEnabled_ResolveRealtimeMaterializeUser(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistant(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistantMissingCompletion(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeMaterializeWaitForReadyText(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeMaterializeUser(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed) ==
    /\ GuardEnabled_ResolveRealtimeMaterializeUser(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role)
    /\ IF ((GuardEnabled_ResolveRealtimeMaterializeAlreadyDone(item_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeWaitForPredecessor(item_materialized, predecessor_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeSkipped(item_materialized, predecessor_materialized, item_skipped)) \/ (GuardEnabled_ResolveRealtimeMaterializeWaitForReadyText(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistant(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistantMissingCompletion(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeMaterializeUser(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeMaterializeAssistant(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed) ==
    /\ GuardEnabled_ResolveRealtimeMaterializeAssistant(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)
    /\ IF ((GuardEnabled_ResolveRealtimeMaterializeAlreadyDone(item_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeWaitForPredecessor(item_materialized, predecessor_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeSkipped(item_materialized, predecessor_materialized, item_skipped)) \/ (GuardEnabled_ResolveRealtimeMaterializeWaitForReadyText(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present)) \/ (GuardEnabled_ResolveRealtimeMaterializeUser(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistantMissingCompletion(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeMaterializeAssistant(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRealtimeMaterializeAssistantMissingCompletion(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed) ==
    /\ GuardEnabled_ResolveRealtimeMaterializeAssistantMissingCompletion(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)
    /\ IF ((GuardEnabled_ResolveRealtimeMaterializeAlreadyDone(item_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeWaitForPredecessor(item_materialized, predecessor_materialized)) \/ (GuardEnabled_ResolveRealtimeMaterializeSkipped(item_materialized, predecessor_materialized, item_skipped)) \/ (GuardEnabled_ResolveRealtimeMaterializeWaitForReadyText(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present)) \/ (GuardEnabled_ResolveRealtimeMaterializeUser(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role)) \/ (GuardEnabled_ResolveRealtimeMaterializeAssistant(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRealtimeMaterializeAssistantMissingCompletion(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeRestoreRealtimeTranscriptState(item_count, first_seen_count, first_seen_unique_count, every_item_has_order_entry, every_order_entry_has_item, all_materialized_predecessor_references_exist, no_self_predecessor_references, causal_graph_acyclic, all_materialized_items_have_materialized_ancestry, all_identity_fields_valid, all_user_content_identity_keys_match, all_user_content_identity_fields_valid, all_user_content_identity_item_ids_unique, all_user_content_identities_reference_materialized_user_items, all_user_content_tombstones_valid, user_content_identities_and_tombstones_disjoint, pending_user_content_blob_fields_valid, pending_user_content_blob_uncommitted, all_delta_ids_valid, all_completion_response_ids_valid, all_discarded_response_ids_valid, all_materialized_items_were_ready_or_skipped, all_assistant_items_have_response_unless_skipped, all_ready_assistant_items_have_completion_or_are_skipped, all_materialized_assistant_completions_consumed, all_completed_assistant_text_items_are_ready_or_materialized_or_skipped, all_discarded_assistant_items_are_skipped_or_materialized) ==
    /\ AuthorizeRestoreRealtimeTranscriptState(item_count, first_seen_count, first_seen_unique_count, every_item_has_order_entry, every_order_entry_has_item, all_materialized_predecessor_references_exist, no_self_predecessor_references, causal_graph_acyclic, all_materialized_items_have_materialized_ancestry, all_identity_fields_valid, all_user_content_identity_keys_match, all_user_content_identity_fields_valid, all_user_content_identity_item_ids_unique, all_user_content_identities_reference_materialized_user_items, all_user_content_tombstones_valid, user_content_identities_and_tombstones_disjoint, pending_user_content_blob_fields_valid, pending_user_content_blob_uncommitted, all_delta_ids_valid, all_completion_response_ids_valid, all_discarded_response_ids_valid, all_materialized_items_were_ready_or_skipped, all_assistant_items_have_response_unless_skipped, all_ready_assistant_items_have_completion_or_are_skipped, all_materialized_assistant_completions_consumed, all_completed_assistant_text_items_are_ready_or_materialized_or_skipped, all_discarded_assistant_items_are_skipped_or_materialized)
    /\ ambiguous_transition' = FALSE

Checked_AdmitLiveInteractionTranscript(session_id, channel_id, interaction_id) ==
    /\ AdmitLiveInteractionTranscript(session_id, channel_id, interaction_id)
    /\ ambiguous_transition' = FALSE

Checked_StageLiveProvisionalUserTranscript(session_id, channel_id, interaction_id, provisional_has_content) ==
    /\ StageLiveProvisionalUserTranscript(session_id, channel_id, interaction_id, provisional_has_content)
    /\ ambiguous_transition' = FALSE

Checked_ReconcileLiveFinalUserTranscript(session_id, channel_id, interaction_id, reconciliation) ==
    /\ ReconcileLiveFinalUserTranscript(session_id, channel_id, interaction_id, reconciliation)
    /\ ambiguous_transition' = FALSE

Checked_CompleteLiveInteractionTranscript(session_id, channel_id, interaction_id) ==
    /\ CompleteLiveInteractionTranscript(session_id, channel_id, interaction_id)
    /\ ambiguous_transition' = FALSE

Checked_AdmitLiveAssistantPlaybackTarget(session_id, channel_id, interaction_id, response_id, item_id, content_index) ==
    /\ AdmitLiveAssistantPlaybackTarget(session_id, channel_id, interaction_id, response_id, item_id, content_index)
    /\ ambiguous_transition' = FALSE

Checked_RecoverLiveAssistantPlaybackTarget(session_id, channel_id, interaction_id, response_id, item_id, content_index) ==
    /\ RecoverLiveAssistantPlaybackTarget(session_id, channel_id, interaction_id, response_id, item_id, content_index)
    /\ ambiguous_transition' = FALSE

Checked_ResolveLiveAssistantPlaybackOnChannelClose(session_id, channel_id, interaction_id, response_id, item_id, content_index) ==
    /\ ResolveLiveAssistantPlaybackOnChannelClose(session_id, channel_id, interaction_id, response_id, item_id, content_index)
    /\ ambiguous_transition' = FALSE

Checked_ObserveLiveAssistantPlaybackSnapshot(session_id, channel_id, interaction_id, response_id, item_id, content_index, snapshot_chars, snapshot_digest, canonical_chars, canonical_digest, prefix_matches_snapshot, observation_only) ==
    /\ ObserveLiveAssistantPlaybackSnapshot(session_id, channel_id, interaction_id, response_id, item_id, content_index, snapshot_chars, snapshot_digest, canonical_chars, canonical_digest, prefix_matches_snapshot, observation_only)
    /\ ambiguous_transition' = FALSE

Checked_ObserveLiveAssistantPlaybackFinalPendingTerminal(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative) ==
    /\ GuardEnabled_ObserveLiveAssistantPlaybackFinalPendingTerminal(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)
    /\ IF ((GuardEnabled_ObserveLiveAssistantPlaybackFinalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)) \/ (GuardEnabled_ObserveLiveAssistantPlaybackFinalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveLiveAssistantPlaybackFinalPendingTerminal(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)
            /\ ambiguous_transition' = FALSE

Checked_RecoverLiveAssistantPlaybackFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest) ==
    /\ RecoverLiveAssistantPlaybackFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest)
    /\ ambiguous_transition' = FALSE

Checked_ObserveLiveAssistantPlaybackTerminalPendingFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative) ==
    /\ GuardEnabled_ObserveLiveAssistantPlaybackTerminalPendingFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
    /\ IF ((GuardEnabled_ObserveLiveAssistantPlaybackTerminalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)) \/ (GuardEnabled_ObserveLiveAssistantPlaybackTerminalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)) \/ (GuardEnabled_ObserveLiveAssistantPlaybackUnmeasured(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveLiveAssistantPlaybackTerminalPendingFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
            /\ ambiguous_transition' = FALSE

Checked_RecoverLiveAssistantPlaybackTerminal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest) ==
    /\ RecoverLiveAssistantPlaybackTerminal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest)
    /\ ambiguous_transition' = FALSE

Checked_ObserveLiveAssistantPlaybackFinalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative) ==
    /\ GuardEnabled_ObserveLiveAssistantPlaybackFinalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)
    /\ IF ((GuardEnabled_ObserveLiveAssistantPlaybackFinalPendingTerminal(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)) \/ (GuardEnabled_ObserveLiveAssistantPlaybackFinalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveLiveAssistantPlaybackFinalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)
            /\ ambiguous_transition' = FALSE

Checked_ObserveLiveAssistantPlaybackFinalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative) ==
    /\ GuardEnabled_ObserveLiveAssistantPlaybackFinalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)
    /\ IF ((GuardEnabled_ObserveLiveAssistantPlaybackFinalPendingTerminal(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)) \/ (GuardEnabled_ObserveLiveAssistantPlaybackFinalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveLiveAssistantPlaybackFinalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)
            /\ ambiguous_transition' = FALSE

Checked_ObserveLiveAssistantPlaybackTerminalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative) ==
    /\ GuardEnabled_ObserveLiveAssistantPlaybackTerminalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
    /\ IF ((GuardEnabled_ObserveLiveAssistantPlaybackTerminalPendingFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)) \/ (GuardEnabled_ObserveLiveAssistantPlaybackTerminalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)) \/ (GuardEnabled_ObserveLiveAssistantPlaybackUnmeasured(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveLiveAssistantPlaybackTerminalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
            /\ ambiguous_transition' = FALSE

Checked_ObserveLiveAssistantPlaybackTerminalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative) ==
    /\ GuardEnabled_ObserveLiveAssistantPlaybackTerminalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
    /\ IF ((GuardEnabled_ObserveLiveAssistantPlaybackTerminalPendingFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)) \/ (GuardEnabled_ObserveLiveAssistantPlaybackTerminalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)) \/ (GuardEnabled_ObserveLiveAssistantPlaybackUnmeasured(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveLiveAssistantPlaybackTerminalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
            /\ ambiguous_transition' = FALSE

Checked_ObserveLiveAssistantPlaybackUnmeasured(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative) ==
    /\ GuardEnabled_ObserveLiveAssistantPlaybackUnmeasured(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
    /\ IF ((GuardEnabled_ObserveLiveAssistantPlaybackTerminalPendingFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)) \/ (GuardEnabled_ObserveLiveAssistantPlaybackTerminalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)) \/ (GuardEnabled_ObserveLiveAssistantPlaybackTerminalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveLiveAssistantPlaybackUnmeasured(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLiveContextCommittedRow(session_id, canonical_row_sequence, row_kind, provenance, content_digest, store_commit_authority) ==
    /\ ClassifyLiveContextCommittedRow(session_id, canonical_row_sequence, row_kind, provenance, content_digest, store_commit_authority)
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeSessionMetadataPersist(schema_version, model_present) ==
    /\ AuthorizeSessionMetadataPersist(schema_version, model_present)
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeSessionBuildStatePersist(mob_tool_authority_context_present, mob_tool_authority_context_generated) ==
    /\ AuthorizeSessionBuildStatePersist(mob_tool_authority_context_present, mob_tool_authority_context_generated)
    /\ ambiguous_transition' = FALSE

Checked_RestoreSessionBuildState ==
    /\ RestoreSessionBuildState
    /\ ambiguous_transition' = FALSE

Checked_ResolvePendingContinuationWithBoundary(session_tail, staged_tool_result_count) ==
    /\ GuardEnabled_ResolvePendingContinuationWithBoundary(session_tail, staged_tool_result_count)
    /\ IF ((GuardEnabled_ResolvePendingContinuationWithoutBoundary(session_tail, staged_tool_result_count)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolvePendingContinuationWithBoundary(session_tail, staged_tool_result_count)
            /\ ambiguous_transition' = FALSE

Checked_ResolvePendingContinuationWithoutBoundary(session_tail, staged_tool_result_count) ==
    /\ GuardEnabled_ResolvePendingContinuationWithoutBoundary(session_tail, staged_tool_result_count)
    /\ IF ((GuardEnabled_ResolvePendingContinuationWithBoundary(session_tail, staged_tool_result_count)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolvePendingContinuationWithoutBoundary(session_tail, staged_tool_result_count)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ GuardEnabled_AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present)
    /\ IF ((GuardEnabled_AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStored(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ GuardEnabled_AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase)
    /\ IF ((GuardEnabled_AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStored(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
    /\ IF ((GuardEnabled_AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStored(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
    /\ IF ((GuardEnabled_AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStored(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeSessionResumeOverridesAcceptUseOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
    /\ IF ((GuardEnabled_AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStored(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeSessionResumeOverridesAcceptUseOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
    /\ IF ((GuardEnabled_AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStored(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeSessionResumeOverridesAcceptRetainStored(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStored(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
    /\ IF ((GuardEnabled_AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeSessionResumeOverridesAcceptRetainStored(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase) ==
    /\ GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
    /\ IF ((GuardEnabled_AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)) \/ (GuardEnabled_AuthorizeSessionResumeOverridesAcceptRetainStored(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLiveSessionAuthorityLive(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived) ==
    /\ GuardEnabled_ClassifyLiveSessionAuthorityLive(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)
    /\ IF ((GuardEnabled_ClassifyLiveSessionAuthorityDurableArchived(stored_is_archived)) \/ (GuardEnabled_ClassifyLiveSessionAuthorityDurableUncommitted(live_has_uncommitted_transcript, stored_is_archived)) \/ (GuardEnabled_ClassifyLiveSessionAuthorityDurableRevision(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLiveSessionAuthorityLive(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLiveSessionAuthorityDurableArchived(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived) ==
    /\ GuardEnabled_ClassifyLiveSessionAuthorityDurableArchived(stored_is_archived)
    /\ IF ((GuardEnabled_ClassifyLiveSessionAuthorityLive(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)) \/ (GuardEnabled_ClassifyLiveSessionAuthorityDurableUncommitted(live_has_uncommitted_transcript, stored_is_archived)) \/ (GuardEnabled_ClassifyLiveSessionAuthorityDurableRevision(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLiveSessionAuthorityDurableArchived(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLiveSessionAuthorityDurableUncommitted(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived) ==
    /\ GuardEnabled_ClassifyLiveSessionAuthorityDurableUncommitted(live_has_uncommitted_transcript, stored_is_archived)
    /\ IF ((GuardEnabled_ClassifyLiveSessionAuthorityLive(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)) \/ (GuardEnabled_ClassifyLiveSessionAuthorityDurableArchived(stored_is_archived)) \/ (GuardEnabled_ClassifyLiveSessionAuthorityDurableRevision(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLiveSessionAuthorityDurableUncommitted(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyLiveSessionAuthorityDurableRevision(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived) ==
    /\ GuardEnabled_ClassifyLiveSessionAuthorityDurableRevision(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)
    /\ IF ((GuardEnabled_ClassifyLiveSessionAuthorityLive(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)) \/ (GuardEnabled_ClassifyLiveSessionAuthorityDurableArchived(stored_is_archived)) \/ (GuardEnabled_ClassifyLiveSessionAuthorityDurableUncommitted(live_has_uncommitted_transcript, stored_is_archived)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyLiveSessionAuthorityDurableRevision(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)
            /\ ambiguous_transition' = FALSE

Checked_RecoverSessionFromStoreAuthorized(session_id, has_metadata, has_build_state, runtime_projection_quarantined) ==
    /\ GuardEnabled_RecoverSessionFromStoreAuthorized(has_metadata, has_build_state, runtime_projection_quarantined)
    /\ IF ((GuardEnabled_RecoverSessionFromStoreUnrecoverable(has_metadata, has_build_state, runtime_projection_quarantined)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecoverSessionFromStoreAuthorized(session_id, has_metadata, has_build_state, runtime_projection_quarantined)
            /\ ambiguous_transition' = FALSE

Checked_RecoverSessionFromStoreUnrecoverable(session_id, has_metadata, has_build_state, runtime_projection_quarantined) ==
    /\ GuardEnabled_RecoverSessionFromStoreUnrecoverable(has_metadata, has_build_state, runtime_projection_quarantined)
    /\ IF ((GuardEnabled_RecoverSessionFromStoreAuthorized(has_metadata, has_build_state, runtime_projection_quarantined)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecoverSessionFromStoreUnrecoverable(session_id, has_metadata, has_build_state, runtime_projection_quarantined)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDurableTailCompleted(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open) ==
    /\ GuardEnabled_ClassifyDurableTailCompleted(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor)
    /\ IF ((GuardEnabled_ClassifyDurableTailRepairable(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)) \/ (GuardEnabled_ClassifyDurableTailContinuable(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)) \/ (GuardEnabled_ClassifyDurableTailAmbiguous(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDurableTailCompleted(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDurableTailRepairable(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open) ==
    /\ GuardEnabled_ClassifyDurableTailRepairable(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)
    /\ IF ((GuardEnabled_ClassifyDurableTailCompleted(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor)) \/ (GuardEnabled_ClassifyDurableTailContinuable(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)) \/ (GuardEnabled_ClassifyDurableTailAmbiguous(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDurableTailRepairable(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDurableTailContinuable(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open) ==
    /\ GuardEnabled_ClassifyDurableTailContinuable(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)
    /\ IF ((GuardEnabled_ClassifyDurableTailCompleted(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor)) \/ (GuardEnabled_ClassifyDurableTailRepairable(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)) \/ (GuardEnabled_ClassifyDurableTailAmbiguous(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDurableTailContinuable(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDurableTailAmbiguous(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open) ==
    /\ GuardEnabled_ClassifyDurableTailAmbiguous(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor)
    /\ IF ((GuardEnabled_ClassifyDurableTailCompleted(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor)) \/ (GuardEnabled_ClassifyDurableTailRepairable(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)) \/ (GuardEnabled_ClassifyDurableTailContinuable(relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDurableTailAmbiguous(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRuntimeCheckpointProjectionActive(session_id) ==
    /\ GuardEnabled_ResolveRuntimeCheckpointProjectionActive(session_id)
    /\ IF ((GuardEnabled_ResolveRuntimeCheckpointProjectionArchived(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRuntimeCheckpointProjectionActive(session_id)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRuntimeCheckpointProjectionArchived(session_id) ==
    /\ GuardEnabled_ResolveRuntimeCheckpointProjectionArchived(session_id)
    /\ IF ((GuardEnabled_ResolveRuntimeCheckpointProjectionActive(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRuntimeCheckpointProjectionArchived(session_id)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSessionDocumentLifecycleMergeArchivedAbsorbing(session_id, authority_archived, candidate_archived) ==
    /\ GuardEnabled_ResolveSessionDocumentLifecycleMergeArchivedAbsorbing(authority_archived, candidate_archived)
    /\ IF ((GuardEnabled_ResolveSessionDocumentLifecycleMergeAuthority(authority_archived, candidate_archived)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSessionDocumentLifecycleMergeArchivedAbsorbing(session_id, authority_archived, candidate_archived)
            /\ ambiguous_transition' = FALSE

Checked_ResolveSessionDocumentLifecycleMergeAuthority(session_id, authority_archived, candidate_archived) ==
    /\ GuardEnabled_ResolveSessionDocumentLifecycleMergeAuthority(authority_archived, candidate_archived)
    /\ IF ((GuardEnabled_ResolveSessionDocumentLifecycleMergeArchivedAbsorbing(authority_archived, candidate_archived)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveSessionDocumentLifecycleMergeAuthority(session_id, authority_archived, candidate_archived)
            /\ ambiguous_transition' = FALSE

Checked_ApplyPendingToolResults(session_id, result_count) ==
    /\ ApplyPendingToolResults(session_id, result_count)
    /\ ambiguous_transition' = FALSE

Checked_TranscriptEditFork(session_id, fork_or_rewrite_directive) ==
    /\ GuardEnabled_TranscriptEditFork(fork_or_rewrite_directive)
    /\ IF ((GuardEnabled_TranscriptEditRewrite(fork_or_rewrite_directive)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TranscriptEditFork(session_id, fork_or_rewrite_directive)
            /\ ambiguous_transition' = FALSE

Checked_TranscriptEditRewrite(session_id, fork_or_rewrite_directive) ==
    /\ GuardEnabled_TranscriptEditRewrite(fork_or_rewrite_directive)
    /\ IF ((GuardEnabled_TranscriptEditFork(fork_or_rewrite_directive)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TranscriptEditRewrite(session_id, fork_or_rewrite_directive)
            /\ ambiguous_transition' = FALSE

Checked_RecoverSessionLifecycleTerminal(session_id, terminal) ==
    /\ RecoverSessionLifecycleTerminal(session_id, terminal)
    /\ ambiguous_transition' = FALSE

Checked_ReviveArchivedSessionDocument(session_id) ==
    /\ ReviveArchivedSessionDocument(session_id)
    /\ ambiguous_transition' = FALSE

Checked_ArchiveSessionDocumentActive(session_id, runtime_backed, durable_document_present, runtime_observation) ==
    /\ GuardEnabled_ArchiveSessionDocumentActive(session_id)
    /\ IF ((GuardEnabled_ArchiveSessionDocumentAlreadyArchived(session_id, runtime_observation)) \/ (GuardEnabled_ArchiveSessionDocumentCompleteRetire(session_id, runtime_observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ArchiveSessionDocumentActive(session_id, runtime_backed, durable_document_present, runtime_observation)
            /\ ambiguous_transition' = FALSE

Checked_ArchiveSessionDocumentAlreadyArchived(session_id, runtime_backed, durable_document_present, runtime_observation) ==
    /\ GuardEnabled_ArchiveSessionDocumentAlreadyArchived(session_id, runtime_observation)
    /\ IF ((GuardEnabled_ArchiveSessionDocumentActive(session_id)) \/ (GuardEnabled_ArchiveSessionDocumentCompleteRetire(session_id, runtime_observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ArchiveSessionDocumentAlreadyArchived(session_id, runtime_backed, durable_document_present, runtime_observation)
            /\ ambiguous_transition' = FALSE

Checked_ArchiveSessionDocumentCompleteRetire(session_id, runtime_backed, durable_document_present, runtime_observation) ==
    /\ GuardEnabled_ArchiveSessionDocumentCompleteRetire(session_id, runtime_observation)
    /\ IF ((GuardEnabled_ArchiveSessionDocumentActive(session_id)) \/ (GuardEnabled_ArchiveSessionDocumentAlreadyArchived(session_id, runtime_observation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ArchiveSessionDocumentCompleteRetire(session_id, runtime_backed, durable_document_present, runtime_observation)
            /\ ambiguous_transition' = FALSE

Checked_RecoverSessionInstructionState(session_id, owner, owner_mob, target_generation, entry_sequence) ==
    /\ RecoverSessionInstructionState(session_id, owner, owner_mob, target_generation, entry_sequence)
    /\ ambiguous_transition' = FALSE

Checked_RecoverSessionInstructionTarget(session_id, revision, effect, digest, bytes) ==
    /\ RecoverSessionInstructionTarget(session_id, revision, effect, digest, bytes)
    /\ ambiguous_transition' = FALSE

Checked_RecoverSessionInstructionEffective(session_id, revision, effect, digest, bytes, generation, last_entry_sequence) ==
    /\ RecoverSessionInstructionEffective(session_id, revision, effect, digest, bytes, generation, last_entry_sequence)
    /\ ambiguous_transition' = FALSE

Checked_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ GuardEnabled_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes)
    /\ IF ((GuardEnabled_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation)) \/ (GuardEnabled_RecordInstructionTargetOwnedBySession(session_id, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ GuardEnabled_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)
    /\ IF ((GuardEnabled_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation)) \/ (GuardEnabled_RecordInstructionTargetOwnedBySession(session_id, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ GuardEnabled_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)
    /\ IF ((GuardEnabled_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation)) \/ (GuardEnabled_RecordInstructionTargetOwnedBySession(session_id, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ GuardEnabled_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation)
    /\ IF ((GuardEnabled_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetOwnedBySession(session_id, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_RecordInstructionTargetOwnedBySession(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ GuardEnabled_RecordInstructionTargetOwnedBySession(session_id, member_bound)
    /\ IF ((GuardEnabled_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation)) \/ (GuardEnabled_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordInstructionTargetOwnedBySession(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ GuardEnabled_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
    /\ IF ((GuardEnabled_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation)) \/ (GuardEnabled_RecordInstructionTargetOwnedBySession(session_id, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ GuardEnabled_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
    /\ IF ((GuardEnabled_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation)) \/ (GuardEnabled_RecordInstructionTargetOwnedBySession(session_id, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ GuardEnabled_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
    /\ IF ((GuardEnabled_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation)) \/ (GuardEnabled_RecordInstructionTargetOwnedBySession(session_id, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound) ==
    /\ GuardEnabled_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id)
    /\ IF ((GuardEnabled_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes)) \/ (GuardEnabled_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation)) \/ (GuardEnabled_RecordInstructionTargetOwnedBySession(session_id, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)) \/ (GuardEnabled_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordInstructionTargetOwnedByOtherMob(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ GuardEnabled_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound)
    /\ IF ((GuardEnabled_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionStale(session_id, slot, revision, member_bound)) \/ (GuardEnabled_SetSessionInstructionOwnedByMob(session_id)) \/ (GuardEnabled_SetSessionInstructionMemberSession(session_id, member_bound)) \/ (GuardEnabled_SetSessionInstructionSlotLimitExceeded(session_id, slot, effect, member_bound)) \/ (GuardEnabled_SetSessionInstructionUnknownSlot(session_id, slot, effect, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ GuardEnabled_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound)
    /\ IF ((GuardEnabled_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionStale(session_id, slot, revision, member_bound)) \/ (GuardEnabled_SetSessionInstructionOwnedByMob(session_id)) \/ (GuardEnabled_SetSessionInstructionMemberSession(session_id, member_bound)) \/ (GuardEnabled_SetSessionInstructionSlotLimitExceeded(session_id, slot, effect, member_bound)) \/ (GuardEnabled_SetSessionInstructionUnknownSlot(session_id, slot, effect, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ GuardEnabled_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)
    /\ IF ((GuardEnabled_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionStale(session_id, slot, revision, member_bound)) \/ (GuardEnabled_SetSessionInstructionOwnedByMob(session_id)) \/ (GuardEnabled_SetSessionInstructionMemberSession(session_id, member_bound)) \/ (GuardEnabled_SetSessionInstructionSlotLimitExceeded(session_id, slot, effect, member_bound)) \/ (GuardEnabled_SetSessionInstructionUnknownSlot(session_id, slot, effect, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ GuardEnabled_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, member_bound)
    /\ IF ((GuardEnabled_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionStale(session_id, slot, revision, member_bound)) \/ (GuardEnabled_SetSessionInstructionOwnedByMob(session_id)) \/ (GuardEnabled_SetSessionInstructionMemberSession(session_id, member_bound)) \/ (GuardEnabled_SetSessionInstructionSlotLimitExceeded(session_id, slot, effect, member_bound)) \/ (GuardEnabled_SetSessionInstructionUnknownSlot(session_id, slot, effect, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, body_bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ GuardEnabled_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, member_bound)
    /\ IF ((GuardEnabled_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionStale(session_id, slot, revision, member_bound)) \/ (GuardEnabled_SetSessionInstructionOwnedByMob(session_id)) \/ (GuardEnabled_SetSessionInstructionMemberSession(session_id, member_bound)) \/ (GuardEnabled_SetSessionInstructionSlotLimitExceeded(session_id, slot, effect, member_bound)) \/ (GuardEnabled_SetSessionInstructionUnknownSlot(session_id, slot, effect, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SetSessionInstructionConflict(session_id, slot, revision, effect, digest, body_bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_SetSessionInstructionStale(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ GuardEnabled_SetSessionInstructionStale(session_id, slot, revision, member_bound)
    /\ IF ((GuardEnabled_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionOwnedByMob(session_id)) \/ (GuardEnabled_SetSessionInstructionMemberSession(session_id, member_bound)) \/ (GuardEnabled_SetSessionInstructionSlotLimitExceeded(session_id, slot, effect, member_bound)) \/ (GuardEnabled_SetSessionInstructionUnknownSlot(session_id, slot, effect, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SetSessionInstructionStale(session_id, slot, revision, effect, digest, body_bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_SetSessionInstructionOwnedByMob(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ GuardEnabled_SetSessionInstructionOwnedByMob(session_id)
    /\ IF ((GuardEnabled_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionStale(session_id, slot, revision, member_bound)) \/ (GuardEnabled_SetSessionInstructionMemberSession(session_id, member_bound)) \/ (GuardEnabled_SetSessionInstructionSlotLimitExceeded(session_id, slot, effect, member_bound)) \/ (GuardEnabled_SetSessionInstructionUnknownSlot(session_id, slot, effect, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SetSessionInstructionOwnedByMob(session_id, slot, revision, effect, digest, body_bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_SetSessionInstructionMemberSession(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ GuardEnabled_SetSessionInstructionMemberSession(session_id, member_bound)
    /\ IF ((GuardEnabled_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionStale(session_id, slot, revision, member_bound)) \/ (GuardEnabled_SetSessionInstructionOwnedByMob(session_id)) \/ (GuardEnabled_SetSessionInstructionSlotLimitExceeded(session_id, slot, effect, member_bound)) \/ (GuardEnabled_SetSessionInstructionUnknownSlot(session_id, slot, effect, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SetSessionInstructionMemberSession(session_id, slot, revision, effect, digest, body_bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_SetSessionInstructionSlotLimitExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ GuardEnabled_SetSessionInstructionSlotLimitExceeded(session_id, slot, effect, member_bound)
    /\ IF ((GuardEnabled_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionStale(session_id, slot, revision, member_bound)) \/ (GuardEnabled_SetSessionInstructionOwnedByMob(session_id)) \/ (GuardEnabled_SetSessionInstructionMemberSession(session_id, member_bound)) \/ (GuardEnabled_SetSessionInstructionUnknownSlot(session_id, slot, effect, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SetSessionInstructionSlotLimitExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_SetSessionInstructionUnknownSlot(session_id, slot, revision, effect, digest, body_bytes, member_bound) ==
    /\ GuardEnabled_SetSessionInstructionUnknownSlot(session_id, slot, effect, member_bound)
    /\ IF ((GuardEnabled_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, member_bound)) \/ (GuardEnabled_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, member_bound)) \/ (GuardEnabled_SetSessionInstructionStale(session_id, slot, revision, member_bound)) \/ (GuardEnabled_SetSessionInstructionOwnedByMob(session_id)) \/ (GuardEnabled_SetSessionInstructionMemberSession(session_id, member_bound)) \/ (GuardEnabled_SetSessionInstructionSlotLimitExceeded(session_id, slot, effect, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SetSessionInstructionUnknownSlot(session_id, slot, revision, effect, digest, body_bytes, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_RebindInstructionOwner(session_id, owner, mob_id, member_bound) ==
    /\ GuardEnabled_RebindInstructionOwner(session_id, owner, mob_id)
    /\ IF ((GuardEnabled_RebindInstructionOwnerUnowned(session_id, owner, mob_id, member_bound)) \/ (GuardEnabled_RebindInstructionOwnerMemberSession(session_id, owner, mob_id, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RebindInstructionOwner(session_id, owner, mob_id, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_RebindInstructionOwnerUnowned(session_id, owner, mob_id, member_bound) ==
    /\ GuardEnabled_RebindInstructionOwnerUnowned(session_id, owner, mob_id, member_bound)
    /\ IF ((GuardEnabled_RebindInstructionOwner(session_id, owner, mob_id)) \/ (GuardEnabled_RebindInstructionOwnerMemberSession(session_id, owner, mob_id, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RebindInstructionOwnerUnowned(session_id, owner, mob_id, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_RebindInstructionOwnerMemberSession(session_id, owner, mob_id, member_bound) ==
    /\ GuardEnabled_RebindInstructionOwnerMemberSession(session_id, owner, mob_id, member_bound)
    /\ IF ((GuardEnabled_RebindInstructionOwner(session_id, owner, mob_id)) \/ (GuardEnabled_RebindInstructionOwnerUnowned(session_id, owner, mob_id, member_bound)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RebindInstructionOwnerMemberSession(session_id, owner, mob_id, member_bound)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseInstructionTarget(session_id, mob_id) ==
    /\ GuardEnabled_ReleaseInstructionTarget(session_id, mob_id)
    /\ IF ((GuardEnabled_ReleaseInstructionTargetAlreadyUnowned(session_id)) \/ (GuardEnabled_ReleaseInstructionTargetOwnedByOtherMob(session_id, mob_id)) \/ (GuardEnabled_ReleaseInstructionTargetOwnedBySession(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseInstructionTarget(session_id, mob_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseInstructionTargetAlreadyUnowned(session_id, mob_id) ==
    /\ GuardEnabled_ReleaseInstructionTargetAlreadyUnowned(session_id)
    /\ IF ((GuardEnabled_ReleaseInstructionTarget(session_id, mob_id)) \/ (GuardEnabled_ReleaseInstructionTargetOwnedByOtherMob(session_id, mob_id)) \/ (GuardEnabled_ReleaseInstructionTargetOwnedBySession(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseInstructionTargetAlreadyUnowned(session_id, mob_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseInstructionTargetOwnedByOtherMob(session_id, mob_id) ==
    /\ GuardEnabled_ReleaseInstructionTargetOwnedByOtherMob(session_id, mob_id)
    /\ IF ((GuardEnabled_ReleaseInstructionTarget(session_id, mob_id)) \/ (GuardEnabled_ReleaseInstructionTargetAlreadyUnowned(session_id)) \/ (GuardEnabled_ReleaseInstructionTargetOwnedBySession(session_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseInstructionTargetOwnedByOtherMob(session_id, mob_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseInstructionTargetOwnedBySession(session_id, mob_id) ==
    /\ GuardEnabled_ReleaseInstructionTargetOwnedBySession(session_id)
    /\ IF ((GuardEnabled_ReleaseInstructionTarget(session_id, mob_id)) \/ (GuardEnabled_ReleaseInstructionTargetAlreadyUnowned(session_id)) \/ (GuardEnabled_ReleaseInstructionTargetOwnedByOtherMob(session_id, mob_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseInstructionTargetOwnedBySession(session_id, mob_id)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRunStartInstructionsApply(session_id, run_start, lowering) ==
    /\ GuardEnabled_ResolveRunStartInstructionsApply(session_id, run_start, lowering)
    /\ IF ((GuardEnabled_ResolveRunStartInstructionsNoChange(session_id, run_start)) \/ (GuardEnabled_ResolveRunStartInstructionsDeferredUnavailable(session_id, run_start, lowering)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRunStartInstructionsApply(session_id, run_start, lowering)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRunStartInstructionsNoChange(session_id, run_start, lowering) ==
    /\ GuardEnabled_ResolveRunStartInstructionsNoChange(session_id, run_start)
    /\ IF ((GuardEnabled_ResolveRunStartInstructionsApply(session_id, run_start, lowering)) \/ (GuardEnabled_ResolveRunStartInstructionsDeferredUnavailable(session_id, run_start, lowering)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRunStartInstructionsNoChange(session_id, run_start, lowering)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRunStartInstructionsDeferredUnavailable(session_id, run_start, lowering) ==
    /\ GuardEnabled_ResolveRunStartInstructionsDeferredUnavailable(session_id, run_start, lowering)
    /\ IF ((GuardEnabled_ResolveRunStartInstructionsApply(session_id, run_start, lowering)) \/ (GuardEnabled_ResolveRunStartInstructionsNoChange(session_id, run_start)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRunStartInstructionsDeferredUnavailable(session_id, run_start, lowering)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeInstructionFoldAtRunStart(session_id, at_run_start, lowering) ==
    /\ GuardEnabled_AuthorizeInstructionFoldAtRunStart(session_id, at_run_start, lowering)
    /\ IF ((GuardEnabled_AuthorizeInstructionFoldEffective(session_id, at_run_start, lowering)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeInstructionFoldAtRunStart(session_id, at_run_start, lowering)
            /\ ambiguous_transition' = FALSE

Checked_AuthorizeInstructionFoldEffective(session_id, at_run_start, lowering) ==
    /\ GuardEnabled_AuthorizeInstructionFoldEffective(session_id, at_run_start, lowering)
    /\ IF ((GuardEnabled_AuthorizeInstructionFoldAtRunStart(session_id, at_run_start, lowering)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AuthorizeInstructionFoldEffective(session_id, at_run_start, lowering)
            /\ ambiguous_transition' = FALSE

Checked_RecoverSessionActivationBodies(session_id, rows, retired, head_origin) ==
    /\ RecoverSessionActivationBodies(session_id, rows, retired, head_origin)
    /\ ambiguous_transition' = FALSE

Checked_AuthorizeActivationBodyRetirement(session_id) ==
    /\ AuthorizeActivationBodyRetirement(session_id)
    /\ ambiguous_transition' = FALSE

Checked_RecoverSessionGuidance(session_id, records, version, digest, rendering, status) ==
    /\ RecoverSessionGuidance(session_id, records, version, digest, rendering, status)
    /\ ambiguous_transition' = FALSE

Checked_ObserveGuidanceAtBuildBorn(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ GuardEnabled_ObserveGuidanceAtBuildBorn(session_id, version, digest, applicable, born_with)
    /\ IF ((GuardEnabled_ObserveGuidanceAtBuildHeld(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road)) \/ (GuardEnabled_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildNothingDue(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveGuidanceAtBuildBorn(session_id, guidance, version, digest, applicable, born_with, road, creates)
            /\ ambiguous_transition' = FALSE

Checked_ObserveGuidanceAtBuildHeld(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ GuardEnabled_ObserveGuidanceAtBuildHeld(session_id, guidance, digest, applicable, born_with, road, creates)
    /\ IF ((GuardEnabled_ObserveGuidanceAtBuildBorn(session_id, version, digest, applicable, born_with)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road)) \/ (GuardEnabled_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildNothingDue(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveGuidanceAtBuildHeld(session_id, guidance, version, digest, applicable, born_with, road, creates)
            /\ ambiguous_transition' = FALSE

Checked_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ GuardEnabled_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, digest, applicable, born_with, road, creates)
    /\ IF ((GuardEnabled_ObserveGuidanceAtBuildBorn(session_id, version, digest, applicable, born_with)) \/ (GuardEnabled_ObserveGuidanceAtBuildHeld(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road)) \/ (GuardEnabled_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildNothingDue(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, version, digest, applicable, born_with, road, creates)
            /\ ambiguous_transition' = FALSE

Checked_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ GuardEnabled_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates)
    /\ IF ((GuardEnabled_ObserveGuidanceAtBuildBorn(session_id, version, digest, applicable, born_with)) \/ (GuardEnabled_ObserveGuidanceAtBuildHeld(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road)) \/ (GuardEnabled_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildNothingDue(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates)
            /\ ambiguous_transition' = FALSE

Checked_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ GuardEnabled_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates)
    /\ IF ((GuardEnabled_ObserveGuidanceAtBuildBorn(session_id, version, digest, applicable, born_with)) \/ (GuardEnabled_ObserveGuidanceAtBuildHeld(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road)) \/ (GuardEnabled_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildNothingDue(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates)
            /\ ambiguous_transition' = FALSE

Checked_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ GuardEnabled_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road)
    /\ IF ((GuardEnabled_ObserveGuidanceAtBuildBorn(session_id, version, digest, applicable, born_with)) \/ (GuardEnabled_ObserveGuidanceAtBuildHeld(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildNothingDue(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road, creates)
            /\ ambiguous_transition' = FALSE

Checked_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ GuardEnabled_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, applicable)
    /\ IF ((GuardEnabled_ObserveGuidanceAtBuildBorn(session_id, version, digest, applicable, born_with)) \/ (GuardEnabled_ObserveGuidanceAtBuildHeld(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road)) \/ (GuardEnabled_ObserveGuidanceAtBuildNothingDue(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveGuidanceAtBuildNotApplicable(session_id, guidance, version, digest, applicable, born_with, road, creates)
            /\ ambiguous_transition' = FALSE

Checked_ObserveGuidanceAtBuildNothingDue(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ GuardEnabled_ObserveGuidanceAtBuildNothingDue(session_id, guidance, applicable)
    /\ IF ((GuardEnabled_ObserveGuidanceAtBuildBorn(session_id, version, digest, applicable, born_with)) \/ (GuardEnabled_ObserveGuidanceAtBuildHeld(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road)) \/ (GuardEnabled_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveGuidanceAtBuildNothingDue(session_id, guidance, version, digest, applicable, born_with, road, creates)
            /\ ambiguous_transition' = FALSE

Checked_GiveGuidanceAtRunStart(session_id, guidance, run_start, rendering, road) ==
    /\ GuardEnabled_GiveGuidanceAtRunStart(session_id, guidance, run_start, rendering, road)
    /\ IF ((GuardEnabled_GiveGuidanceAtRunStartUnresolved(session_id, guidance, run_start, rendering, road)) \/ (GuardEnabled_GiveGuidanceAtRunStartNothingDue(session_id, guidance, run_start, road)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ GiveGuidanceAtRunStart(session_id, guidance, run_start, rendering, road)
            /\ ambiguous_transition' = FALSE

Checked_GiveGuidanceAtRunStartUnresolved(session_id, guidance, run_start, rendering, road) ==
    /\ GuardEnabled_GiveGuidanceAtRunStartUnresolved(session_id, guidance, run_start, rendering, road)
    /\ IF ((GuardEnabled_GiveGuidanceAtRunStart(session_id, guidance, run_start, rendering, road)) \/ (GuardEnabled_GiveGuidanceAtRunStartNothingDue(session_id, guidance, run_start, road)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ GiveGuidanceAtRunStartUnresolved(session_id, guidance, run_start, rendering, road)
            /\ ambiguous_transition' = FALSE

Checked_GiveGuidanceAtRunStartNothingDue(session_id, guidance, run_start, rendering, road) ==
    /\ GuardEnabled_GiveGuidanceAtRunStartNothingDue(session_id, guidance, run_start, road)
    /\ IF ((GuardEnabled_GiveGuidanceAtRunStart(session_id, guidance, run_start, rendering, road)) \/ (GuardEnabled_GiveGuidanceAtRunStartUnresolved(session_id, guidance, run_start, rendering, road)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ GiveGuidanceAtRunStartNothingDue(session_id, guidance, run_start, rendering, road)
            /\ ambiguous_transition' = FALSE

Checked_FoldGuidance(session_id, guidance) ==
    /\ GuardEnabled_FoldGuidance(session_id, guidance)
    /\ IF ((GuardEnabled_FoldGuidanceNothingFolded(session_id, guidance)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FoldGuidance(session_id, guidance)
            /\ ambiguous_transition' = FALSE

Checked_FoldGuidanceNothingFolded(session_id, guidance) ==
    /\ GuardEnabled_FoldGuidanceNothingFolded(session_id, guidance)
    /\ IF ((GuardEnabled_FoldGuidance(session_id, guidance)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FoldGuidanceNothingFolded(session_id, guidance)
            /\ ambiguous_transition' = FALSE

Checked_CarryGuidanceAtForkOwed(session_id, guidance, carried) ==
    /\ GuardEnabled_CarryGuidanceAtForkOwed(session_id, guidance, carried)
    /\ IF ((GuardEnabled_CarryGuidanceAtForkKept(session_id, guidance, carried)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CarryGuidanceAtForkOwed(session_id, guidance, carried)
            /\ ambiguous_transition' = FALSE

Checked_CarryGuidanceAtForkKept(session_id, guidance, carried) ==
    /\ GuardEnabled_CarryGuidanceAtForkKept(session_id, guidance, carried)
    /\ IF ((GuardEnabled_CarryGuidanceAtForkOwed(session_id, guidance, carried)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CarryGuidanceAtForkKept(session_id, guidance, carried)
            /\ ambiguous_transition' = FALSE

Checked_ReplaceGuidancePromptOwed(session_id, guidance, birth_prompt) ==
    /\ GuardEnabled_ReplaceGuidancePromptOwed(session_id, guidance, birth_prompt)
    /\ IF ((GuardEnabled_ReplaceGuidancePromptKept(session_id, guidance, birth_prompt)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReplaceGuidancePromptOwed(session_id, guidance, birth_prompt)
            /\ ambiguous_transition' = FALSE

Checked_ReplaceGuidancePromptKept(session_id, guidance, birth_prompt) ==
    /\ GuardEnabled_ReplaceGuidancePromptKept(session_id, guidance, birth_prompt)
    /\ IF ((GuardEnabled_ReplaceGuidancePromptOwed(session_id, guidance, birth_prompt)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReplaceGuidancePromptKept(session_id, guidance, birth_prompt)
            /\ ambiguous_transition' = FALSE

Checked_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates) ==
    /\ GuardEnabled_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates)
    /\ IF ((GuardEnabled_ObserveGuidanceAtBuildBorn(session_id, version, digest, applicable, born_with)) \/ (GuardEnabled_ObserveGuidanceAtBuildHeld(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, applicable, born_with, road, creates)) \/ (GuardEnabled_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, applicable, born_with, road)) \/ (GuardEnabled_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, applicable)) \/ (GuardEnabled_ObserveGuidanceAtBuildNothingDue(session_id, guidance, applicable)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, applicable, born_with, road, creates)
            /\ ambiguous_transition' = FALSE

Checked_CloseGuidanceAtRunStartGovernedHost(session_id, guidance, run_start, road) ==
    /\ GuardEnabled_CloseGuidanceAtRunStartGovernedHost(session_id, guidance, run_start, road)
    /\ IF ((GuardEnabled_CloseGuidanceAtRunStartSkillsUnavailable(session_id, guidance, run_start, road)) \/ (GuardEnabled_CloseGuidanceAtRunStartNothingClosed(session_id, guidance, run_start, road)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseGuidanceAtRunStartGovernedHost(session_id, guidance, run_start, road)
            /\ ambiguous_transition' = FALSE

Checked_CloseGuidanceAtRunStartSkillsUnavailable(session_id, guidance, run_start, road) ==
    /\ GuardEnabled_CloseGuidanceAtRunStartSkillsUnavailable(session_id, guidance, run_start, road)
    /\ IF ((GuardEnabled_CloseGuidanceAtRunStartGovernedHost(session_id, guidance, run_start, road)) \/ (GuardEnabled_CloseGuidanceAtRunStartNothingClosed(session_id, guidance, run_start, road)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseGuidanceAtRunStartSkillsUnavailable(session_id, guidance, run_start, road)
            /\ ambiguous_transition' = FALSE

Checked_CloseGuidanceAtRunStartNothingClosed(session_id, guidance, run_start, road) ==
    /\ GuardEnabled_CloseGuidanceAtRunStartNothingClosed(session_id, guidance, run_start, road)
    /\ IF ((GuardEnabled_CloseGuidanceAtRunStartGovernedHost(session_id, guidance, run_start, road)) \/ (GuardEnabled_CloseGuidanceAtRunStartSkillsUnavailable(session_id, guidance, run_start, road)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseGuidanceAtRunStartNothingClosed(session_id, guidance, run_start, road)
            /\ ambiguous_transition' = FALSE

ExclusivityNext ==
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_MarkSessionInitialTurnPendingInactiveOrPending(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_MarkSessionInitialTurnPendingConsumed(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_StartSessionInitialTurnPending(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_StartSessionInitialTurnInactive(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_StartSessionInitialTurnConsumed(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_ResolveSessionFirstTurnOverridesAllowed(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_ResolveSessionFirstTurnOverridesDenied(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E prompt_has_content \in BOOLEAN : Checked_StageSessionInitialPromptStore(session_id, prompt_has_content)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E prompt_has_content \in BOOLEAN : Checked_StageSessionInitialPromptClear(session_id, prompt_has_content)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E result_count \in 0..2 : Checked_StageSessionToolResults(session_id, result_count)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_ConsumeSessionDeferredInputsPending(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_ConsumeSessionDeferredInputsInactive(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_ConsumeSessionDeferredInputsConsumed(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E pending_initial_prompt_present \in BOOLEAN : \E pending_tool_result_message_count \in 0..2 : Checked_RestoreSessionConsumedInputs(session_id, TRUE, pending_initial_prompt_present, pending_tool_result_message_count)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E pending_initial_prompt_present \in BOOLEAN : \E pending_tool_result_message_count \in 0..2 : Checked_RestoreSessionConsumedInputsNoPhaseRollback(session_id, FALSE, pending_initial_prompt_present, pending_tool_result_message_count)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E arg_phase \in SessionFirstTurnPhaseValues : \E pending_initial_prompt_present \in BOOLEAN : \E pending_tool_result_message_count \in 0..2 : Checked_RecoverSessionFirstTurnPhase(session_id, arg_phase, pending_initial_prompt_present, pending_tool_result_message_count)
    \/ (phase = "Ready") /\ \E role \in RealtimeTranscriptRoleKindValues : Checked_ResolveRealtimeItemObservedDiscardedAssistant(role, TRUE)
    \/ (phase = "Ready") /\ \E role \in RealtimeTranscriptRoleKindValues : \E response_discarded \in BOOLEAN : Checked_ResolveRealtimeItemObservedPresent(role, response_discarded)
    \/ Checked_ResolveRealtimeItemSkipped
    \/ (phase = "Ready") /\ \E segment_empty \in BOOLEAN : \E segment_matches \in BOOLEAN : Checked_ResolveRealtimeUserTranscriptFinalEmpty(FALSE, segment_empty, segment_matches)
    \/ (phase = "Ready") /\ \E segment_matches \in BOOLEAN : Checked_ResolveRealtimeUserTranscriptFinalStore(TRUE, TRUE, segment_matches)
    \/ (phase = "Ready") /\ \E segment_matches \in BOOLEAN : Checked_ResolveRealtimeUserTranscriptFinalReplayOrConflict(TRUE, FALSE, segment_matches)
    \/ (phase = "Ready") /\ \E identity_fields_valid \in BOOLEAN : \E key_tombstoned \in BOOLEAN : \E predecessor_materialized \in BOOLEAN : \E existing_identity_present \in BOOLEAN : \E existing_payload_matches \in BOOLEAN : \E target_item_id_available \in BOOLEAN : \E reducer_commit_proof_required \in BOOLEAN : \E reducer_commit_proof_present \in BOOLEAN : Checked_ResolveRealtimeUserContentIdentityInvalid(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
    \/ (phase = "Ready") /\ \E existing_identity_present \in BOOLEAN : \E existing_payload_matches \in BOOLEAN : \E target_item_id_available \in BOOLEAN : \E reducer_commit_proof_required \in BOOLEAN : \E reducer_commit_proof_present \in BOOLEAN : Checked_ResolveRealtimeUserContentIdentityUnmaterializedPredecessor(TRUE, FALSE, FALSE, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
    \/ (phase = "Ready") /\ \E key_tombstoned \in BOOLEAN : \E predecessor_materialized \in BOOLEAN : \E existing_identity_present \in BOOLEAN : \E existing_payload_matches \in BOOLEAN : \E target_item_id_available \in BOOLEAN : \E reducer_commit_proof_required \in BOOLEAN : \E reducer_commit_proof_present \in BOOLEAN : Checked_ResolveRealtimeUserContentIdentityConflict(TRUE, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
    \/ (phase = "Ready") /\ \E target_item_id_available \in BOOLEAN : \E reducer_commit_proof_required \in BOOLEAN : \E reducer_commit_proof_present \in BOOLEAN : Checked_ResolveRealtimeUserContentIdentityReplay(TRUE, FALSE, TRUE, TRUE, TRUE, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
    \/ (phase = "Ready") /\ \E existing_payload_matches \in BOOLEAN : \E reducer_commit_proof_required \in BOOLEAN : \E reducer_commit_proof_present \in BOOLEAN : Checked_ResolveRealtimeUserContentIdentityCommitNew(TRUE, FALSE, TRUE, FALSE, existing_payload_matches, TRUE, reducer_commit_proof_required, reducer_commit_proof_present)
    \/ (phase = "Ready") /\ \E pending_matches_request \in BOOLEAN : Checked_ResolveRealtimeUserContentBlobStageNew(FALSE, pending_matches_request)
    \/ Checked_ResolveRealtimeUserContentBlobStageReuseExact(TRUE, TRUE)
    \/ Checked_ResolveRealtimeUserContentBlobStageRejectOccupied(TRUE, FALSE)
    \/ (phase = "Ready") /\ \E request_matches_pending \in BOOLEAN : \E pending_blob_valid \in BOOLEAN : Checked_ResolveRealtimeUserContentBlobRecoveryNone(FALSE, request_matches_pending, pending_blob_valid)
    \/ (phase = "Ready") /\ \E pending_blob_valid \in BOOLEAN : Checked_ResolveRealtimeUserContentBlobRecoveryExact(TRUE, TRUE, pending_blob_valid)
    \/ Checked_ResolveRealtimeUserContentBlobRecoveryCommitVerified(TRUE, FALSE, TRUE)
    \/ Checked_ResolveRealtimeUserContentBlobRecoveryClearInvalid(TRUE, FALSE, FALSE)
    \/ (phase = "Ready") /\ \E pending_matches_committed \in BOOLEAN : Checked_ResolveRealtimeUserContentBlobFinalizeNone(FALSE, pending_matches_committed)
    \/ Checked_ResolveRealtimeUserContentBlobFinalizeClearCommitted(TRUE, TRUE)
    \/ Checked_ResolveRealtimeUserContentBlobFinalizeRejectMismatch(TRUE, FALSE)
    \/ (phase = "Ready") /\ \E segment_empty \in BOOLEAN : \E segment_matches \in BOOLEAN : Checked_ResolveRealtimeUserContentFinalEmpty(FALSE, segment_empty, segment_matches)
    \/ (phase = "Ready") /\ \E segment_matches \in BOOLEAN : Checked_ResolveRealtimeUserContentFinalStore(TRUE, TRUE, segment_matches)
    \/ (phase = "Ready") /\ \E segment_matches \in BOOLEAN : Checked_ResolveRealtimeUserContentFinalReplayOrConflict(TRUE, FALSE, segment_matches)
    \/ (phase = "Ready") /\ \E response_id_valid \in BOOLEAN : \E response_discarded \in BOOLEAN : \E delta_id_present \in BOOLEAN : \E delta_id_seen \in BOOLEAN : \E item_has_text \in BOOLEAN : \E current_lane \in RealtimeTranscriptLaneKindValues : \E requested_lane \in RealtimeTranscriptLaneKindValues : \E response_completed \in BOOLEAN : \E text_after_write_present \in BOOLEAN : Checked_ResolveRealtimeAssistantDeltaInvalidOrDuplicate(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
    \/ (phase = "Ready") /\ \E delta_id_present \in BOOLEAN : \E delta_id_seen \in BOOLEAN : \E item_has_text \in BOOLEAN : \E current_lane \in RealtimeTranscriptLaneKindValues : \E requested_lane \in RealtimeTranscriptLaneKindValues : \E response_completed \in BOOLEAN : \E text_after_write_present \in BOOLEAN : Checked_ResolveRealtimeAssistantDeltaDiscarded(TRUE, TRUE, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
    \/ (phase = "Ready") /\ \E delta_id_present \in BOOLEAN : \E delta_id_seen \in BOOLEAN : \E item_has_text \in BOOLEAN : \E current_lane \in RealtimeTranscriptLaneKindValues : \E requested_lane \in RealtimeTranscriptLaneKindValues : \E response_completed \in BOOLEAN : \E text_after_write_present \in BOOLEAN : Checked_ResolveRealtimeAssistantDeltaLaneConflict(TRUE, FALSE, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
    \/ (phase = "Ready") /\ \E delta_id_present \in BOOLEAN : \E delta_id_seen \in BOOLEAN : \E item_has_text \in BOOLEAN : \E current_lane \in RealtimeTranscriptLaneKindValues : \E requested_lane \in RealtimeTranscriptLaneKindValues : \E response_completed \in BOOLEAN : \E text_after_write_present \in BOOLEAN : Checked_ResolveRealtimeAssistantDeltaAccepted(TRUE, FALSE, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
    \/ (phase = "Ready") /\ \E response_discarded \in BOOLEAN : \E item_materialized \in BOOLEAN : \E item_has_text \in BOOLEAN : \E current_lane \in RealtimeTranscriptLaneKindValues : \E requested_lane \in RealtimeTranscriptLaneKindValues : \E response_completed \in BOOLEAN : \E text_after_replace_present \in BOOLEAN : Checked_ResolveRealtimeAssistantReplacementInvalid(FALSE, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
    \/ (phase = "Ready") /\ \E item_materialized \in BOOLEAN : \E item_has_text \in BOOLEAN : \E current_lane \in RealtimeTranscriptLaneKindValues : \E requested_lane \in RealtimeTranscriptLaneKindValues : \E response_completed \in BOOLEAN : \E text_after_replace_present \in BOOLEAN : Checked_ResolveRealtimeAssistantReplacementDiscarded(TRUE, TRUE, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
    \/ (phase = "Ready") /\ \E item_has_text \in BOOLEAN : \E current_lane \in RealtimeTranscriptLaneKindValues : \E requested_lane \in RealtimeTranscriptLaneKindValues : \E response_completed \in BOOLEAN : \E text_after_replace_present \in BOOLEAN : Checked_ResolveRealtimeAssistantReplacementLocked(TRUE, FALSE, TRUE, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
    \/ (phase = "Ready") /\ \E item_has_text \in BOOLEAN : \E current_lane \in RealtimeTranscriptLaneKindValues : \E requested_lane \in RealtimeTranscriptLaneKindValues : \E response_completed \in BOOLEAN : \E text_after_replace_present \in BOOLEAN : Checked_ResolveRealtimeAssistantReplacementLaneConflict(TRUE, FALSE, FALSE, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
    \/ (phase = "Ready") /\ \E item_has_text \in BOOLEAN : \E current_lane \in RealtimeTranscriptLaneKindValues : \E requested_lane \in RealtimeTranscriptLaneKindValues : \E response_completed \in BOOLEAN : \E text_after_replace_present \in BOOLEAN : Checked_ResolveRealtimeAssistantReplacementAccepted(TRUE, FALSE, FALSE, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
    \/ (phase = "Ready") /\ \E response_discarded \in BOOLEAN : \E stop_reason \in RealtimeTranscriptStopReasonKindValues : Checked_ResolveRealtimeAssistantTurnCompletedInvalid(FALSE, response_discarded, stop_reason)
    \/ (phase = "Ready") /\ \E response_discarded \in BOOLEAN : \E stop_reason \in RealtimeTranscriptStopReasonKindValues : Checked_ResolveRealtimeAssistantTurnCompletedDiscard(TRUE, response_discarded, stop_reason)
    \/ (phase = "Ready") /\ \E stop_reason \in RealtimeTranscriptStopReasonKindValues : Checked_ResolveRealtimeAssistantTurnCompletedToolUse(TRUE, FALSE, stop_reason)
    \/ (phase = "Ready") /\ \E stop_reason \in RealtimeTranscriptStopReasonKindValues : Checked_ResolveRealtimeAssistantTurnCompletedRecord(TRUE, FALSE, stop_reason)
    \/ (phase = "Ready") /\ \E requested_lane \in RealtimeTranscriptLaneKindValues : Checked_ResolveRealtimeAssistantPlaybackSnapshot(TRUE, TRUE, FALSE, FALSE, requested_lane)
    \/ Checked_ResolveRealtimeAssistantTurnInterruptedInvalid(FALSE)
    \/ Checked_ResolveRealtimeAssistantTurnInterruptedValid(TRUE)
    \/ (phase = "Ready") /\ \E predecessor_materialized \in BOOLEAN : \E item_skipped \in BOOLEAN : \E item_ready \in BOOLEAN : \E item_text_present \in BOOLEAN : \E role \in RealtimeTranscriptRoleKindValues : \E response_id_present \in BOOLEAN : \E completion_present \in BOOLEAN : \E completion_usage_consumed \in BOOLEAN : Checked_ResolveRealtimeMaterializeAlreadyDone(TRUE, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
    \/ (phase = "Ready") /\ \E item_skipped \in BOOLEAN : \E item_ready \in BOOLEAN : \E item_text_present \in BOOLEAN : \E role \in RealtimeTranscriptRoleKindValues : \E response_id_present \in BOOLEAN : \E completion_present \in BOOLEAN : \E completion_usage_consumed \in BOOLEAN : Checked_ResolveRealtimeMaterializeWaitForPredecessor(FALSE, FALSE, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
    \/ (phase = "Ready") /\ \E item_ready \in BOOLEAN : \E item_text_present \in BOOLEAN : \E role \in RealtimeTranscriptRoleKindValues : \E response_id_present \in BOOLEAN : \E completion_present \in BOOLEAN : \E completion_usage_consumed \in BOOLEAN : Checked_ResolveRealtimeMaterializeSkipped(FALSE, TRUE, TRUE, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
    \/ (phase = "Ready") /\ \E item_ready \in BOOLEAN : \E item_text_present \in BOOLEAN : \E role \in RealtimeTranscriptRoleKindValues : \E response_id_present \in BOOLEAN : \E completion_present \in BOOLEAN : \E completion_usage_consumed \in BOOLEAN : Checked_ResolveRealtimeMaterializeWaitForReadyText(FALSE, TRUE, FALSE, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
    \/ (phase = "Ready") /\ \E role \in RealtimeTranscriptRoleKindValues : \E response_id_present \in BOOLEAN : \E completion_present \in BOOLEAN : \E completion_usage_consumed \in BOOLEAN : Checked_ResolveRealtimeMaterializeUser(FALSE, TRUE, FALSE, TRUE, TRUE, role, response_id_present, completion_present, completion_usage_consumed)
    \/ (phase = "Ready") /\ \E role \in RealtimeTranscriptRoleKindValues : \E completion_usage_consumed \in BOOLEAN : Checked_ResolveRealtimeMaterializeAssistant(FALSE, TRUE, FALSE, TRUE, TRUE, role, TRUE, TRUE, completion_usage_consumed)
    \/ (phase = "Ready") /\ \E role \in RealtimeTranscriptRoleKindValues : \E response_id_present \in BOOLEAN : \E completion_present \in BOOLEAN : \E completion_usage_consumed \in BOOLEAN : Checked_ResolveRealtimeMaterializeAssistantMissingCompletion(FALSE, TRUE, FALSE, TRUE, TRUE, role, response_id_present, completion_present, completion_usage_consumed)
    \/ (phase = "Ready") /\ \E item_count \in 0..2 : \E first_seen_count \in 0..2 : \E first_seen_unique_count \in 0..2 : Checked_AuthorizeRestoreRealtimeTranscriptState(item_count, first_seen_count, first_seen_unique_count, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : Checked_AdmitLiveInteractionTranscript(session_id, channel_id, interaction_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : Checked_StageLiveProvisionalUserTranscript(session_id, channel_id, interaction_id, TRUE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E reconciliation \in LiveTranscriptReconciliationValues : Checked_ReconcileLiveFinalUserTranscript(session_id, channel_id, interaction_id, reconciliation)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : Checked_CompleteLiveInteractionTranscript(session_id, channel_id, interaction_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : Checked_AdmitLiveAssistantPlaybackTarget(session_id, channel_id, interaction_id, response_id, item_id, content_index)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : Checked_RecoverLiveAssistantPlaybackTarget(session_id, channel_id, interaction_id, response_id, item_id, content_index)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : Checked_ResolveLiveAssistantPlaybackOnChannelClose(session_id, channel_id, interaction_id, response_id, item_id, content_index)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : \E snapshot_chars \in 0..2 : \E snapshot_digest \in StringValues : \E canonical_chars \in 0..2 : \E canonical_digest \in StringValues : \E prefix_matches_snapshot \in BOOLEAN : \E observation_only \in BOOLEAN : Checked_ObserveLiveAssistantPlaybackSnapshot(session_id, channel_id, interaction_id, response_id, item_id, content_index, snapshot_chars, snapshot_digest, canonical_chars, canonical_digest, prefix_matches_snapshot, observation_only)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : \E authoritative_assistant_chars \in 0..2 : \E authoritative_text_digest \in StringValues : \E pending_terminal_observation \in LiveAssistantPlaybackTerminalObservationValues : \E pending_reported_prefix_chars \in 0..2 : \E pending_reported_prefix_digest \in StringValues : Checked_ObserveLiveAssistantPlaybackFinalPendingTerminal(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : \E authoritative_assistant_chars \in 0..2 : \E authoritative_text_digest \in StringValues : Checked_RecoverLiveAssistantPlaybackFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : \E observation \in LiveAssistantPlaybackTerminalObservationValues : \E reported_prefix_chars \in 0..2 : \E reported_prefix_digest \in StringValues : \E authoritative_assistant_chars \in 0..2 : \E authoritative_text_digest \in StringValues : Checked_ObserveLiveAssistantPlaybackTerminalPendingFinal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, FALSE, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : \E observation \in LiveAssistantPlaybackTerminalObservationValues : \E reported_prefix_chars \in 0..2 : \E reported_prefix_digest \in StringValues : Checked_RecoverLiveAssistantPlaybackTerminal(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : \E authoritative_assistant_chars \in 0..2 : \E authoritative_text_digest \in StringValues : \E pending_terminal_observation \in LiveAssistantPlaybackTerminalObservationValues : \E pending_reported_prefix_chars \in 0..2 : \E pending_reported_prefix_digest \in StringValues : Checked_ObserveLiveAssistantPlaybackFinalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : \E authoritative_assistant_chars \in 0..2 : \E authoritative_text_digest \in StringValues : \E pending_terminal_observation \in LiveAssistantPlaybackTerminalObservationValues : \E pending_reported_prefix_chars \in 0..2 : \E pending_reported_prefix_digest \in StringValues : Checked_ObserveLiveAssistantPlaybackFinalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, TRUE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : \E observation \in LiveAssistantPlaybackTerminalObservationValues : \E reported_prefix_chars \in 0..2 : \E reported_prefix_digest \in StringValues : \E authoritative_assistant_chars \in 0..2 : \E authoritative_text_digest \in StringValues : Checked_ObserveLiveAssistantPlaybackTerminalJoinsComplete(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, TRUE, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : \E observation \in LiveAssistantPlaybackTerminalObservationValues : \E reported_prefix_chars \in 0..2 : \E reported_prefix_digest \in StringValues : \E authoritative_assistant_chars \in 0..2 : \E authoritative_text_digest \in StringValues : Checked_ObserveLiveAssistantPlaybackTerminalJoinsPrefix(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, TRUE, TRUE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E channel_id \in StringValues : \E interaction_id \in StringValues : \E response_id \in StringValues : \E item_id \in StringValues : \E content_index \in 0..2 : \E observation \in LiveAssistantPlaybackTerminalObservationValues : \E reported_prefix_chars \in 0..2 : \E reported_prefix_digest \in StringValues : \E authoritative_assistant_chars \in 0..2 : \E authoritative_text_digest \in StringValues : \E authoritative_assistant_final \in BOOLEAN : Checked_ObserveLiveAssistantPlaybackUnmeasured(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E canonical_row_sequence \in 0..2 : \E row_kind \in LiveContextCommittedRowKindValues : \E provenance \in LiveContextCommittedTextProvenanceValues : \E content_digest \in StringValues : \E store_commit_authority \in StringValues : Checked_ClassifyLiveContextCommittedRow(session_id, canonical_row_sequence, row_kind, provenance, content_digest, store_commit_authority)
    \/ (phase = "Ready") /\ \E schema_version \in 0..2 : Checked_AuthorizeSessionMetadataPersist(schema_version, TRUE)
    \/ (phase = "Ready") /\ \E mob_tool_authority_context_present \in BOOLEAN : \E mob_tool_authority_context_generated \in BOOLEAN : Checked_AuthorizeSessionBuildStatePersist(mob_tool_authority_context_present, mob_tool_authority_context_generated)
    \/ Checked_RestoreSessionBuildState
    \/ (phase = "Ready") /\ \E session_tail \in ObservedSessionTailKindValues : \E staged_tool_result_count \in 0..2 : Checked_ResolvePendingContinuationWithBoundary(session_tail, staged_tool_result_count)
    \/ (phase = "Ready") /\ \E session_tail \in ObservedSessionTailKindValues : \E staged_tool_result_count \in 0..2 : Checked_ResolvePendingContinuationWithoutBoundary(session_tail, staged_tool_result_count)
    \/ (phase = "Ready") /\ \E provider_override_present \in BOOLEAN : \E model_override_present \in BOOLEAN : \E self_hosted_server_override_present \in BOOLEAN : \E has_build_only_overrides \in BOOLEAN : \E first_turn_phase \in SessionFirstTurnPhaseValues : Checked_AuthorizeSessionResumeOverridesRejectProviderRequiresModel(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
    \/ (phase = "Ready") /\ \E provider_override_present \in BOOLEAN : \E model_override_present \in BOOLEAN : \E self_hosted_server_override_present \in BOOLEAN : \E has_build_only_overrides \in BOOLEAN : \E first_turn_phase \in SessionFirstTurnPhaseValues : Checked_AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
    \/ (phase = "Ready") /\ \E provider_override_present \in BOOLEAN : \E model_override_present \in BOOLEAN : \E has_build_only_overrides \in BOOLEAN : \E first_turn_phase \in SessionFirstTurnPhaseValues : Checked_AuthorizeSessionResumeOverridesAcceptRecomputeProvider(provider_override_present, model_override_present, FALSE, has_build_only_overrides, first_turn_phase)
    \/ (phase = "Ready") /\ \E provider_override_present \in BOOLEAN : \E model_override_present \in BOOLEAN : \E has_build_only_overrides \in BOOLEAN : \E first_turn_phase \in SessionFirstTurnPhaseValues : Checked_AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride(provider_override_present, model_override_present, TRUE, has_build_only_overrides, first_turn_phase)
    \/ (phase = "Ready") /\ \E model_override_present \in BOOLEAN : \E has_build_only_overrides \in BOOLEAN : \E first_turn_phase \in SessionFirstTurnPhaseValues : Checked_AuthorizeSessionResumeOverridesAcceptUseOverride(TRUE, model_override_present, FALSE, has_build_only_overrides, first_turn_phase)
    \/ (phase = "Ready") /\ \E model_override_present \in BOOLEAN : \E has_build_only_overrides \in BOOLEAN : \E first_turn_phase \in SessionFirstTurnPhaseValues : Checked_AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride(TRUE, model_override_present, TRUE, has_build_only_overrides, first_turn_phase)
    \/ (phase = "Ready") /\ \E model_override_present \in BOOLEAN : \E has_build_only_overrides \in BOOLEAN : \E first_turn_phase \in SessionFirstTurnPhaseValues : Checked_AuthorizeSessionResumeOverridesAcceptRetainStored(FALSE, model_override_present, FALSE, has_build_only_overrides, first_turn_phase)
    \/ (phase = "Ready") /\ \E model_override_present \in BOOLEAN : \E has_build_only_overrides \in BOOLEAN : \E first_turn_phase \in SessionFirstTurnPhaseValues : Checked_AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride(FALSE, model_override_present, TRUE, has_build_only_overrides, first_turn_phase)
    \/ Checked_ClassifyLiveSessionAuthorityLive(FALSE, FALSE, FALSE)
    \/ (phase = "Ready") /\ \E stored_transcript_diverged \in BOOLEAN : \E live_has_uncommitted_transcript \in BOOLEAN : Checked_ClassifyLiveSessionAuthorityDurableArchived(stored_transcript_diverged, live_has_uncommitted_transcript, TRUE)
    \/ (phase = "Ready") /\ \E stored_transcript_diverged \in BOOLEAN : Checked_ClassifyLiveSessionAuthorityDurableUncommitted(stored_transcript_diverged, TRUE, FALSE)
    \/ Checked_ClassifyLiveSessionAuthorityDurableRevision(TRUE, FALSE, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E has_metadata \in BOOLEAN : \E has_build_state \in BOOLEAN : \E runtime_projection_quarantined \in BOOLEAN : Checked_RecoverSessionFromStoreAuthorized(session_id, has_metadata, has_build_state, runtime_projection_quarantined)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E has_metadata \in BOOLEAN : \E has_build_state \in BOOLEAN : \E runtime_projection_quarantined \in BOOLEAN : Checked_RecoverSessionFromStoreUnrecoverable(session_id, has_metadata, has_build_state, runtime_projection_quarantined)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E candidate_id \in RecoveryCandidateIdValues : \E relation \in DurableHeadRelationValues : \E run_id_cardinality \in RunIdCardinalityValues : \E terminal_stop_reason \in DurableTailStopReasonValues : \E dangling_tool_use_count \in InputSamples_ClassifyDurableTail_dangling_tool_use_count : \E orphan_tool_result_count \in InputSamples_ClassifyDurableTail_orphan_tool_result_count : \E run_cursor \in DurableTailRunCursorValues : \E cursor_inputs_open \in BOOLEAN : Checked_ClassifyDurableTailCompleted(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, FALSE, run_cursor, cursor_inputs_open)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E candidate_id \in RecoveryCandidateIdValues : \E relation \in DurableHeadRelationValues : \E run_id_cardinality \in RunIdCardinalityValues : \E terminal_stop_reason \in DurableTailStopReasonValues : \E dangling_tool_use_count \in InputSamples_ClassifyDurableTail_dangling_tool_use_count : \E orphan_tool_result_count \in InputSamples_ClassifyDurableTail_orphan_tool_result_count : \E run_cursor \in DurableTailRunCursorValues : \E cursor_inputs_open \in BOOLEAN : Checked_ClassifyDurableTailRepairable(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, FALSE, run_cursor, cursor_inputs_open)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E candidate_id \in RecoveryCandidateIdValues : \E relation \in DurableHeadRelationValues : \E run_id_cardinality \in RunIdCardinalityValues : \E terminal_stop_reason \in DurableTailStopReasonValues : \E dangling_tool_use_count \in InputSamples_ClassifyDurableTail_dangling_tool_use_count : \E orphan_tool_result_count \in InputSamples_ClassifyDurableTail_orphan_tool_result_count : \E run_cursor \in DurableTailRunCursorValues : Checked_ClassifyDurableTailContinuable(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, FALSE, run_cursor, TRUE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E candidate_id \in RecoveryCandidateIdValues : \E relation \in DurableHeadRelationValues : \E run_id_cardinality \in RunIdCardinalityValues : \E terminal_stop_reason \in DurableTailStopReasonValues : \E dangling_tool_use_count \in InputSamples_ClassifyDurableTail_dangling_tool_use_count : \E orphan_tool_result_count \in InputSamples_ClassifyDurableTail_orphan_tool_result_count : \E messages_after_terminal \in BOOLEAN : \E run_cursor \in DurableTailRunCursorValues : \E cursor_inputs_open \in BOOLEAN : Checked_ClassifyDurableTailAmbiguous(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_ResolveRuntimeCheckpointProjectionActive(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_ResolveRuntimeCheckpointProjectionArchived(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E authority_archived \in BOOLEAN : \E candidate_archived \in BOOLEAN : Checked_ResolveSessionDocumentLifecycleMergeArchivedAbsorbing(session_id, authority_archived, candidate_archived)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_ResolveSessionDocumentLifecycleMergeAuthority(session_id, FALSE, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E result_count \in 0..2 : Checked_ApplyPendingToolResults(session_id, result_count)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E fork_or_rewrite_directive \in TranscriptEditKindValues : Checked_TranscriptEditFork(session_id, fork_or_rewrite_directive)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E fork_or_rewrite_directive \in TranscriptEditKindValues : Checked_TranscriptEditRewrite(session_id, fork_or_rewrite_directive)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E terminal \in SessionDocumentLifecycleValues : Checked_RecoverSessionLifecycleTerminal(session_id, terminal)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_ReviveArchivedSessionDocument(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E runtime_backed \in BOOLEAN : \E durable_document_present \in BOOLEAN : \E runtime_observation \in SessionArchiveRuntimeObservationValues : Checked_ArchiveSessionDocumentActive(session_id, runtime_backed, durable_document_present, runtime_observation)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E runtime_backed \in BOOLEAN : \E durable_document_present \in BOOLEAN : \E runtime_observation \in SessionArchiveRuntimeObservationValues : Checked_ArchiveSessionDocumentAlreadyArchived(session_id, runtime_backed, durable_document_present, runtime_observation)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E runtime_backed \in BOOLEAN : \E durable_document_present \in BOOLEAN : \E runtime_observation \in SessionArchiveRuntimeObservationValues : Checked_ArchiveSessionDocumentCompleteRetire(session_id, runtime_backed, durable_document_present, runtime_observation)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E owner \in InstructionTargetOwnerValues : \E owner_mob \in StringValues : \E target_generation \in InputSamples_RecoverSessionInstructionState_target_generation : \E entry_sequence \in InputSamples_RecoverSessionInstructionState_entry_sequence : Checked_RecoverSessionInstructionState(session_id, owner, owner_mob, target_generation, entry_sequence)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E revision \in MapStringU64Values : \E effect \in MapStringInstructionEffectValues : \E digest \in MapStringStringValues : \E bytes \in MapStringU64Values : Checked_RecoverSessionInstructionTarget(session_id, revision, effect, digest, bytes)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E revision \in MapStringU64Values : \E effect \in MapStringInstructionEffectValues : \E digest \in MapStringStringValues : \E bytes \in MapStringU64Values : \E generation \in InputSamples_RecoverSessionInstructionEffective_generation : \E last_entry_sequence \in InputSamples_RecoverSessionInstructionEffective_last_entry_sequence : Checked_RecoverSessionInstructionEffective(session_id, revision, effect, digest, bytes, generation, last_entry_sequence)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : \E generation \in 0..2 : \E revision \in MapStringU64Values : \E effect \in MapStringInstructionEffectValues : \E digest \in MapStringStringValues : \E bytes \in MapStringU64Values : \E member_bound \in BOOLEAN : Checked_RecordInstructionTargetAdvance(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : \E generation \in 0..2 : \E revision \in MapStringU64Values : \E effect \in MapStringInstructionEffectValues : \E digest \in MapStringStringValues : \E bytes \in MapStringU64Values : \E member_bound \in BOOLEAN : Checked_RecordInstructionTargetActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : \E generation \in 0..2 : \E revision \in MapStringU64Values : \E effect \in MapStringInstructionEffectValues : \E digest \in MapStringStringValues : \E bytes \in MapStringU64Values : \E member_bound \in BOOLEAN : Checked_RecordInstructionTargetSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : \E generation \in 0..2 : \E revision \in MapStringU64Values : \E effect \in MapStringInstructionEffectValues : \E digest \in MapStringStringValues : \E bytes \in MapStringU64Values : \E member_bound \in BOOLEAN : Checked_RecordInstructionTargetAlreadyRecorded(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : \E generation \in 0..2 : \E revision \in MapStringU64Values : \E effect \in MapStringInstructionEffectValues : \E digest \in MapStringStringValues : \E bytes \in MapStringU64Values : Checked_RecordInstructionTargetOwnedBySession(session_id, mob_id, generation, revision, effect, digest, bytes, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : \E generation \in 0..2 : \E revision \in MapStringU64Values : \E effect \in MapStringInstructionEffectValues : \E digest \in MapStringStringValues : \E bytes \in MapStringU64Values : Checked_RecordInstructionTargetAdopt(session_id, mob_id, generation, revision, effect, digest, bytes, TRUE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : \E generation \in 0..2 : \E revision \in MapStringU64Values : \E effect \in MapStringInstructionEffectValues : \E digest \in MapStringStringValues : \E bytes \in MapStringU64Values : Checked_RecordInstructionTargetAdoptActiveBudgetExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, TRUE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : \E generation \in 0..2 : \E revision \in MapStringU64Values : \E effect \in MapStringInstructionEffectValues : \E digest \in MapStringStringValues : \E bytes \in MapStringU64Values : Checked_RecordInstructionTargetAdoptSlotLimitExceeded(session_id, mob_id, generation, revision, effect, digest, bytes, TRUE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : \E generation \in 0..2 : \E revision \in MapStringU64Values : \E effect \in MapStringInstructionEffectValues : \E digest \in MapStringStringValues : \E bytes \in MapStringU64Values : \E member_bound \in BOOLEAN : Checked_RecordInstructionTargetOwnedByOtherMob(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E slot \in StringValues : \E revision \in 0..2 : \E effect \in InstructionEffectValues : \E digest \in StringValues : \E body_bytes \in InputSamples_SetSessionInstruction_body_bytes : Checked_SetSessionInstructionNew(session_id, slot, revision, effect, digest, body_bytes, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E slot \in StringValues : \E revision \in 0..2 : \E effect \in InstructionEffectValues : \E digest \in StringValues : \E body_bytes \in InputSamples_SetSessionInstruction_body_bytes : Checked_SetSessionInstructionAdvance(session_id, slot, revision, effect, digest, body_bytes, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E slot \in StringValues : \E revision \in 0..2 : \E effect \in InstructionEffectValues : \E digest \in StringValues : \E body_bytes \in InputSamples_SetSessionInstruction_body_bytes : Checked_SetSessionInstructionActiveBudgetExceeded(session_id, slot, revision, effect, digest, body_bytes, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E slot \in StringValues : \E revision \in 0..2 : \E effect \in InstructionEffectValues : \E digest \in StringValues : \E body_bytes \in InputSamples_SetSessionInstruction_body_bytes : Checked_SetSessionInstructionDuplicate(session_id, slot, revision, effect, digest, body_bytes, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E slot \in StringValues : \E revision \in 0..2 : \E effect \in InstructionEffectValues : \E digest \in StringValues : \E body_bytes \in InputSamples_SetSessionInstruction_body_bytes : Checked_SetSessionInstructionConflict(session_id, slot, revision, effect, digest, body_bytes, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E slot \in StringValues : \E revision \in 0..2 : \E effect \in InstructionEffectValues : \E digest \in StringValues : \E body_bytes \in InputSamples_SetSessionInstruction_body_bytes : Checked_SetSessionInstructionStale(session_id, slot, revision, effect, digest, body_bytes, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E slot \in StringValues : \E revision \in 0..2 : \E effect \in InstructionEffectValues : \E digest \in StringValues : \E body_bytes \in InputSamples_SetSessionInstruction_body_bytes : \E member_bound \in BOOLEAN : Checked_SetSessionInstructionOwnedByMob(session_id, slot, revision, effect, digest, body_bytes, member_bound)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E slot \in StringValues : \E revision \in 0..2 : \E effect \in InstructionEffectValues : \E digest \in StringValues : \E body_bytes \in InputSamples_SetSessionInstruction_body_bytes : Checked_SetSessionInstructionMemberSession(session_id, slot, revision, effect, digest, body_bytes, TRUE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E slot \in StringValues : \E revision \in 0..2 : \E effect \in InstructionEffectValues : \E digest \in StringValues : \E body_bytes \in InputSamples_SetSessionInstruction_body_bytes : Checked_SetSessionInstructionSlotLimitExceeded(session_id, slot, revision, effect, digest, body_bytes, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E slot \in StringValues : \E revision \in 0..2 : \E effect \in InstructionEffectValues : \E digest \in StringValues : \E body_bytes \in InputSamples_SetSessionInstruction_body_bytes : Checked_SetSessionInstructionUnknownSlot(session_id, slot, revision, effect, digest, body_bytes, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E owner \in InstructionTargetOwnerValues : \E mob_id \in StringValues : \E member_bound \in BOOLEAN : Checked_RebindInstructionOwner(session_id, owner, mob_id, member_bound)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E owner \in InstructionTargetOwnerValues : \E mob_id \in StringValues : \E member_bound \in BOOLEAN : Checked_RebindInstructionOwnerUnowned(session_id, owner, mob_id, member_bound)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E owner \in InstructionTargetOwnerValues : \E mob_id \in StringValues : Checked_RebindInstructionOwnerMemberSession(session_id, owner, mob_id, TRUE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : Checked_ReleaseInstructionTarget(session_id, mob_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : Checked_ReleaseInstructionTargetAlreadyUnowned(session_id, mob_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : Checked_ReleaseInstructionTargetOwnedByOtherMob(session_id, mob_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E mob_id \in StringValues : Checked_ReleaseInstructionTargetOwnedBySession(session_id, mob_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E run_start \in InstructionRunStartValues : \E lowering \in InstructionLoweringValues : Checked_ResolveRunStartInstructionsApply(session_id, run_start, lowering)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E run_start \in InstructionRunStartValues : \E lowering \in InstructionLoweringValues : Checked_ResolveRunStartInstructionsNoChange(session_id, run_start, lowering)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E run_start \in InstructionRunStartValues : \E lowering \in InstructionLoweringValues : Checked_ResolveRunStartInstructionsDeferredUnavailable(session_id, run_start, lowering)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E lowering \in InstructionLoweringValues : Checked_AuthorizeInstructionFoldAtRunStart(session_id, TRUE, lowering)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E at_run_start \in BOOLEAN : \E lowering \in InstructionLoweringValues : Checked_AuthorizeInstructionFoldEffective(session_id, at_run_start, lowering)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E rows \in MapStringU64Values : \E retired \in MapStringU64Values : \E head_origin \in MapStringActivationHeadOriginValues : Checked_RecoverSessionActivationBodies(session_id, rows, retired, head_origin)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : Checked_AuthorizeActivationBodyRetirement(session_id)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E records \in InputSamples_RecoverSessionGuidance_records : \E version \in MapStringU64Values : \E digest \in MapStringStringValues : \E rendering \in MapStringOptionStringValues : \E status \in MapStringGuidanceStatusValues : Checked_RecoverSessionGuidance(session_id, records, version, digest, rendering, status)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E version \in 0..2 : \E digest \in StringValues : \E road \in GuidanceBuildRoadValues : \E creates \in BOOLEAN : Checked_ObserveGuidanceAtBuildBorn(session_id, guidance, version, digest, TRUE, TRUE, road, creates)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E version \in 0..2 : \E digest \in StringValues : \E road \in GuidanceBuildRoadValues : \E creates \in BOOLEAN : Checked_ObserveGuidanceAtBuildHeld(session_id, guidance, version, digest, TRUE, FALSE, road, creates)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E version \in 0..2 : \E digest \in StringValues : \E road \in GuidanceBuildRoadValues : Checked_ObserveGuidanceAtBuildOwedAfterFold(session_id, guidance, version, digest, TRUE, FALSE, road, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E version \in 0..2 : \E digest \in StringValues : \E road \in GuidanceBuildRoadValues : Checked_ObserveGuidanceAtBuildOwed(session_id, guidance, version, digest, TRUE, FALSE, road, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E version \in 0..2 : \E digest \in StringValues : \E road \in GuidanceBuildRoadValues : Checked_ObserveGuidanceAtBuildGovernedHost(session_id, guidance, version, digest, TRUE, FALSE, road, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E version \in 0..2 : \E digest \in StringValues : \E road \in GuidanceBuildRoadValues : \E creates \in BOOLEAN : Checked_ObserveGuidanceAtBuildSkillsUnavailable(session_id, guidance, version, digest, TRUE, FALSE, road, creates)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E version \in 0..2 : \E digest \in StringValues : \E born_with \in BOOLEAN : \E road \in GuidanceBuildRoadValues : \E creates \in BOOLEAN : Checked_ObserveGuidanceAtBuildNotApplicable(session_id, guidance, version, digest, FALSE, born_with, road, creates)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E version \in 0..2 : \E digest \in StringValues : \E born_with \in BOOLEAN : \E road \in GuidanceBuildRoadValues : \E creates \in BOOLEAN : Checked_ObserveGuidanceAtBuildNothingDue(session_id, guidance, version, digest, FALSE, born_with, road, creates)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E run_start \in InstructionRunStartValues : \E rendering \in OptionStringValues : \E road \in GuidanceBuildRoadValues : Checked_GiveGuidanceAtRunStart(session_id, guidance, run_start, rendering, road)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E run_start \in InstructionRunStartValues : \E rendering \in OptionStringValues : \E road \in GuidanceBuildRoadValues : Checked_GiveGuidanceAtRunStartUnresolved(session_id, guidance, run_start, rendering, road)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E run_start \in InstructionRunStartValues : \E rendering \in OptionStringValues : \E road \in GuidanceBuildRoadValues : Checked_GiveGuidanceAtRunStartNothingDue(session_id, guidance, run_start, rendering, road)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : Checked_FoldGuidance(session_id, guidance)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : Checked_FoldGuidanceNothingFolded(session_id, guidance)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : Checked_CarryGuidanceAtForkOwed(session_id, guidance, FALSE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E carried \in BOOLEAN : Checked_CarryGuidanceAtForkKept(session_id, guidance, carried)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : Checked_ReplaceGuidancePromptOwed(session_id, guidance, TRUE)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E birth_prompt \in BOOLEAN : Checked_ReplaceGuidancePromptKept(session_id, guidance, birth_prompt)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E version \in 0..2 : \E digest \in StringValues : \E road \in GuidanceBuildRoadValues : \E creates \in BOOLEAN : Checked_ObserveGuidanceAtBuildOwedAtFirstRun(session_id, guidance, version, digest, TRUE, FALSE, road, creates)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E run_start \in InstructionRunStartValues : \E road \in GuidanceBuildRoadValues : Checked_CloseGuidanceAtRunStartGovernedHost(session_id, guidance, run_start, road)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E run_start \in InstructionRunStartValues : \E road \in GuidanceBuildRoadValues : Checked_CloseGuidanceAtRunStartSkillsUnavailable(session_id, guidance, run_start, road)
    \/ (phase = "Ready") /\ \E session_id \in SessionIdValues : \E guidance \in StringValues : \E run_start \in InstructionRunStartValues : \E road \in GuidanceBuildRoadValues : Checked_CloseGuidanceAtRunStartNothingClosed(session_id, guidance, run_start, road)

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
