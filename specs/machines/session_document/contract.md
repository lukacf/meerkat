# SessionDocumentMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::session_document`

## State
- Phase enum: `Ready`
- `session_first_turn_phase`: `Map<SessionId, SessionFirstTurnPhase>`
- `session_pending_initial_prompt_present`: `Map<SessionId, Bool>`
- `session_pending_tool_results_count`: `Map<SessionId, u64>`
- `session_lifecycle_terminal`: `Map<SessionId, SessionDocumentLifecycle>`
- `session_live_channel_id`: `Map<SessionId, String>`
- `session_live_interaction_id`: `Map<SessionId, String>`
- `session_live_transcript_reconciliation`: `Map<SessionId, LiveTranscriptReconciliation>`
- `session_live_provisional_transcript_present`: `Map<SessionId, Bool>`
- `session_live_assistant_playback_response_id`: `Map<SessionId, String>`
- `session_live_assistant_playback_item_id`: `Map<SessionId, String>`
- `session_live_assistant_playback_content_index`: `Map<SessionId, u64>`
- `session_live_assistant_final_chars`: `Map<SessionId, u64>`
- `session_live_assistant_final_digest`: `Map<SessionId, String>`
- `session_live_assistant_terminal_observation`: `Map<SessionId, LiveAssistantPlaybackTerminalObservation>`
- `session_live_assistant_terminal_prefix_chars`: `Map<SessionId, u64>`
- `session_live_assistant_terminal_prefix_digest`: `Map<SessionId, String>`
- `session_instruction_owner`: `Map<SessionId, InstructionTargetOwner>`
- `session_instruction_owner_mob`: `Map<SessionId, String>`
- `session_instruction_target_generation`: `Map<SessionId, u64>`
- `session_instruction_target_revision`: `Map<SessionId, Map<String, u64>>`
- `session_instruction_target_effect`: `Map<SessionId, Map<String, InstructionEffect>>`
- `session_instruction_target_digest`: `Map<SessionId, Map<String, String>>`
- `session_instruction_target_bytes`: `Map<SessionId, Map<String, u64>>`
- `session_instruction_effective_revision`: `Map<SessionId, Map<String, u64>>`
- `session_instruction_effective_effect`: `Map<SessionId, Map<String, InstructionEffect>>`
- `session_instruction_effective_digest`: `Map<SessionId, Map<String, String>>`
- `session_instruction_effective_bytes`: `Map<SessionId, Map<String, u64>>`
- `session_instruction_effective_generation`: `Map<SessionId, u64>`
- `session_instruction_entry_sequence`: `Map<SessionId, u64>`
- `session_activation_rows`: `Map<SessionId, Map<String, u64>>`
- `session_activation_retired`: `Map<SessionId, Map<String, u64>>`
- `session_activation_head_origin`: `Map<SessionId, Map<String, ActivationHeadOrigin>>`
- `session_guidance_version`: `Map<SessionId, Map<String, u64>>`
- `session_guidance_digest`: `Map<SessionId, Map<String, String>>`
- `session_guidance_rendering`: `Map<SessionId, Map<String, Option<String>>>`
- `session_guidance_status`: `Map<SessionId, Map<String, GuidanceStatus>>`

## Inputs
- `MarkSessionInitialTurnPending`(session_id: SessionId)
- `StartSessionInitialTurn`(session_id: SessionId)
- `StageSessionInitialPrompt`(session_id: SessionId, prompt_has_content: Bool)
- `StageSessionToolResults`(session_id: SessionId, result_count: u64)
- `ConsumeSessionDeferredInputs`(session_id: SessionId)
- `RestoreSessionConsumedInputs`(session_id: SessionId, restore_first_turn_pending: Bool, pending_initial_prompt_present: Bool, pending_tool_result_message_count: u64)
- `RecoverSessionFirstTurnPhase`(session_id: SessionId, phase: SessionFirstTurnPhase, pending_initial_prompt_present: Bool, pending_tool_result_message_count: u64)
- `ResolveSessionFirstTurnOverridesAllowed`(session_id: SessionId)
- `ResolveRealtimeItemObserved`(role: RealtimeTranscriptRoleKind, response_discarded: Bool)
- `ResolveRealtimeItemSkipped`
- `ResolveRealtimeUserTranscriptFinal`(text_present: Bool, segment_empty: Bool, segment_matches: Bool)
- `ResolveRealtimeUserContentFinal`(content_present: Bool, segment_empty: Bool, segment_matches: Bool)
- `ResolveRealtimeUserContentIdentity`(identity_fields_valid: Bool, key_tombstoned: Bool, predecessor_materialized: Bool, existing_identity_present: Bool, existing_payload_matches: Bool, target_item_id_available: Bool, reducer_commit_proof_required: Bool, reducer_commit_proof_present: Bool)
- `ResolveRealtimeUserContentBlobStage`(pending_present: Bool, pending_matches_request: Bool)
- `ResolveRealtimeUserContentBlobRecovery`(pending_present: Bool, request_matches_pending: Bool, pending_blob_valid: Bool)
- `ResolveRealtimeUserContentBlobFinalize`(pending_present: Bool, pending_matches_committed: Bool)
- `ResolveRealtimeAssistantDelta`(response_id_valid: Bool, response_discarded: Bool, delta_id_present: Bool, delta_id_seen: Bool, item_has_text: Bool, current_lane: RealtimeTranscriptLaneKind, requested_lane: RealtimeTranscriptLaneKind, response_completed: Bool, text_after_write_present: Bool)
- `ResolveRealtimeAssistantTextReplacement`(response_id_valid: Bool, response_discarded: Bool, item_materialized: Bool, item_has_text: Bool, current_lane: RealtimeTranscriptLaneKind, requested_lane: RealtimeTranscriptLaneKind, response_completed: Bool, text_after_replace_present: Bool)
- `ResolveRealtimeAssistantTurnCompleted`(response_id_valid: Bool, response_discarded: Bool, stop_reason: RealtimeTranscriptStopReasonKind)
- `ResolveRealtimeAssistantTurnInterrupted`(response_id_valid: Bool)
- `ResolveRealtimeAssistantPlaybackSnapshot`(target_matches: Bool, snapshot_present: Bool, response_discarded: Bool, item_materialized: Bool, requested_lane: RealtimeTranscriptLaneKind)
- `ResolveRealtimeMaterializeCandidate`(item_materialized: Bool, predecessor_materialized: Bool, item_skipped: Bool, item_ready: Bool, item_text_present: Bool, role: RealtimeTranscriptRoleKind, response_id_present: Bool, completion_present: Bool, completion_usage_consumed: Bool)
- `RestoreRealtimeTranscriptState`(item_count: u64, first_seen_count: u64, first_seen_unique_count: u64, every_item_has_order_entry: Bool, every_order_entry_has_item: Bool, all_materialized_predecessor_references_exist: Bool, no_self_predecessor_references: Bool, causal_graph_acyclic: Bool, all_materialized_items_have_materialized_ancestry: Bool, all_identity_fields_valid: Bool, all_user_content_identity_keys_match: Bool, all_user_content_identity_fields_valid: Bool, all_user_content_identity_item_ids_unique: Bool, all_user_content_identities_reference_materialized_user_items: Bool, all_user_content_tombstones_valid: Bool, user_content_identities_and_tombstones_disjoint: Bool, pending_user_content_blob_fields_valid: Bool, pending_user_content_blob_uncommitted: Bool, all_delta_ids_valid: Bool, all_completion_response_ids_valid: Bool, all_discarded_response_ids_valid: Bool, all_materialized_items_were_ready_or_skipped: Bool, all_assistant_items_have_response_unless_skipped: Bool, all_ready_assistant_items_have_completion_or_are_skipped: Bool, all_materialized_assistant_completions_consumed: Bool, all_completed_assistant_text_items_are_ready_or_materialized_or_skipped: Bool, all_discarded_assistant_items_are_skipped_or_materialized: Bool)
- `AdmitLiveInteractionTranscript`(session_id: SessionId, channel_id: String, interaction_id: String)
- `StageLiveProvisionalUserTranscript`(session_id: SessionId, channel_id: String, interaction_id: String, provisional_has_content: Bool)
- `ReconcileLiveFinalUserTranscript`(session_id: SessionId, channel_id: String, interaction_id: String, reconciliation: LiveTranscriptReconciliation)
- `CompleteLiveInteractionTranscript`(session_id: SessionId, channel_id: String, interaction_id: String)
- `AdmitLiveAssistantPlaybackTarget`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64)
- `RecoverLiveAssistantPlaybackTarget`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64)
- `ResolveLiveAssistantPlaybackOnChannelClose`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64)
- `ObserveLiveAssistantPlaybackSnapshot`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64, snapshot_chars: u64, snapshot_digest: String, canonical_chars: u64, canonical_digest: String, prefix_matches_snapshot: Bool, observation_only: Bool)
- `ObserveLiveAssistantPlaybackFinal`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64, authoritative_assistant_chars: u64, authoritative_text_digest: String, pending_terminal_observation: LiveAssistantPlaybackTerminalObservation, pending_reported_prefix_chars: u64, pending_reported_prefix_digest: String, reported_prefix_matches_authoritative: Bool)
- `RecoverLiveAssistantPlaybackFinal`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64, authoritative_assistant_chars: u64, authoritative_text_digest: String)
- `ObserveLiveAssistantPlaybackTerminal`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64, observation: LiveAssistantPlaybackTerminalObservation, reported_prefix_chars: u64, reported_prefix_digest: String, authoritative_assistant_chars: u64, authoritative_text_digest: String, authoritative_assistant_final: Bool, reported_prefix_matches_authoritative: Bool)
- `RecoverLiveAssistantPlaybackTerminal`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64, observation: LiveAssistantPlaybackTerminalObservation, reported_prefix_chars: u64, reported_prefix_digest: String)
- `ClassifyLiveContextCommittedRow`(session_id: SessionId, canonical_row_sequence: u64, row_kind: LiveContextCommittedRowKind, provenance: LiveContextCommittedTextProvenance, content_digest: String, store_commit_authority: String)
- `AuthorizeSessionMetadataPersist`(schema_version: u64, model_present: Bool)
- `AuthorizeSessionBuildStatePersist`(mob_tool_authority_context_present: Bool, mob_tool_authority_context_generated: Bool)
- `RestoreSessionBuildState`
- `ResolvePendingContinuation`(session_tail: ObservedSessionTailKind, staged_tool_result_count: u64)
- `AuthorizeSessionResumeOverrides`(provider_override_present: Bool, model_override_present: Bool, self_hosted_server_override_present: Bool, has_build_only_overrides: Bool, first_turn_phase: SessionFirstTurnPhase)
- `ClassifyLiveSessionAuthority`(stored_transcript_diverged: Bool, live_has_uncommitted_transcript: Bool, stored_is_archived: Bool)
- `RecoverSessionFromStore`(session_id: SessionId, has_metadata: Bool, has_build_state: Bool, runtime_projection_quarantined: Bool)
- `ResolveRuntimeCheckpointProjection`(session_id: SessionId)
- `ResolveSessionDocumentLifecycleMerge`(session_id: SessionId, authority_archived: Bool, candidate_archived: Bool)
- `ClassifyDurableTail`(session_id: SessionId, candidate_id: RecoveryCandidateId, relation: DurableHeadRelation, run_id_cardinality: RunIdCardinality, terminal_stop_reason: DurableTailStopReason, dangling_tool_use_count: u64, orphan_tool_result_count: u64, messages_after_terminal: Bool, run_cursor: DurableTailRunCursor, cursor_inputs_open: Bool)
- `ApplyPendingToolResults`(session_id: SessionId, result_count: u64)
- `TranscriptEdit`(session_id: SessionId, fork_or_rewrite_directive: TranscriptEditKind)
- `RecoverSessionLifecycleTerminal`(session_id: SessionId, terminal: SessionDocumentLifecycle)
- `ReviveArchivedSessionDocument`(session_id: SessionId)
- `ArchiveSessionDocument`(session_id: SessionId, runtime_backed: Bool, durable_document_present: Bool, runtime_observation: SessionArchiveRuntimeObservation)
- `RecoverSessionInstructionState`(session_id: SessionId, owner: InstructionTargetOwner, owner_mob: String, target_generation: u64, entry_sequence: u64)
- `RecoverSessionInstructionTarget`(session_id: SessionId, revision: Map<String, u64>, effect: Map<String, InstructionEffect>, digest: Map<String, String>, bytes: Map<String, u64>)
- `RecoverSessionInstructionEffective`(session_id: SessionId, revision: Map<String, u64>, effect: Map<String, InstructionEffect>, digest: Map<String, String>, bytes: Map<String, u64>, generation: u64, last_entry_sequence: u64)
- `RecordInstructionTarget`(session_id: SessionId, mob_id: String, generation: u64, revision: Map<String, u64>, effect: Map<String, InstructionEffect>, digest: Map<String, String>, bytes: Map<String, u64>, member_bound: Bool)
- `SetSessionInstruction`(session_id: SessionId, slot: String, revision: u64, effect: InstructionEffect, digest: String, body_bytes: u64, member_bound: Bool)
- `RebindInstructionOwner`(session_id: SessionId, owner: InstructionTargetOwner, mob_id: String, member_bound: Bool)
- `ReleaseInstructionTarget`(session_id: SessionId, mob_id: String)
- `ResolveRunStartInstructions`(session_id: SessionId, run_start: InstructionRunStart, lowering: InstructionLowering)
- `AuthorizeInstructionFold`(session_id: SessionId, at_run_start: Bool, lowering: InstructionLowering)
- `RecoverSessionActivationBodies`(session_id: SessionId, rows: Map<String, u64>, retired: Map<String, u64>, head_origin: Map<String, ActivationHeadOrigin>)
- `AuthorizeActivationBodyRetirement`(session_id: SessionId)
- `RecoverSessionGuidance`(session_id: SessionId, records: u64, version: Map<String, u64>, digest: Map<String, String>, rendering: Map<String, Option<String>>, status: Map<String, GuidanceStatus>)
- `ObserveGuidanceAtBuild`(session_id: SessionId, guidance: String, version: u64, digest: String, applicable: Bool, born_with: Bool, road: GuidanceBuildRoad, creates: Bool)
- `GiveGuidanceAtRunStart`(session_id: SessionId, guidance: String, run_start: InstructionRunStart, rendering: Option<String>, road: GuidanceBuildRoad)
- `FoldGuidance`(session_id: SessionId, guidance: String)
- `CarryGuidanceAtFork`(session_id: SessionId, guidance: String, carried: Bool)
- `ReplaceGuidancePrompt`(session_id: SessionId, guidance: String, birth_prompt: Bool)
- `CloseGuidanceAtRunStart`(session_id: SessionId, guidance: String, run_start: InstructionRunStart, road: GuidanceBuildRoad)

## Signals

## Effects
- `RealtimeAssistantSnapshotMaterializationAuthorized`(lane: RealtimeTranscriptLaneKind)
- `SessionFirstTurnPhaseResolved`(phase: SessionFirstTurnPhase, was_pending: Bool)
- `SessionFirstTurnOverridesResolved`(allowed: Bool)
- `SessionInitialPromptStageResolved`(decision: SessionInitialPromptStageDecision)
- `SessionToolResultsStageResolved`(accepted_count: u64)
- `SessionConsumedInputsRestoreResolved`(restore_first_turn_pending: Bool, restore_initial_prompt: Bool, restore_tool_results: Bool)
- `SessionFirstTurnPhaseRecovered`
- `RealtimeTranscriptEventResolved`(observe_item: Bool, observe_skipped: Bool, write_user_segment: Bool, append_assistant_segment: Bool, replace_assistant_segment: Bool, promote_lane: Bool, mark_item_ready: Bool, record_delta_id: Bool, remove_completion: Bool, record_completion: Bool, discard_response: Bool, discard_response_by_lane: Bool, mark_response_ready: Bool, materialize_ready_items: Bool)
- `RealtimeMaterializeCandidateResolved`(decision: RealtimeTranscriptMaterializeDecision, consume_usage: Bool)
- `RealtimeUserContentIdentityResolved`(disposition: RealtimeUserContentIdentityDisposition)
- `RealtimeUserContentBlobStageResolved`(disposition: RealtimeUserContentBlobStageDisposition)
- `RealtimeUserContentBlobRecoveryResolved`(disposition: RealtimeUserContentBlobRecoveryDisposition)
- `RealtimeUserContentBlobFinalizeResolved`(disposition: RealtimeUserContentBlobFinalizeDisposition)
- `RealtimeTranscriptSnapshotRestoreAuthorized`
- `LiveInteractionTranscriptAdmitted`(session_id: SessionId, channel_id: String, interaction_id: String)
- `LiveProvisionalUserTranscriptStaged`(session_id: SessionId, channel_id: String, interaction_id: String)
- `LiveFinalUserTranscriptReconciled`(session_id: SessionId, channel_id: String, interaction_id: String, reconciliation: LiveTranscriptReconciliation)
- `LiveInteractionTranscriptCompleted`(session_id: SessionId, channel_id: String, interaction_id: String)
- `LiveAssistantPlaybackTargetAdmitted`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64)
- `LiveAssistantPlaybackTargetRecovered`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64)
- `LiveAssistantPlaybackFinalObserved`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64, authoritative_assistant_chars: u64, authoritative_text_digest: String)
- `LiveAssistantPlaybackFinalRecovered`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64, authoritative_assistant_chars: u64, authoritative_text_digest: String)
- `LiveAssistantPlaybackTerminalObserved`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64, observation: LiveAssistantPlaybackTerminalObservation, reported_prefix_chars: u64, reported_prefix_digest: String)
- `LiveAssistantPlaybackTerminalRecovered`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64, observation: LiveAssistantPlaybackTerminalObservation, reported_prefix_chars: u64, reported_prefix_digest: String)
- `LiveAssistantPlaybackTerminalResolved`(session_id: SessionId, channel_id: String, interaction_id: String, response_id: String, item_id: String, content_index: u64, disposition: LiveAssistantPlaybackTerminalDisposition, canonical_chars: Option<u64>, canonical_text_digest: Option<String>, biological_hearing_claimed: Bool, continues_provider_group: Bool, observed_snapshot_digest: Option<String>)
- `LiveContextCommittedRowClassified`(session_id: SessionId, canonical_row_sequence: u64, row_kind: LiveContextCommittedRowKind, provenance: LiveContextCommittedTextProvenance, disposition: LiveContextCommittedRowDisposition, content_digest: String, store_commit_authority: String)
- `SessionMetadataPersistAuthorized`
- `SessionBuildStatePersistAuthorized`
- `SessionBuildStateRestoreAuthorized`
- `PendingContinuationResolved`(disposition: PendingContinuationDisposition)
- `PendingContinuationPublicTerminalResolved`(terminal: PendingContinuationPublicTerminal)
- `SessionResumeOverridesAuthorized`(provider_selection: ResumeProviderSelection, self_hosted_selection: ResumeSelfHostedSelection, provider_overridden: Bool)
- `SessionResumeOverridesRejected`(reason: ResumeOverrideRejection)
- `LiveSessionAuthorityClassified`(authority: LiveSessionAuthorityKind, reason: LiveSessionAuthorityReason)
- `SessionStoreRecoverySourceResolved`(recoverable: Bool)
- `RuntimeCheckpointProjectionResolved`(disposition: RuntimeCheckpointProjectionDisposition)
- `SessionDocumentLifecycleMergeResolved`(merge: SessionDocumentLifecycleMerge)
- `DurableTailClassified`(candidate_id: RecoveryCandidateId, class: DurableTailRecoveryClass)
- `SessionToolResultsApplied`(session_id: SessionId, applied_count: u64)
- `TranscriptRewriteCommitted`(kind: TranscriptEditKind, success: Bool)
- `SessionLifecycleTerminalRecovered`
- `SessionRevivalResolved`
- `SessionArchiveResolved`(disposition: SessionArchiveDisposition, write_document: Bool, retire_runtime: Bool)
- `SessionInstructionStateRecovered`
- `InstructionTargetRecorded`(generation: u64, outcome: InstructionWriteOutcome)
- `InstructionTargetRefused`(refusal: InstructionWriteRefusal)
- `InstructionOwnerRebound`(owner: InstructionTargetOwner)
- `InstructionTargetReleased`(was_owned: Bool)
- `InstructionEntryAuthorized`(entry_sequence: u64, generation: u64)
- `InstructionEntryNotNeeded`
- `InstructionApplicationDeferred`(reason: InstructionDeferReason)
- `InstructionFoldAuthorized`(entry_sequence: u64, source: InstructionFoldSource, generation: u64)
- `ActivationBodyRetirementAuthorized`
- `SessionGuidanceRecovered`
- `GuidanceGiven`
- `GuidanceKept`
- `GuidanceDeferred`
- `GuidanceUnavailable`
- `GuidanceNotApplicable`
- `GuidanceNotNeeded`

## Helpers
- `phase_allows_initial_turn_overrides`(phase: SessionFirstTurnPhase) -> `Bool`
- `should_store_initial_prompt`(phase: SessionFirstTurnPhase, prompt_has_content: Bool) -> `Bool`
- `realtime_delta_is_duplicate`(delta_id_present: Bool, delta_id_seen: Bool) -> `Bool`
- `realtime_lane_accepts`(item_has_text: Bool, current_lane: RealtimeTranscriptLaneKind, requested_lane: RealtimeTranscriptLaneKind) -> `Bool`
- `realtime_should_mark_ready_after_write`(response_completed: Bool, text_after_write_present: Bool) -> `Bool`
- `realtime_stop_reason_discards`(stop_reason: RealtimeTranscriptStopReasonKind) -> `Bool`
- `realtime_stop_reason_removes_completion`(stop_reason: RealtimeTranscriptStopReasonKind) -> `Bool`
- `realtime_stop_reason_records_completion`(stop_reason: RealtimeTranscriptStopReasonKind) -> `Bool`
- `tail_has_pending_boundary`(session_tail: ObservedSessionTailKind) -> `Bool`
- `has_effective_pending_boundary`(session_tail: ObservedSessionTailKind, staged_tool_result_count: u64) -> `Bool`
- `resume_reject_provider_requires_model`(provider_override_present: Bool, model_override_present: Bool) -> `Bool`
- `resume_reject_build_only_after_first_turn`(has_build_only_overrides: Bool, first_turn_phase: SessionFirstTurnPhase) -> `Bool`
- `resume_overrides_admissible`(provider_override_present: Bool, model_override_present: Bool, has_build_only_overrides: Bool, first_turn_phase: SessionFirstTurnPhase) -> `Bool`
- `resume_provider_recompute_from_model`(model_override_present: Bool, provider_override_present: Bool) -> `Bool`
- `store_projection_can_recover_authority`(has_metadata: Bool, has_build_state: Bool, runtime_projection_quarantined: Bool) -> `Bool`
- `archive_should_retire_runtime`(runtime_backed: Bool, durable_document_present: Bool, runtime_observation: SessionArchiveRuntimeObservation) -> `Bool`
- `instruction_slot_maps_consistent`(revision: Map<String, u64>, effect: Map<String, InstructionEffect>, digest: Map<String, String>, bytes: Map<String, u64>) -> `Bool`
- `instruction_slot_count_within_limit`(revision: Map<String, u64>) -> `Bool`
- `instruction_slot_set_empty`(revision: Map<String, u64>) -> `Bool`
- `instruction_change_pending`(target_revision: Map<String, u64>, target_effect: Map<String, InstructionEffect>, target_digest: Map<String, String>, effective_revision: Map<String, u64>, effective_effect: Map<String, InstructionEffect>, effective_digest: Map<String, String>) -> `Bool`
- `instruction_entry_lowers`(lowering: InstructionLowering) -> `Bool`
- `activation_body_maps_consistent`(rows: Map<String, u64>, retired: Map<String, u64>, head_origin: Map<String, ActivationHeadOrigin>) -> `Bool`
- `guidance_maps_consistent`(version: Map<String, u64>, digest: Map<String, String>, rendering: Map<String, Option<String>>, status: Map<String, GuidanceStatus>) -> `Bool`
- `guidance_status_given`(status: GuidanceStatus) -> `Bool`
- `guidance_status_closable`(status: GuidanceStatus) -> `Bool`
- `guidance_due_on_road`(status: GuidanceStatus, road: GuidanceBuildRoad) -> `Bool`

## Invariants
- `live_interaction_transcript_binding_is_complete`
- `committed_live_transcript_had_provisional_admission`
- `live_assistant_playback_target_is_complete_and_interaction_bound`
- `instruction_state_maps_lockstep`
- `instruction_owner_present_with_target`
- `instruction_slot_count_bounded`
- `instruction_active_bytes_bounded`
- `instruction_entry_sequence_covers_effective`
- `instruction_mob_owner_names_its_mob`
- `activation_body_maps_lockstep`
- `activation_effective_body_live`
- `guidance_state_maps_lockstep`

## Transitions
### `MarkSessionInitialTurnPendingInactiveOrPending`
- From: `Ready`
- On: `MarkSessionInitialTurnPending`(session_id)
- Guards:
  - ``
- Emits: `SessionFirstTurnPhaseResolved`
- To: `Ready`

### `MarkSessionInitialTurnPendingConsumed`
- From: `Ready`
- On: `MarkSessionInitialTurnPending`(session_id)
- Guards:
  - ``
- Emits: `SessionFirstTurnPhaseResolved`
- To: `Ready`

### `StartSessionInitialTurnPending`
- From: `Ready`
- On: `StartSessionInitialTurn`(session_id)
- Guards:
  - ``
- Emits: `SessionFirstTurnPhaseResolved`
- To: `Ready`

### `StartSessionInitialTurnInactive`
- From: `Ready`
- On: `StartSessionInitialTurn`(session_id)
- Guards:
  - ``
- Emits: `SessionFirstTurnPhaseResolved`
- To: `Ready`

### `StartSessionInitialTurnConsumed`
- From: `Ready`
- On: `StartSessionInitialTurn`(session_id)
- Guards:
  - ``
- Emits: `SessionFirstTurnPhaseResolved`
- To: `Ready`

### `ResolveSessionFirstTurnOverridesAllowed`
- From: `Ready`
- On: `ResolveSessionFirstTurnOverridesAllowed`(session_id)
- Guards:
  - ``
- Emits: `SessionFirstTurnOverridesResolved`
- To: `Ready`

### `ResolveSessionFirstTurnOverridesDenied`
- From: `Ready`
- On: `ResolveSessionFirstTurnOverridesAllowed`(session_id)
- Guards:
  - ``
- Emits: `SessionFirstTurnOverridesResolved`
- To: `Ready`

### `StageSessionInitialPromptStore`
- From: `Ready`
- On: `StageSessionInitialPrompt`(session_id, prompt_has_content)
- Guards:
  - ``
- Emits: `SessionInitialPromptStageResolved`
- To: `Ready`

### `StageSessionInitialPromptClear`
- From: `Ready`
- On: `StageSessionInitialPrompt`(session_id, prompt_has_content)
- Guards:
  - ``
- Emits: `SessionInitialPromptStageResolved`
- To: `Ready`

### `StageSessionToolResults`
- From: `Ready`
- On: `StageSessionToolResults`(session_id, result_count)
- Guards:
  - ``
- Emits: `SessionToolResultsStageResolved`
- To: `Ready`

### `ConsumeSessionDeferredInputsPending`
- From: `Ready`
- On: `ConsumeSessionDeferredInputs`(session_id)
- Guards:
  - ``
- Emits: `SessionFirstTurnPhaseResolved`
- To: `Ready`

### `ConsumeSessionDeferredInputsInactive`
- From: `Ready`
- On: `ConsumeSessionDeferredInputs`(session_id)
- Guards:
  - ``
- Emits: `SessionFirstTurnPhaseResolved`
- To: `Ready`

### `ConsumeSessionDeferredInputsConsumed`
- From: `Ready`
- On: `ConsumeSessionDeferredInputs`(session_id)
- Guards:
  - ``
- Emits: `SessionFirstTurnPhaseResolved`
- To: `Ready`

### `RestoreSessionConsumedInputs`
- From: `Ready`
- On: `RestoreSessionConsumedInputs`(session_id, restore_first_turn_pending, pending_initial_prompt_present, pending_tool_result_message_count)
- Guards:
  - ``
- Emits: `SessionConsumedInputsRestoreResolved`
- To: `Ready`

### `RestoreSessionConsumedInputsNoPhaseRollback`
- From: `Ready`
- On: `RestoreSessionConsumedInputs`(session_id, restore_first_turn_pending, pending_initial_prompt_present, pending_tool_result_message_count)
- Guards:
  - ``
- Emits: `SessionConsumedInputsRestoreResolved`
- To: `Ready`

### `RecoverSessionFirstTurnPhase`
- From: `Ready`
- On: `RecoverSessionFirstTurnPhase`(session_id, phase, pending_initial_prompt_present, pending_tool_result_message_count)
- Guards:
  - ``
- Emits: `SessionFirstTurnPhaseRecovered`
- To: `Ready`

### `ResolveRealtimeItemObservedDiscardedAssistant`
- From: `Ready`
- On: `ResolveRealtimeItemObserved`(role, response_discarded)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeItemObservedPresent`
- From: `Ready`
- On: `ResolveRealtimeItemObserved`(role, response_discarded)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeItemSkipped`
- From: `Ready`
- On: `ResolveRealtimeItemSkipped`()
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeUserTranscriptFinalEmpty`
- From: `Ready`
- On: `ResolveRealtimeUserTranscriptFinal`(text_present, segment_empty, segment_matches)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeUserTranscriptFinalStore`
- From: `Ready`
- On: `ResolveRealtimeUserTranscriptFinal`(text_present, segment_empty, segment_matches)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeUserTranscriptFinalReplayOrConflict`
- From: `Ready`
- On: `ResolveRealtimeUserTranscriptFinal`(text_present, segment_empty, segment_matches)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeUserContentIdentityInvalid`
- From: `Ready`
- On: `ResolveRealtimeUserContentIdentity`(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
- Guards:
  - ``
- Emits: `RealtimeUserContentIdentityResolved`
- To: `Ready`

### `ResolveRealtimeUserContentIdentityUnmaterializedPredecessor`
- From: `Ready`
- On: `ResolveRealtimeUserContentIdentity`(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
- Guards:
  - ``
- Emits: `RealtimeUserContentIdentityResolved`
- To: `Ready`

### `ResolveRealtimeUserContentIdentityConflict`
- From: `Ready`
- On: `ResolveRealtimeUserContentIdentity`(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
- Guards:
  - ``
- Emits: `RealtimeUserContentIdentityResolved`
- To: `Ready`

### `ResolveRealtimeUserContentIdentityReplay`
- From: `Ready`
- On: `ResolveRealtimeUserContentIdentity`(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
- Guards:
  - ``
- Emits: `RealtimeUserContentIdentityResolved`
- To: `Ready`

### `ResolveRealtimeUserContentIdentityCommitNew`
- From: `Ready`
- On: `ResolveRealtimeUserContentIdentity`(identity_fields_valid, key_tombstoned, predecessor_materialized, existing_identity_present, existing_payload_matches, target_item_id_available, reducer_commit_proof_required, reducer_commit_proof_present)
- Guards:
  - ``
- Emits: `RealtimeUserContentIdentityResolved`
- To: `Ready`

### `ResolveRealtimeUserContentBlobStageNew`
- From: `Ready`
- On: `ResolveRealtimeUserContentBlobStage`(pending_present, pending_matches_request)
- Guards:
  - ``
- Emits: `RealtimeUserContentBlobStageResolved`
- To: `Ready`

### `ResolveRealtimeUserContentBlobStageReuseExact`
- From: `Ready`
- On: `ResolveRealtimeUserContentBlobStage`(pending_present, pending_matches_request)
- Guards:
  - ``
- Emits: `RealtimeUserContentBlobStageResolved`
- To: `Ready`

### `ResolveRealtimeUserContentBlobStageRejectOccupied`
- From: `Ready`
- On: `ResolveRealtimeUserContentBlobStage`(pending_present, pending_matches_request)
- Guards:
  - ``
- Emits: `RealtimeUserContentBlobStageResolved`
- To: `Ready`

### `ResolveRealtimeUserContentBlobRecoveryNone`
- From: `Ready`
- On: `ResolveRealtimeUserContentBlobRecovery`(pending_present, request_matches_pending, pending_blob_valid)
- Guards:
  - ``
- Emits: `RealtimeUserContentBlobRecoveryResolved`
- To: `Ready`

### `ResolveRealtimeUserContentBlobRecoveryExact`
- From: `Ready`
- On: `ResolveRealtimeUserContentBlobRecovery`(pending_present, request_matches_pending, pending_blob_valid)
- Guards:
  - ``
- Emits: `RealtimeUserContentBlobRecoveryResolved`
- To: `Ready`

### `ResolveRealtimeUserContentBlobRecoveryCommitVerified`
- From: `Ready`
- On: `ResolveRealtimeUserContentBlobRecovery`(pending_present, request_matches_pending, pending_blob_valid)
- Guards:
  - ``
- Emits: `RealtimeUserContentBlobRecoveryResolved`
- To: `Ready`

### `ResolveRealtimeUserContentBlobRecoveryClearInvalid`
- From: `Ready`
- On: `ResolveRealtimeUserContentBlobRecovery`(pending_present, request_matches_pending, pending_blob_valid)
- Guards:
  - ``
- Emits: `RealtimeUserContentBlobRecoveryResolved`
- To: `Ready`

### `ResolveRealtimeUserContentBlobFinalizeNone`
- From: `Ready`
- On: `ResolveRealtimeUserContentBlobFinalize`(pending_present, pending_matches_committed)
- Guards:
  - ``
- Emits: `RealtimeUserContentBlobFinalizeResolved`
- To: `Ready`

### `ResolveRealtimeUserContentBlobFinalizeClearCommitted`
- From: `Ready`
- On: `ResolveRealtimeUserContentBlobFinalize`(pending_present, pending_matches_committed)
- Guards:
  - ``
- Emits: `RealtimeUserContentBlobFinalizeResolved`
- To: `Ready`

### `ResolveRealtimeUserContentBlobFinalizeRejectMismatch`
- From: `Ready`
- On: `ResolveRealtimeUserContentBlobFinalize`(pending_present, pending_matches_committed)
- Guards:
  - ``
- Emits: `RealtimeUserContentBlobFinalizeResolved`
- To: `Ready`

### `ResolveRealtimeUserContentFinalEmpty`
- From: `Ready`
- On: `ResolveRealtimeUserContentFinal`(content_present, segment_empty, segment_matches)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeUserContentFinalStore`
- From: `Ready`
- On: `ResolveRealtimeUserContentFinal`(content_present, segment_empty, segment_matches)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeUserContentFinalReplayOrConflict`
- From: `Ready`
- On: `ResolveRealtimeUserContentFinal`(content_present, segment_empty, segment_matches)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantDeltaInvalidOrDuplicate`
- From: `Ready`
- On: `ResolveRealtimeAssistantDelta`(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantDeltaDiscarded`
- From: `Ready`
- On: `ResolveRealtimeAssistantDelta`(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
- Guards:
  - ``
  - `not_a_duplicate`
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantDeltaLaneConflict`
- From: `Ready`
- On: `ResolveRealtimeAssistantDelta`(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantDeltaAccepted`
- From: `Ready`
- On: `ResolveRealtimeAssistantDelta`(response_id_valid, response_discarded, delta_id_present, delta_id_seen, item_has_text, current_lane, requested_lane, response_completed, text_after_write_present)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantReplacementInvalid`
- From: `Ready`
- On: `ResolveRealtimeAssistantTextReplacement`(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantReplacementDiscarded`
- From: `Ready`
- On: `ResolveRealtimeAssistantTextReplacement`(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantReplacementLocked`
- From: `Ready`
- On: `ResolveRealtimeAssistantTextReplacement`(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantReplacementLaneConflict`
- From: `Ready`
- On: `ResolveRealtimeAssistantTextReplacement`(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantReplacementAccepted`
- From: `Ready`
- On: `ResolveRealtimeAssistantTextReplacement`(response_id_valid, response_discarded, item_materialized, item_has_text, current_lane, requested_lane, response_completed, text_after_replace_present)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantTurnCompletedInvalid`
- From: `Ready`
- On: `ResolveRealtimeAssistantTurnCompleted`(response_id_valid, response_discarded, stop_reason)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantTurnCompletedDiscard`
- From: `Ready`
- On: `ResolveRealtimeAssistantTurnCompleted`(response_id_valid, response_discarded, stop_reason)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantTurnCompletedToolUse`
- From: `Ready`
- On: `ResolveRealtimeAssistantTurnCompleted`(response_id_valid, response_discarded, stop_reason)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantTurnCompletedRecord`
- From: `Ready`
- On: `ResolveRealtimeAssistantTurnCompleted`(response_id_valid, response_discarded, stop_reason)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantPlaybackSnapshot`
- From: `Ready`
- On: `ResolveRealtimeAssistantPlaybackSnapshot`(target_matches, snapshot_present, response_discarded, item_materialized, requested_lane)
- Guards:
  - ``
- Emits: `RealtimeAssistantSnapshotMaterializationAuthorized`
- To: `Ready`

### `ResolveRealtimeAssistantTurnInterruptedInvalid`
- From: `Ready`
- On: `ResolveRealtimeAssistantTurnInterrupted`(response_id_valid)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeAssistantTurnInterruptedValid`
- From: `Ready`
- On: `ResolveRealtimeAssistantTurnInterrupted`(response_id_valid)
- Guards:
  - ``
- Emits: `RealtimeTranscriptEventResolved`
- To: `Ready`

### `ResolveRealtimeMaterializeAlreadyDone`
- From: `Ready`
- On: `ResolveRealtimeMaterializeCandidate`(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
- Guards:
  - ``
- Emits: `RealtimeMaterializeCandidateResolved`
- To: `Ready`

### `ResolveRealtimeMaterializeWaitForPredecessor`
- From: `Ready`
- On: `ResolveRealtimeMaterializeCandidate`(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
- Guards:
  - ``
- Emits: `RealtimeMaterializeCandidateResolved`
- To: `Ready`

### `ResolveRealtimeMaterializeSkipped`
- From: `Ready`
- On: `ResolveRealtimeMaterializeCandidate`(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
- Guards:
  - ``
- Emits: `RealtimeMaterializeCandidateResolved`
- To: `Ready`

### `ResolveRealtimeMaterializeWaitForReadyText`
- From: `Ready`
- On: `ResolveRealtimeMaterializeCandidate`(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
- Guards:
  - ``
- Emits: `RealtimeMaterializeCandidateResolved`
- To: `Ready`

### `ResolveRealtimeMaterializeUser`
- From: `Ready`
- On: `ResolveRealtimeMaterializeCandidate`(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
- Guards:
  - ``
- Emits: `RealtimeMaterializeCandidateResolved`
- To: `Ready`

### `ResolveRealtimeMaterializeAssistant`
- From: `Ready`
- On: `ResolveRealtimeMaterializeCandidate`(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
- Guards:
  - ``
- Emits: `RealtimeMaterializeCandidateResolved`
- To: `Ready`

### `ResolveRealtimeMaterializeAssistantMissingCompletion`
- From: `Ready`
- On: `ResolveRealtimeMaterializeCandidate`(item_materialized, predecessor_materialized, item_skipped, item_ready, item_text_present, role, response_id_present, completion_present, completion_usage_consumed)
- Guards:
  - ``
- Emits: `RealtimeMaterializeCandidateResolved`
- To: `Ready`

### `AuthorizeRestoreRealtimeTranscriptState`
- From: `Ready`
- On: `RestoreRealtimeTranscriptState`(item_count, first_seen_count, first_seen_unique_count, every_item_has_order_entry, every_order_entry_has_item, all_materialized_predecessor_references_exist, no_self_predecessor_references, causal_graph_acyclic, all_materialized_items_have_materialized_ancestry, all_identity_fields_valid, all_user_content_identity_keys_match, all_user_content_identity_fields_valid, all_user_content_identity_item_ids_unique, all_user_content_identities_reference_materialized_user_items, all_user_content_tombstones_valid, user_content_identities_and_tombstones_disjoint, pending_user_content_blob_fields_valid, pending_user_content_blob_uncommitted, all_delta_ids_valid, all_completion_response_ids_valid, all_discarded_response_ids_valid, all_materialized_items_were_ready_or_skipped, all_assistant_items_have_response_unless_skipped, all_ready_assistant_items_have_completion_or_are_skipped, all_materialized_assistant_completions_consumed, all_completed_assistant_text_items_are_ready_or_materialized_or_skipped, all_discarded_assistant_items_are_skipped_or_materialized)
- Guards:
  - ``
- Emits: `RealtimeTranscriptSnapshotRestoreAuthorized`
- To: `Ready`

### `AdmitLiveInteractionTranscript`
- From: `Ready`
- On: `AdmitLiveInteractionTranscript`(session_id, channel_id, interaction_id)
- Guards:
  - ``
- Emits: `LiveInteractionTranscriptAdmitted`
- To: `Ready`

### `StageLiveProvisionalUserTranscript`
- From: `Ready`
- On: `StageLiveProvisionalUserTranscript`(session_id, channel_id, interaction_id, provisional_has_content)
- Guards:
  - ``
- Emits: `LiveProvisionalUserTranscriptStaged`
- To: `Ready`

### `ReconcileLiveFinalUserTranscript`
- From: `Ready`
- On: `ReconcileLiveFinalUserTranscript`(session_id, channel_id, interaction_id, reconciliation)
- Guards:
  - ``
- Emits: `LiveFinalUserTranscriptReconciled`
- To: `Ready`

### `CompleteLiveInteractionTranscript`
- From: `Ready`
- On: `CompleteLiveInteractionTranscript`(session_id, channel_id, interaction_id)
- Guards:
  - ``
- Emits: `LiveInteractionTranscriptCompleted`
- To: `Ready`

### `AdmitLiveAssistantPlaybackTarget`
- From: `Ready`
- On: `AdmitLiveAssistantPlaybackTarget`(session_id, channel_id, interaction_id, response_id, item_id, content_index)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackTargetAdmitted`
- To: `Ready`

### `RecoverLiveAssistantPlaybackTarget`
- From: `Ready`
- On: `RecoverLiveAssistantPlaybackTarget`(session_id, channel_id, interaction_id, response_id, item_id, content_index)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackTargetRecovered`
- To: `Ready`

### `ResolveLiveAssistantPlaybackOnChannelClose`
- From: `Ready`
- On: `ResolveLiveAssistantPlaybackOnChannelClose`(session_id, channel_id, interaction_id, response_id, item_id, content_index)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackTerminalResolved`
- To: `Ready`

### `ObserveLiveAssistantPlaybackSnapshot`
- From: `Ready`
- On: `ObserveLiveAssistantPlaybackSnapshot`(session_id, channel_id, interaction_id, response_id, item_id, content_index, snapshot_chars, snapshot_digest, canonical_chars, canonical_digest, prefix_matches_snapshot, observation_only)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackTerminalResolved`
- To: `Ready`

### `ObserveLiveAssistantPlaybackFinalPendingTerminal`
- From: `Ready`
- On: `ObserveLiveAssistantPlaybackFinal`(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackFinalObserved`
- To: `Ready`

### `RecoverLiveAssistantPlaybackFinal`
- From: `Ready`
- On: `RecoverLiveAssistantPlaybackFinal`(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackFinalRecovered`
- To: `Ready`

### `ObserveLiveAssistantPlaybackTerminalPendingFinal`
- From: `Ready`
- On: `ObserveLiveAssistantPlaybackTerminal`(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackTerminalObserved`
- To: `Ready`

### `RecoverLiveAssistantPlaybackTerminal`
- From: `Ready`
- On: `RecoverLiveAssistantPlaybackTerminal`(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackTerminalRecovered`
- To: `Ready`

### `ObserveLiveAssistantPlaybackFinalJoinsComplete`
- From: `Ready`
- On: `ObserveLiveAssistantPlaybackFinal`(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackTerminalResolved`
- To: `Ready`

### `ObserveLiveAssistantPlaybackFinalJoinsPrefix`
- From: `Ready`
- On: `ObserveLiveAssistantPlaybackFinal`(session_id, channel_id, interaction_id, response_id, item_id, content_index, authoritative_assistant_chars, authoritative_text_digest, pending_terminal_observation, pending_reported_prefix_chars, pending_reported_prefix_digest, reported_prefix_matches_authoritative)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackTerminalResolved`
- To: `Ready`

### `ObserveLiveAssistantPlaybackTerminalJoinsComplete`
- From: `Ready`
- On: `ObserveLiveAssistantPlaybackTerminal`(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackTerminalResolved`
- To: `Ready`

### `ObserveLiveAssistantPlaybackTerminalJoinsPrefix`
- From: `Ready`
- On: `ObserveLiveAssistantPlaybackTerminal`(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackTerminalResolved`
- To: `Ready`

### `ObserveLiveAssistantPlaybackUnmeasured`
- From: `Ready`
- On: `ObserveLiveAssistantPlaybackTerminal`(session_id, channel_id, interaction_id, response_id, item_id, content_index, observation, reported_prefix_chars, reported_prefix_digest, authoritative_assistant_chars, authoritative_text_digest, authoritative_assistant_final, reported_prefix_matches_authoritative)
- Guards:
  - ``
- Emits: `LiveAssistantPlaybackTerminalResolved`
- To: `Ready`

### `ClassifyLiveContextCommittedRow`
- From: `Ready`
- On: `ClassifyLiveContextCommittedRow`(session_id, canonical_row_sequence, row_kind, provenance, content_digest, store_commit_authority)
- Guards:
  - ``
- Emits: `LiveContextCommittedRowClassified`
- To: `Ready`

### `AuthorizeSessionMetadataPersist`
- From: `Ready`
- On: `AuthorizeSessionMetadataPersist`(schema_version, model_present)
- Guards:
  - ``
- Emits: `SessionMetadataPersistAuthorized`
- To: `Ready`

### `AuthorizeSessionBuildStatePersist`
- From: `Ready`
- On: `AuthorizeSessionBuildStatePersist`(mob_tool_authority_context_present, mob_tool_authority_context_generated)
- Guards:
  - ``
- Emits: `SessionBuildStatePersistAuthorized`
- To: `Ready`

### `RestoreSessionBuildState`
- From: `Ready`
- On: `RestoreSessionBuildState`()
- Emits: `SessionBuildStateRestoreAuthorized`
- To: `Ready`

### `ResolvePendingContinuationWithBoundary`
- From: `Ready`
- On: `ResolvePendingContinuation`(session_tail, staged_tool_result_count)
- Guards:
  - ``
- Emits: `PendingContinuationResolved`
- To: `Ready`

### `ResolvePendingContinuationWithoutBoundary`
- From: `Ready`
- On: `ResolvePendingContinuation`(session_tail, staged_tool_result_count)
- Guards:
  - ``
- Emits: `PendingContinuationResolved`, `PendingContinuationPublicTerminalResolved`
- To: `Ready`

### `AuthorizeSessionResumeOverridesRejectProviderRequiresModel`
- From: `Ready`
- On: `AuthorizeSessionResumeOverrides`(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
- Guards:
  - ``
- Emits: `SessionResumeOverridesRejected`
- To: `Ready`

### `AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn`
- From: `Ready`
- On: `AuthorizeSessionResumeOverrides`(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
- Guards:
  - ``
- Emits: `SessionResumeOverridesRejected`
- To: `Ready`

### `AuthorizeSessionResumeOverridesAcceptRecomputeProvider`
- From: `Ready`
- On: `AuthorizeSessionResumeOverrides`(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
- Guards:
  - ``
- Emits: `SessionResumeOverridesAuthorized`
- To: `Ready`

### `AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride`
- From: `Ready`
- On: `AuthorizeSessionResumeOverrides`(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
- Guards:
  - ``
- Emits: `SessionResumeOverridesAuthorized`
- To: `Ready`

### `AuthorizeSessionResumeOverridesAcceptUseOverride`
- From: `Ready`
- On: `AuthorizeSessionResumeOverrides`(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
- Guards:
  - ``
- Emits: `SessionResumeOverridesAuthorized`
- To: `Ready`

### `AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride`
- From: `Ready`
- On: `AuthorizeSessionResumeOverrides`(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
- Guards:
  - ``
- Emits: `SessionResumeOverridesAuthorized`
- To: `Ready`

### `AuthorizeSessionResumeOverridesAcceptRetainStored`
- From: `Ready`
- On: `AuthorizeSessionResumeOverrides`(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
- Guards:
  - ``
- Emits: `SessionResumeOverridesAuthorized`
- To: `Ready`

### `AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride`
- From: `Ready`
- On: `AuthorizeSessionResumeOverrides`(provider_override_present, model_override_present, self_hosted_server_override_present, has_build_only_overrides, first_turn_phase)
- Guards:
  - ``
- Emits: `SessionResumeOverridesAuthorized`
- To: `Ready`

### `ClassifyLiveSessionAuthorityLive`
- From: `Ready`
- On: `ClassifyLiveSessionAuthority`(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)
- Guards:
  - ``
- Emits: `LiveSessionAuthorityClassified`
- To: `Ready`

### `ClassifyLiveSessionAuthorityDurableArchived`
- From: `Ready`
- On: `ClassifyLiveSessionAuthority`(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)
- Guards:
  - ``
- Emits: `LiveSessionAuthorityClassified`
- To: `Ready`

### `ClassifyLiveSessionAuthorityDurableUncommitted`
- From: `Ready`
- On: `ClassifyLiveSessionAuthority`(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)
- Guards:
  - ``
- Emits: `LiveSessionAuthorityClassified`
- To: `Ready`

### `ClassifyLiveSessionAuthorityDurableRevision`
- From: `Ready`
- On: `ClassifyLiveSessionAuthority`(stored_transcript_diverged, live_has_uncommitted_transcript, stored_is_archived)
- Guards:
  - ``
- Emits: `LiveSessionAuthorityClassified`
- To: `Ready`

### `RecoverSessionFromStoreAuthorized`
- From: `Ready`
- On: `RecoverSessionFromStore`(session_id, has_metadata, has_build_state, runtime_projection_quarantined)
- Guards:
  - ``
- Emits: `SessionStoreRecoverySourceResolved`
- To: `Ready`

### `RecoverSessionFromStoreUnrecoverable`
- From: `Ready`
- On: `RecoverSessionFromStore`(session_id, has_metadata, has_build_state, runtime_projection_quarantined)
- Guards:
  - ``
- Emits: `SessionStoreRecoverySourceResolved`
- To: `Ready`

### `ClassifyDurableTailCompleted`
- From: `Ready`
- On: `ClassifyDurableTail`(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)
- Guards:
  - ``
- Emits: `DurableTailClassified`
- To: `Ready`

### `ClassifyDurableTailRepairable`
- From: `Ready`
- On: `ClassifyDurableTail`(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)
- Guards:
  - ``
- Emits: `DurableTailClassified`
- To: `Ready`

### `ClassifyDurableTailContinuable`
- From: `Ready`
- On: `ClassifyDurableTail`(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)
- Guards:
  - ``
- Emits: `DurableTailClassified`
- To: `Ready`

### `ClassifyDurableTailAmbiguous`
- From: `Ready`
- On: `ClassifyDurableTail`(session_id, candidate_id, relation, run_id_cardinality, terminal_stop_reason, dangling_tool_use_count, orphan_tool_result_count, messages_after_terminal, run_cursor, cursor_inputs_open)
- Guards:
  - ``
- Emits: `DurableTailClassified`
- To: `Ready`

### `ResolveRuntimeCheckpointProjectionActive`
- From: `Ready`
- On: `ResolveRuntimeCheckpointProjection`(session_id)
- Guards:
  - ``
- Emits: `RuntimeCheckpointProjectionResolved`
- To: `Ready`

### `ResolveRuntimeCheckpointProjectionArchived`
- From: `Ready`
- On: `ResolveRuntimeCheckpointProjection`(session_id)
- Guards:
  - ``
- Emits: `RuntimeCheckpointProjectionResolved`
- To: `Ready`

### `ResolveSessionDocumentLifecycleMergeArchivedAbsorbing`
- From: `Ready`
- On: `ResolveSessionDocumentLifecycleMerge`(session_id, authority_archived, candidate_archived)
- Guards:
  - ``
- Emits: `SessionDocumentLifecycleMergeResolved`
- To: `Ready`

### `ResolveSessionDocumentLifecycleMergeAuthority`
- From: `Ready`
- On: `ResolveSessionDocumentLifecycleMerge`(session_id, authority_archived, candidate_archived)
- Guards:
  - ``
- Emits: `SessionDocumentLifecycleMergeResolved`
- To: `Ready`

### `ApplyPendingToolResults`
- From: `Ready`
- On: `ApplyPendingToolResults`(session_id, result_count)
- Emits: `SessionToolResultsApplied`
- To: `Ready`

### `TranscriptEditFork`
- From: `Ready`
- On: `TranscriptEdit`(session_id, fork_or_rewrite_directive)
- Guards:
  - ``
- Emits: `TranscriptRewriteCommitted`
- To: `Ready`

### `TranscriptEditRewrite`
- From: `Ready`
- On: `TranscriptEdit`(session_id, fork_or_rewrite_directive)
- Guards:
  - ``
- Emits: `TranscriptRewriteCommitted`
- To: `Ready`

### `RecoverSessionLifecycleTerminal`
- From: `Ready`
- On: `RecoverSessionLifecycleTerminal`(session_id, terminal)
- Guards:
  - ``
- Emits: `SessionLifecycleTerminalRecovered`
- To: `Ready`

### `ReviveArchivedSessionDocument`
- From: `Ready`
- On: `ReviveArchivedSessionDocument`(session_id)
- Guards:
  - ``
- Emits: `SessionRevivalResolved`
- To: `Ready`

### `ArchiveSessionDocumentActive`
- From: `Ready`
- On: `ArchiveSessionDocument`(session_id, runtime_backed, durable_document_present, runtime_observation)
- Guards:
  - ``
- Emits: `SessionArchiveResolved`
- To: `Ready`

### `ArchiveSessionDocumentAlreadyArchived`
- From: `Ready`
- On: `ArchiveSessionDocument`(session_id, runtime_backed, durable_document_present, runtime_observation)
- Guards:
  - ``
  - `runtime_quiescent`
- Emits: `SessionArchiveResolved`
- To: `Ready`

### `ArchiveSessionDocumentCompleteRetire`
- From: `Ready`
- On: `ArchiveSessionDocument`(session_id, runtime_backed, durable_document_present, runtime_observation)
- Guards:
  - ``
  - `runtime_residue`
- Emits: `SessionArchiveResolved`
- To: `Ready`

### `RecoverSessionInstructionState`
- From: `Ready`
- On: `RecoverSessionInstructionState`(session_id, owner, owner_mob, target_generation, entry_sequence)
- Guards:
  - ``
- Emits: `SessionInstructionStateRecovered`
- To: `Ready`

### `RecoverSessionInstructionTarget`
- From: `Ready`
- On: `RecoverSessionInstructionTarget`(session_id, revision, effect, digest, bytes)
- Guards:
  - ``
- Emits: `SessionInstructionStateRecovered`
- To: `Ready`

### `RecoverSessionInstructionEffective`
- From: `Ready`
- On: `RecoverSessionInstructionEffective`(session_id, revision, effect, digest, bytes, generation, last_entry_sequence)
- Guards:
  - ``
- Emits: `SessionInstructionStateRecovered`
- To: `Ready`

### `RecordInstructionTargetAdvance`
- From: `Ready`
- On: `RecordInstructionTarget`(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
- Guards:
  - ``
  - `within_budget`
  - `owning_mob`
- Emits: `InstructionTargetRecorded`
- To: `Ready`

### `RecordInstructionTargetActiveBudgetExceeded`
- From: `Ready`
- On: `RecordInstructionTarget`(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
- Guards:
  - ``
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `RecordInstructionTargetSlotLimitExceeded`
- From: `Ready`
- On: `RecordInstructionTarget`(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
- Guards:
  - ``
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `RecordInstructionTargetAlreadyRecorded`
- From: `Ready`
- On: `RecordInstructionTarget`(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
- Guards:
  - ``
- Emits: `InstructionTargetRecorded`
- To: `Ready`

### `RecordInstructionTargetOwnedBySession`
- From: `Ready`
- On: `RecordInstructionTarget`(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
- Guards:
  - ``
  - `not_a_member_session`
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `RecordInstructionTargetAdopt`
- From: `Ready`
- On: `RecordInstructionTarget`(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
- Guards:
  - ``
  - `within_budget`
  - `member_session`
- Emits: `InstructionTargetRecorded`
- To: `Ready`

### `RecordInstructionTargetAdoptActiveBudgetExceeded`
- From: `Ready`
- On: `RecordInstructionTarget`(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
- Guards:
  - ``
  - `member_session`
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `RecordInstructionTargetAdoptSlotLimitExceeded`
- From: `Ready`
- On: `RecordInstructionTarget`(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
- Guards:
  - ``
  - `member_session`
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `RecordInstructionTargetOwnedByOtherMob`
- From: `Ready`
- On: `RecordInstructionTarget`(session_id, mob_id, generation, revision, effect, digest, bytes, member_bound)
- Guards:
  - ``
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `SetSessionInstructionNew`
- From: `Ready`
- On: `SetSessionInstruction`(session_id, slot, revision, effect, digest, body_bytes, member_bound)
- Guards:
  - ``
  - `within_budget`
  - `not_a_member_session`
- Emits: `InstructionTargetRecorded`
- To: `Ready`

### `SetSessionInstructionAdvance`
- From: `Ready`
- On: `SetSessionInstruction`(session_id, slot, revision, effect, digest, body_bytes, member_bound)
- Guards:
  - ``
  - `within_budget`
  - `higher_revision`
  - `not_a_member_session`
- Emits: `InstructionTargetRecorded`
- To: `Ready`

### `SetSessionInstructionActiveBudgetExceeded`
- From: `Ready`
- On: `SetSessionInstruction`(session_id, slot, revision, effect, digest, body_bytes, member_bound)
- Guards:
  - ``
  - `not_a_member_session`
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `SetSessionInstructionDuplicate`
- From: `Ready`
- On: `SetSessionInstruction`(session_id, slot, revision, effect, digest, body_bytes, member_bound)
- Guards:
  - ``
  - `not_a_member_session`
- Emits: `InstructionTargetRecorded`
- To: `Ready`

### `SetSessionInstructionConflict`
- From: `Ready`
- On: `SetSessionInstruction`(session_id, slot, revision, effect, digest, body_bytes, member_bound)
- Guards:
  - ``
  - `not_a_member_session`
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `SetSessionInstructionStale`
- From: `Ready`
- On: `SetSessionInstruction`(session_id, slot, revision, effect, digest, body_bytes, member_bound)
- Guards:
  - ``
  - `not_a_member_session`
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `SetSessionInstructionOwnedByMob`
- From: `Ready`
- On: `SetSessionInstruction`(session_id, slot, revision, effect, digest, body_bytes, member_bound)
- Guards:
  - ``
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `SetSessionInstructionMemberSession`
- From: `Ready`
- On: `SetSessionInstruction`(session_id, slot, revision, effect, digest, body_bytes, member_bound)
- Guards:
  - ``
  - `member_session`
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `SetSessionInstructionSlotLimitExceeded`
- From: `Ready`
- On: `SetSessionInstruction`(session_id, slot, revision, effect, digest, body_bytes, member_bound)
- Guards:
  - ``
  - `not_a_member_session`
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `SetSessionInstructionUnknownSlot`
- From: `Ready`
- On: `SetSessionInstruction`(session_id, slot, revision, effect, digest, body_bytes, member_bound)
- Guards:
  - ``
  - `not_a_member_session`
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `RebindInstructionOwner`
- From: `Ready`
- On: `RebindInstructionOwner`(session_id, owner, mob_id, member_bound)
- Guards:
  - ``
  - `session_owned`
- Emits: `InstructionOwnerRebound`
- To: `Ready`

### `RebindInstructionOwnerUnowned`
- From: `Ready`
- On: `RebindInstructionOwner`(session_id, owner, mob_id, member_bound)
- Guards:
  - ``
  - `unowned`
- Emits: `InstructionOwnerRebound`
- To: `Ready`

### `RebindInstructionOwnerMemberSession`
- From: `Ready`
- On: `RebindInstructionOwner`(session_id, owner, mob_id, member_bound)
- Guards:
  - ``
  - `member_session`
  - `unowned`
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `ReleaseInstructionTarget`
- From: `Ready`
- On: `ReleaseInstructionTarget`(session_id, mob_id)
- Guards:
  - ``
- Emits: `InstructionTargetReleased`
- To: `Ready`

### `ReleaseInstructionTargetAlreadyUnowned`
- From: `Ready`
- On: `ReleaseInstructionTarget`(session_id, mob_id)
- Guards:
  - ``
- Emits: `InstructionTargetReleased`
- To: `Ready`

### `ReleaseInstructionTargetOwnedByOtherMob`
- From: `Ready`
- On: `ReleaseInstructionTarget`(session_id, mob_id)
- Guards:
  - ``
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `ReleaseInstructionTargetOwnedBySession`
- From: `Ready`
- On: `ReleaseInstructionTarget`(session_id, mob_id)
- Guards:
  - ``
- Emits: `InstructionTargetRefused`
- To: `Ready`

### `ResolveRunStartInstructionsApply`
- From: `Ready`
- On: `ResolveRunStartInstructions`(session_id, run_start, lowering)
- Guards:
  - ``
  - `fresh_run`
  - `lowers`
- Emits: `InstructionEntryAuthorized`
- To: `Ready`

### `ResolveRunStartInstructionsNoChange`
- From: `Ready`
- On: `ResolveRunStartInstructions`(session_id, run_start, lowering)
- Guards:
  - ``
- Emits: `InstructionEntryNotNeeded`
- To: `Ready`

### `ResolveRunStartInstructionsDeferredUnavailable`
- From: `Ready`
- On: `ResolveRunStartInstructions`(session_id, run_start, lowering)
- Guards:
  - ``
- Emits: `InstructionApplicationDeferred`
- To: `Ready`

### `AuthorizeInstructionFoldAtRunStart`
- From: `Ready`
- On: `AuthorizeInstructionFold`(session_id, at_run_start, lowering)
- Guards:
  - ``
  - `at_run_start`
  - `lowering_available`
- Emits: `InstructionFoldAuthorized`
- To: `Ready`

### `AuthorizeInstructionFoldEffective`
- From: `Ready`
- On: `AuthorizeInstructionFold`(session_id, at_run_start, lowering)
- Guards:
  - ``
- Emits: `InstructionFoldAuthorized`
- To: `Ready`

### `RecoverSessionActivationBodies`
- From: `Ready`
- On: `RecoverSessionActivationBodies`(session_id, rows, retired, head_origin)
- Guards:
  - ``
- Emits: `SessionInstructionStateRecovered`
- To: `Ready`

### `AuthorizeActivationBodyRetirement`
- From: `Ready`
- On: `AuthorizeActivationBodyRetirement`(session_id)
- Guards:
  - ``
- Emits: `ActivationBodyRetirementAuthorized`
- To: `Ready`

### `RecoverSessionGuidance`
- From: `Ready`
- On: `RecoverSessionGuidance`(session_id, records, version, digest, rendering, status)
- Guards:
  - ``
- Emits: `SessionGuidanceRecovered`
- To: `Ready`

### `ObserveGuidanceAtBuildBorn`
- From: `Ready`
- On: `ObserveGuidanceAtBuild`(session_id, guidance, version, digest, applicable, born_with, road, creates)
- Guards:
  - ``
- Emits: `GuidanceGiven`
- To: `Ready`

### `ObserveGuidanceAtBuildHeld`
- From: `Ready`
- On: `ObserveGuidanceAtBuild`(session_id, guidance, version, digest, applicable, born_with, road, creates)
- Guards:
  - ``
- Emits: `GuidanceKept`
- To: `Ready`

### `ObserveGuidanceAtBuildOwedAfterFold`
- From: `Ready`
- On: `ObserveGuidanceAtBuild`(session_id, guidance, version, digest, applicable, born_with, road, creates)
- Guards:
  - ``
- Emits: `GuidanceDeferred`
- To: `Ready`

### `ObserveGuidanceAtBuildOwed`
- From: `Ready`
- On: `ObserveGuidanceAtBuild`(session_id, guidance, version, digest, applicable, born_with, road, creates)
- Guards:
  - ``
- Emits: `GuidanceDeferred`
- To: `Ready`

### `ObserveGuidanceAtBuildGovernedHost`
- From: `Ready`
- On: `ObserveGuidanceAtBuild`(session_id, guidance, version, digest, applicable, born_with, road, creates)
- Guards:
  - ``
- Emits: `GuidanceUnavailable`
- To: `Ready`

### `ObserveGuidanceAtBuildSkillsUnavailable`
- From: `Ready`
- On: `ObserveGuidanceAtBuild`(session_id, guidance, version, digest, applicable, born_with, road, creates)
- Guards:
  - ``
- Emits: `GuidanceUnavailable`
- To: `Ready`

### `ObserveGuidanceAtBuildNotApplicable`
- From: `Ready`
- On: `ObserveGuidanceAtBuild`(session_id, guidance, version, digest, applicable, born_with, road, creates)
- Guards:
  - ``
- Emits: `GuidanceNotApplicable`
- To: `Ready`

### `ObserveGuidanceAtBuildNothingDue`
- From: `Ready`
- On: `ObserveGuidanceAtBuild`(session_id, guidance, version, digest, applicable, born_with, road, creates)
- Guards:
  - ``
- Emits: `GuidanceNotNeeded`
- To: `Ready`

### `GiveGuidanceAtRunStart`
- From: `Ready`
- On: `GiveGuidanceAtRunStart`(session_id, guidance, run_start, rendering, road)
- Guards:
  - ``
  - `fresh_run`
  - `resolved`
- Emits: `GuidanceGiven`
- To: `Ready`

### `GiveGuidanceAtRunStartUnresolved`
- From: `Ready`
- On: `GiveGuidanceAtRunStart`(session_id, guidance, run_start, rendering, road)
- Guards:
  - ``
- Emits: `GuidanceUnavailable`
- To: `Ready`

### `GiveGuidanceAtRunStartNothingDue`
- From: `Ready`
- On: `GiveGuidanceAtRunStart`(session_id, guidance, run_start, rendering, road)
- Guards:
  - ``
- Emits: `GuidanceNotNeeded`
- To: `Ready`

### `FoldGuidance`
- From: `Ready`
- On: `FoldGuidance`(session_id, guidance)
- Guards:
  - ``
- Emits: `GuidanceDeferred`
- To: `Ready`

### `FoldGuidanceNothingFolded`
- From: `Ready`
- On: `FoldGuidance`(session_id, guidance)
- Guards:
  - ``
- Emits: `GuidanceNotNeeded`
- To: `Ready`

### `CarryGuidanceAtForkOwed`
- From: `Ready`
- On: `CarryGuidanceAtFork`(session_id, guidance, carried)
- Guards:
  - ``
- Emits: `GuidanceDeferred`
- To: `Ready`

### `CarryGuidanceAtForkKept`
- From: `Ready`
- On: `CarryGuidanceAtFork`(session_id, guidance, carried)
- Guards:
  - ``
- Emits: `GuidanceKept`
- To: `Ready`

### `ReplaceGuidancePromptOwed`
- From: `Ready`
- On: `ReplaceGuidancePrompt`(session_id, guidance, birth_prompt)
- Guards:
  - ``
- Emits: `GuidanceDeferred`
- To: `Ready`

### `ReplaceGuidancePromptKept`
- From: `Ready`
- On: `ReplaceGuidancePrompt`(session_id, guidance, birth_prompt)
- Guards:
  - ``
- Emits: `GuidanceKept`
- To: `Ready`

### `ObserveGuidanceAtBuildOwedAtFirstRun`
- From: `Ready`
- On: `ObserveGuidanceAtBuild`(session_id, guidance, version, digest, applicable, born_with, road, creates)
- Guards:
  - ``
- Emits: `GuidanceDeferred`
- To: `Ready`

### `CloseGuidanceAtRunStartGovernedHost`
- From: `Ready`
- On: `CloseGuidanceAtRunStart`(session_id, guidance, run_start, road)
- Guards:
  - ``
- Emits: `GuidanceUnavailable`
- To: `Ready`

### `CloseGuidanceAtRunStartSkillsUnavailable`
- From: `Ready`
- On: `CloseGuidanceAtRunStart`(session_id, guidance, run_start, road)
- Guards:
  - ``
- Emits: `GuidanceUnavailable`
- To: `Ready`

### `CloseGuidanceAtRunStartNothingClosed`
- From: `Ready`
- On: `CloseGuidanceAtRunStart`(session_id, guidance, run_start, road)
- Guards:
  - ``
- Emits: `GuidanceKept`
- To: `Ready`

## Coverage
### Code Anchors
- `session_document_authority` (machine `SessionDocumentMachine`): `crates/meerkat-core/src/generated/session_document.rs` — generated SessionDocumentMachine owner for MarkSessionInitialTurnPendingInactiveOrPending, MarkSessionInitialTurnPendingConsumed, StartSessionInitialTurnPending, StartSessionInitialTurnInactive, StartSessionInitialTurnConsumed, ResolveSessionFirstTurnOverridesAllowed, ResolveSessionFirstTurnOverridesDenied, StageSessionInitialPromptStore, StageSessionInitialPromptClear, StageSessionToolResults, ConsumeSessionDeferredInputsPending, ConsumeSessionDeferredInputsInactive, ConsumeSessionDeferredInputsConsumed, RestoreSessionConsumedInputs, RestoreSessionConsumedInputsNoPhaseRollback, RecoverSessionFirstTurnPhase, ResolveRealtimeItemObservedDiscardedAssistant, ResolveRealtimeItemObservedPresent, ResolveRealtimeItemSkipped, ResolveRealtimeUserTranscriptFinalEmpty, ResolveRealtimeUserTranscriptFinalStore, ResolveRealtimeUserTranscriptFinalReplayOrConflict, ResolveRealtimeAssistantDeltaInvalidOrDuplicate, ResolveRealtimeAssistantDeltaDiscarded, ResolveRealtimeAssistantDeltaLaneConflict, ResolveRealtimeAssistantDeltaAccepted, ResolveRealtimeAssistantReplacementInvalid, ResolveRealtimeAssistantReplacementDiscarded, ResolveRealtimeAssistantReplacementLocked, ResolveRealtimeAssistantReplacementLaneConflict, ResolveRealtimeAssistantReplacementAccepted, ResolveRealtimeAssistantTurnCompletedInvalid, ResolveRealtimeAssistantTurnCompletedDiscard, ResolveRealtimeAssistantTurnCompletedToolUse, ResolveRealtimeAssistantTurnCompletedRecord, ResolveRealtimeAssistantTurnInterruptedInvalid, ResolveRealtimeAssistantTurnInterruptedValid, ResolveRealtimeMaterializeAlreadyDone, ResolveRealtimeMaterializeWaitForPredecessor, ResolveRealtimeMaterializeSkipped, ResolveRealtimeMaterializeWaitForReadyText, ResolveRealtimeMaterializeUser, ResolveRealtimeMaterializeAssistant, ResolveRealtimeMaterializeAssistantMissingCompletion, AuthorizeRestoreRealtimeTranscriptState, SessionFirstTurnPhaseResolved, SessionFirstTurnOverridesResolved, SessionInitialPromptStageResolved, SessionToolResultsStageResolved, SessionConsumedInputsRestoreResolved, SessionFirstTurnPhaseRecovered, RealtimeTranscriptEventResolved, RealtimeMaterializeCandidateResolved, RealtimeTranscriptSnapshotRestoreAuthorized, AuthorizeSessionMetadataPersist, AuthorizeSessionBuildStatePersist, RestoreSessionBuildState, SessionMetadataPersistAuthorized, SessionBuildStatePersistAuthorized, and SessionBuildStateRestoreAuthorized

### Scenarios
- `session_first_turn_pending_consume` — MarkSessionInitialTurnPendingInactiveOrPending, MarkSessionInitialTurnPendingConsumed, StartSessionInitialTurnPending, StartSessionInitialTurnInactive, StartSessionInitialTurnConsumed, ConsumeSessionDeferredInputsPending, ConsumeSessionDeferredInputsInactive, and ConsumeSessionDeferredInputsConsumed own the per-session first-turn phase registry and emit SessionFirstTurnPhaseResolved without handwritten phase mutation
- `session_initial_inputs_stage` — StageSessionInitialPromptStore, StageSessionInitialPromptClear, StageSessionToolResults, ResolveSessionFirstTurnOverridesAllowed, and ResolveSessionFirstTurnOverridesDenied resolve initial-prompt and tool-results staging plus build-override legality from the machine-owned phase map under SessionInitialPromptStageResolved, SessionToolResultsStageResolved, and SessionFirstTurnOverridesResolved
- `session_first_turn_restore_recover` — RestoreSessionConsumedInputs, RestoreSessionConsumedInputsNoPhaseRollback, and RecoverSessionFirstTurnPhase rehydrate the per-session phase and presence/count registry from consumed-input rollback and durable snapshots under SessionConsumedInputsRestoreResolved and SessionFirstTurnPhaseRecovered
- `session_realtime_transcript_event_resolve` — ResolveRealtimeItemObservedDiscardedAssistant, ResolveRealtimeItemObservedPresent, ResolveRealtimeItemSkipped, ResolveRealtimeUserTranscriptFinalEmpty, ResolveRealtimeUserTranscriptFinalStore, ResolveRealtimeUserTranscriptFinalReplayOrConflict, ResolveRealtimeAssistantDeltaInvalidOrDuplicate, ResolveRealtimeAssistantDeltaDiscarded, ResolveRealtimeAssistantDeltaLaneConflict, ResolveRealtimeAssistantDeltaAccepted, ResolveRealtimeAssistantReplacementInvalid, ResolveRealtimeAssistantReplacementDiscarded, ResolveRealtimeAssistantReplacementLocked, ResolveRealtimeAssistantReplacementLaneConflict, ResolveRealtimeAssistantReplacementAccepted, ResolveRealtimeAssistantTurnCompletedInvalid, ResolveRealtimeAssistantTurnCompletedDiscard, ResolveRealtimeAssistantTurnCompletedToolUse, ResolveRealtimeAssistantTurnInterruptedInvalid, and ResolveRealtimeAssistantTurnInterruptedValid resolve the realtime-transcript action vector from typed raw observations (set membership, segment concat emptiness, lane, completion) under RealtimeTranscriptEventResolved without the shell deciding; the shell mirrors the emitted action vector onto its bulky SessionRealtimeTranscriptState
- `session_realtime_transcript_materialize_and_restore` — ResolveRealtimeAssistantTurnCompletedRecord, ResolveRealtimeMaterializeAlreadyDone, ResolveRealtimeMaterializeWaitForPredecessor, ResolveRealtimeMaterializeSkipped, ResolveRealtimeMaterializeWaitForReadyText, ResolveRealtimeMaterializeUser, ResolveRealtimeMaterializeAssistant, ResolveRealtimeMaterializeAssistantMissingCompletion, and AuthorizeRestoreRealtimeTranscriptState resolve the per-item materialize verdict and durable snapshot-restore legality under RealtimeMaterializeCandidateResolved and RealtimeTranscriptSnapshotRestoreAuthorized; the shell performs only the topological ordering and message assembly
- `session_durable_config_authorize_restore` — AuthorizeSessionMetadataPersist, AuthorizeSessionBuildStatePersist, and RestoreSessionBuildState decide durable-config persist/restore admission from typed presence/count/kind observations the meerkat-core shell extracts from SessionMetadata and SessionBuildState under SessionMetadataPersistAuthorized, SessionBuildStatePersistAuthorized, and SessionBuildStateRestoreAuthorized; a rejected request matches no transition and surfaces as Err, and the shell mirrors the verdict and passes the original typed value through unchanged
- `session_operator_instruction_region` — RecoverSessionInstructionState, RecoverSessionInstructionTarget and RecoverSessionInstructionEffective recover the per-session owner and the mob it names, the target generation and the entry sequence, then the recorded target and the slots in effect per slot (revision, effect, digest, body bytes) with the generation they realize and the later entry-sequence high-water, and refuse a torn projection; RecordInstructionTargetAdvance, RecordInstructionTargetActiveBudgetExceeded, RecordInstructionTargetSlotLimitExceeded, RecordInstructionTargetAlreadyRecorded, RecordInstructionTargetOwnedBySession and RecordInstructionTargetOwnedByOtherMob record a mob snapshot by generation alone for the mob that owns the target, within the slot limit and the active budget, and refuse one over either; RecordInstructionTargetAdopt, RecordInstructionTargetAdoptActiveBudgetExceeded and RecordInstructionTargetAdoptSlotLimitExceeded take over, in one step, the session-owned target of a mob member's session (its host wrote it before the mob seated the session: an attach) within the same limits, and a session-owned target of a session no mob seated refuses the record; SetSessionInstructionNew, SetSessionInstructionAdvance, SetSessionInstructionActiveBudgetExceeded, SetSessionInstructionDuplicate, SetSessionInstructionStale, SetSessionInstructionConflict, SetSessionInstructionOwnedByMob, SetSessionInstructionSlotLimitExceeded and SetSessionInstructionUnknownSlot decide a session-owned write per slot from the recorded slot, and SetSessionInstructionMemberSession refuses every write of its own host on a mob member's session, from the session's binding fact; RebindInstructionOwner attaches a mob to a session-owned target from the slots in effect and RebindInstructionOwnerUnowned starts a new owner of an unowned target from that empty target, each checking ownership in a guard of its own, RebindInstructionOwnerMemberSession refuses a mob member's session to its own host, and no rebind takes a mob-owned target; ReleaseInstructionTarget, ReleaseInstructionTargetAlreadyUnowned, ReleaseInstructionTargetOwnedByOtherMob and ReleaseInstructionTargetOwnedBySession let only the owning mob release its target, which empties it so that the next fresh run start revokes what the mob had in effect, and the release verdict says whether the mob owned it; ResolveRunStartInstructionsApply, ResolveRunStartInstructionsNoChange and ResolveRunStartInstructionsDeferredUnavailable decide at a run start, from the machine's own target and slots in effect, whether one coalesced entry applies the pending changes, which puts the target's Active slots in effect, on every lowering that carries an entry; AuthorizeInstructionFoldAtRunStart and AuthorizeInstructionFoldEffective decide the set a compaction fold renders. The shell persists the machine's state and decides nothing
- `session_activation_body_retirement_region` — RecoverSessionActivationBodies recovers, per instruction activation key, how many activation rows the session's transcript holds, how many of them (oldest first) carry a retired body and whether the newest row is the session's own, and refuses a torn projection (maps naming different keys, a key without rows, more retired rows than rows, a retired own newest row); AuthorizeActivationBodyRetirement decides, under ActivationBodyRetirementAuthorized, that a compaction retires every row a later row of its key follows, never lowers a recovered count and never retires an own newest row. The shell maps the retired count of each key onto that key's oldest rows and decides nothing
- `session_product_guidance_region` — RecoverSessionGuidance recovers, per guidance, the version and digest of the text a session's status speaks of and that status, and refuses a torn projection (maps naming different guidance, a version of zero, an empty digest); ObserveGuidanceAtBuild decides from what a build observed where the session stands: given at birth when the build creates the session with the text in its first prompt, owed at the session's first fresh run start on every road when the build creates it without the text in its first prompt, kept when the session was given the text at this digest, deferred to the next fresh run start on an open road, unavailable with the road's reason on a governed runtime or without a skill engine for a session that existed before, and not applicable when the build's tools include no tool the guidance is for; CloseGuidanceAtRunStart, asked before a run's input is resolved, closes a text that is due to a session which existed before when the road of the run's build is not open, as a build on that road does; GiveGuidanceAtRunStart gives a text only at a fresh run start whose input carries it and on whose road it is due (the first run of a session created under the guidance on every road, any other on an open road), records an unresolved text as unavailable, and gives nothing on a resumed run; FoldGuidance returns a text given at a run start to deferred; CarryGuidanceAtFork decides a fork's copied record from whether the fork's rows hold what gave the text: held, it stands as given and is not given again, and dropped by the fork's selection, it is owed once at the fork's first fresh run start; ReplaceGuidancePrompt returns a text given at birth to deferred when a host replaces the prompt the session was born with, and changes nothing for a text given at a run start or for another prompt. The shell states facts (what a build observed, the kind of run start it is at and the road of its build, whether the text resolved, whether a fork's rows hold what gave the text, which prompt a host replaced), resolves and renders the text, and takes every verdict from the machine
