# MobMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `2`
- Rust owner: `self` / `catalog::dsl::mob_machine`

## State
- Phase enum: `Running | Stopped | Completed | Destroyed`
- `member_run_starts_held`: `Bool`
- `definition_epoch`: `u64`
- `destroy_admitted`: `Bool`
- `live_runtime_ids`: `Set<AgentRuntimeId>`
- `externally_addressable_runtime_ids`: `Set<AgentRuntimeId>`
- `runtime_fence_tokens`: `Map<AgentRuntimeId, FenceToken>`
- `identity_runtime_generations`: `Map<AgentIdentity, Generation>`
- `identity_runtime_fence_tokens`: `Map<AgentIdentity, FenceToken>`
- `identity_generation_highwater`: `Map<AgentIdentity, Generation>`
- `identity_generation_highwater_sealed`: `Bool`
- `identity_life_resets`: `u64`
- `identity_life_ends`: `Map<AgentIdentity, u64>`
- `active_run_count`: `u64`
- `flow_authority_schema_version`: `u64`
- `run_status`: `Map<RunId, FlowRunStatus>`
- `run_ordered_steps`: `Map<RunId, Seq<StepId>>`
- `run_tracked_steps`: `Map<RunId, Set<StepId>>`
- `run_step_status`: `Map<RunId, Map<StepId, Option<StepRunStatus>>>`
- `run_output_recorded`: `Map<RunId, Map<StepId, Bool>>`
- `run_step_condition_results`: `Map<RunId, Map<StepId, Option<Bool>>>`
- `run_step_has_conditions`: `Map<RunId, Map<StepId, Bool>>`
- `run_step_dependencies`: `Map<RunId, Map<StepId, Seq<StepId>>>`
- `run_step_dependency_modes`: `Map<RunId, Map<StepId, DependencyMode>>`
- `run_step_branches`: `Map<RunId, Map<StepId, Option<BranchId>>>`
- `run_step_collection_policies`: `Map<RunId, Map<StepId, CollectionPolicyKind>>`
- `run_step_quorum_thresholds`: `Map<RunId, Map<StepId, u32>>`
- `run_step_target_counts`: `Map<RunId, Map<StepId, u64>>`
- `run_step_target_success_counts`: `Map<RunId, Map<StepId, u64>>`
- `run_step_target_terminal_failure_counts`: `Map<RunId, Map<StepId, u64>>`
- `run_target_retry_counts`: `Map<RunId, Map<String, u64>>`
- `run_failure_count`: `Map<RunId, u64>`
- `run_consecutive_failure_count`: `Map<RunId, u64>`
- `run_escalation_threshold`: `Map<RunId, u64>`
- `run_max_step_retries`: `Map<RunId, u32>`
- `run_ready_frames`: `Map<RunId, Seq<FrameId>>`
- `run_ready_frame_membership`: `Map<RunId, Set<FrameId>>`
- `run_ready_frame_membership_flat`: `Set<FrameId>`
- `run_pending_body_frame_loops`: `Map<RunId, Seq<LoopInstanceId>>`
- `run_pending_body_frame_loop_membership`: `Map<RunId, Set<LoopInstanceId>>`
- `run_pending_body_frame_loop_membership_flat`: `Set<LoopInstanceId>`
- `run_active_node_count`: `Map<RunId, u64>`
- `run_active_frame_count`: `Map<RunId, u64>`
- `run_last_granted_frame`: `Map<RunId, Option<FrameId>>`
- `run_last_granted_loop`: `Map<RunId, Option<LoopInstanceId>>`
- `run_max_active_nodes`: `Map<RunId, u64>`
- `run_max_active_frames`: `Map<RunId, u64>`
- `run_max_frame_depth`: `Map<RunId, u64>`
- `frame_scope`: `Map<FrameId, FrameScope>`
- `frame_phase`: `Map<FrameId, FrameStatus>`
- `frame_run`: `Map<FrameId, RunId>`
- `frame_parent_loop`: `Map<FrameId, Option<LoopInstanceId>>`
- `frame_iteration`: `Map<FrameId, u32>`
- `frame_tracked_nodes`: `Map<FrameId, Set<FlowNodeId>>`
- `frame_ordered_nodes`: `Map<FrameId, Seq<FlowNodeId>>`
- `frame_node_kind`: `Map<FrameId, Map<FlowNodeId, FlowNodeKind>>`
- `frame_node_dependencies`: `Map<FrameId, Map<FlowNodeId, Seq<FlowNodeId>>>`
- `frame_node_dependency_modes`: `Map<FrameId, Map<FlowNodeId, DependencyMode>>`
- `frame_node_step_ids`: `Map<FrameId, Map<FlowNodeId, StepId>>`
- `frame_node_loop_ids`: `Map<FrameId, Map<FlowNodeId, LoopId>>`
- `frame_node_status`: `Map<FrameId, Map<FlowNodeId, NodeRunStatus>>`
- `frame_node_failure_policy`: `Map<FrameId, Map<FlowNodeId, FlowNodeFailurePolicy>>`
- `frame_ready_queue`: `Map<FrameId, Seq<FlowNodeId>>`
- `frame_output_recorded`: `Map<FrameId, Map<FlowNodeId, Bool>>`
- `frame_last_admitted_node`: `Map<FrameId, Option<FlowNodeId>>`
- `frame_node_condition_results`: `Map<FrameId, Map<FlowNodeId, Option<Bool>>>`
- `frame_node_branches`: `Map<FrameId, Map<FlowNodeId, Option<BranchId>>>`
- `loop_phase`: `Map<LoopInstanceId, LoopStatus>`
- `loop_parent_frame`: `Map<LoopInstanceId, FrameId>`
- `loop_parent_node`: `Map<LoopInstanceId, FlowNodeId>`
- `loop_definition`: `Map<LoopInstanceId, LoopId>`
- `loop_depth`: `Map<LoopInstanceId, u32>`
- `loop_stage`: `Map<LoopInstanceId, LoopIterationStage>`
- `loop_current_iteration`: `Map<LoopInstanceId, u64>`
- `loop_last_completed_iteration`: `Map<LoopInstanceId, u64>`
- `loop_max_iterations`: `Map<LoopInstanceId, u64>`
- `loop_active_body_frame`: `Map<LoopInstanceId, Option<FrameId>>`
- `pending_spawn_count`: `u64`
- `pending_spawn_sessions`: `Map<AgentIdentity, SessionId>`
- `coordinator_bound`: `Bool`
- `member_startup_binding_requested`: `Set<AgentRuntimeId>`
- `member_startup_runtime_ready`: `Set<AgentRuntimeId>`
- `member_startup_ready`: `Set<AgentRuntimeId>`
- `member_kickoff_pending`: `Set<AgentIdentity>`
- `member_kickoff_starting`: `Set<AgentIdentity>`
- `member_kickoff_callback_pending`: `Set<AgentIdentity>`
- `member_kickoff_started`: `Set<AgentIdentity>`
- `member_kickoff_failed`: `Set<AgentIdentity>`
- `member_kickoff_cancelled`: `Set<AgentIdentity>`
- `member_kickoff_error`: `Map<AgentIdentity, String>`
- `member_kickoff_objective_ids`: `Map<AgentIdentity, String>`
- `member_kickoff_input_ids`: `Map<AgentIdentity, InputId>`
- `retained_placed_kickoff_obligations`: `Map<AgentIdentity, PlacedKickoffObligation>`
- `member_placed_kickoff_outcome_kinds`: `Map<AgentIdentity, PlacedKickoffOutcomeKind>`
- `member_placed_kickoff_outcome_errors`: `Map<AgentIdentity, String>`
- `member_placed_kickoff_closure_kinds`: `Map<AgentIdentity, PlacedKickoffClosureKind>`
- `pending_placed_kickoff_outcomes`: `Set<PlacedKickoffObligation>`
- `resolved_placed_kickoff_outcomes`: `Set<PlacedKickoffObligation>`
- `objective_owner_ids`: `Map<String, AgentIdentity>`
- `objective_outcomes`: `Map<String, String>`
- `concluded_objective_ids`: `Set<String>`
- `member_restore_failures`: `Map<AgentIdentity, String>`
- `member_restore_failure_codes`: `Map<AgentIdentity, String>`
- `member_custody_unrestored`: `Map<AgentIdentity, MemberCustodyRestoreKind>`
- `member_custody_unrestored_causes`: `Map<AgentIdentity, MemberCustodyCauseKind>`
- `runtime_retire_refusal_codes`: `Map<AgentRuntimeId, String>`
- `runtime_retire_refusal_reasons`: `Map<AgentRuntimeId, String>`
- `runtime_retire_pending_sessions`: `Map<AgentRuntimeId, SessionId>`
- `remote_runtime_retired_ids`: `Set<AgentRuntimeId>`
- `remote_supervisor_revoked_ids`: `Set<AgentRuntimeId>`
- `member_materialization`: `Map<AgentIdentity, MemberMaterializationPhase>`
- `explicit_resume_attempt`: `Option<ResumeAttemptId>`
- `explicit_resume_cancel_requested`: `Bool`
- `explicit_resume_preparation_pending`: `Bool`
- `explicit_resume_member_work`: `Map<AgentIdentity, ResumeMemberBinding>`
- `explicit_resume_readiness_pending`: `Bool`
- `explicit_resume_readiness_settled`: `Bool`
- `explicit_resume_topology_pending`: `Bool`
- `explicit_resume_topology_settled`: `Bool`
- `explicit_resume_cleanup_pending`: `Bool`
- `member_run_open`: `Map<AgentIdentity, Bool>`
- `member_in_flight_work`: `Map<AgentIdentity, u64>`
- `member_progress_tokens`: `Map<AgentIdentity, String>`
- `member_last_observed_at_ms`: `Map<AgentIdentity, u64>`
- `member_last_progress_at_ms`: `Map<AgentIdentity, u64>`
- `member_last_progress_event`: `Map<AgentIdentity, MemberProgressEventKind>`
- `member_health_class`: `Map<AgentIdentity, MemberHealthClass>`
- `spawn_exec_phase`: `Map<AgentIdentity, SpawnExecPhase>`
- `member_state_markers`: `Map<AgentRuntimeId, MobMemberState>`
- `wiring_edges`: `Set<WiringEdge>`
- `pending_respawn_topology`: `Set<AgentIdentity>`
- `abandoned_respawn_topology`: `Map<AgentIdentity, Generation>`
- `external_peer_edges`: `Set<ExternalPeerEdge>`
- `external_peer_edges_by_key`: `Map<ExternalPeerKey, ExternalPeerEdge>`
- `supervisor_authority_peer_id`: `Option<PeerId>`
- `supervisor_authority_signing_key`: `Option<PeerSigningKey>`
- `supervisor_authority_epoch`: `Option<u64>`
- `supervisor_authority_protocol_version`: `Option<SupervisorProtocolVersion>`
- `supervisor_pending_authority_peer_id`: `Option<PeerId>`
- `supervisor_pending_authority_signing_key`: `Option<PeerSigningKey>`
- `supervisor_pending_authority_epoch`: `Option<u64>`
- `supervisor_pending_authority_protocol_version`: `Option<SupervisorProtocolVersion>`
- `supervisor_pending_authority_operation_id`: `Option<String>`
- `supervisor_pending_authority_accepted_peer_ids`: `Set<PeerId>`
- `supervisor_pending_authority_member_target_names`: `Map<PeerId, String>`
- `supervisor_pending_authority_member_target_addresses`: `Map<PeerId, String>`
- `pending_recipient_trust`: `Set<PeerId>`
- `owner_bridge_session_id`: `Option<SessionId>`
- `owner_bridge_destroy_on_archive`: `Bool`
- `implicit_delegation_mob`: `Bool`
- `identity_to_runtime`: `Map<AgentIdentity, AgentRuntimeId>`
- `member_session_bindings`: `Map<AgentIdentity, SessionId>`
- `member_profile_names`: `Map<AgentIdentity, String>`
- `member_runtime_modes`: `Map<AgentIdentity, SpawnPolicyRuntimeMode>`
- `member_peer_ids`: `Map<AgentIdentity, PeerId>`
- `member_peer_endpoints`: `Map<AgentIdentity, MemberPeerEndpoint>`
- `member_prior_peer_endpoints`: `Map<AgentIdentity, Set<MemberPeerEndpoint>>`
- `pending_session_ingress_detach_runtime_ids`: `Set<AgentRuntimeId>`
- `spawn_policy_enabled`: `Bool`
- `spawn_policy_revision`: `u64`
- `spawn_policy_resolution_revision`: `Map<AgentIdentity, u64>`
- `spawn_policy_resolution_profiles`: `Map<AgentIdentity, String>`
- `spawn_policy_resolution_runtime_modes`: `Map<AgentIdentity, Option<SpawnPolicyRuntimeMode>>`
- `spawn_policy_resolution_absent`: `Set<AgentIdentity>`
- `spawn_profile_authority_profile_names`: `Map<AgentIdentity, String>`
- `spawn_profile_authority_models`: `Map<AgentIdentity, String>`
- `spawn_profile_authority_material_digests`: `Map<AgentIdentity, String>`
- `spawn_profile_authority_tool_config_digests`: `Map<AgentIdentity, String>`
- `spawn_profile_authority_skills_digests`: `Map<AgentIdentity, String>`
- `spawn_profile_authority_provider_params_digests`: `Map<AgentIdentity, Option<String>>`
- `spawn_profile_authority_output_schema_digests`: `Map<AgentIdentity, Option<String>>`
- `spawn_profile_authority_external_addressable`: `Map<AgentIdentity, Bool>`
- `topology_epoch`: `u64`
- `work_intent_status`: `Map<WorkIntentId, MobCoordinationWorkIntentStatus>`
- `work_intent_revision`: `Map<WorkIntentId, u64>`
- `work_intent_resources`: `Map<WorkIntentId, Set<CoordinationResourceRef>>`
- `work_intent_owner_present`: `Map<WorkIntentId, Bool>`
- `work_intent_expires_at_ms`: `Map<WorkIntentId, Option<u64>>`
- `resource_claim_status`: `Map<ResourceClaimId, MobCoordinationResourceClaimStatus>`
- `resource_claim_kind`: `Map<ResourceClaimId, MobCoordinationResourceClaimKind>`
- `resource_claim_revision`: `Map<ResourceClaimId, u64>`
- `resource_claim_resources`: `Map<ResourceClaimId, Set<CoordinationResourceRef>>`
- `resource_claim_owner_present`: `Map<ResourceClaimId, Bool>`
- `resource_claim_expires_at_ms`: `Map<ResourceClaimId, Option<u64>>`
- `coordination_event_next_sequence`: `u64`
- `topology_default_policy`: `PolicyDecision`
- `external_member_rebind_capability`: `Map<AgentIdentity, ExternalMemberRebindCapability>`
- `orphan_budget`: `u64`
- `desired_members`: `Set<AgentIdentity>`
- `members_to_spawn`: `Set<AgentIdentity>`
- `members_to_retire`: `Set<AgentIdentity>`
- `adaptive_active_run`: `Option<AdaptiveRunId>`
- `adaptive_run_phase`: `Map<AdaptiveRunId, AdaptiveRunPhase>`
- `adaptive_stop_reason`: `Map<AdaptiveRunId, AdaptiveStopReason>`
- `adaptive_limit_max_depth`: `Map<AdaptiveRunId, u64>`
- `adaptive_limit_max_total_decisions`: `Map<AdaptiveRunId, u64>`
- `adaptive_limit_max_repair_attempts`: `Map<AdaptiveRunId, u64>`
- `adaptive_limit_max_layer_failures`: `Map<AdaptiveRunId, u64>`
- `adaptive_limit_max_attempts_per_layer`: `Map<AdaptiveRunId, u64>`
- `adaptive_limit_max_members_per_layer`: `Map<AdaptiveRunId, u64>`
- `adaptive_limit_max_total_spawned_members`: `Map<AdaptiveRunId, u64>`
- `adaptive_limit_max_active_members`: `Map<AdaptiveRunId, u64>`
- `adaptive_limit_max_retained_layer_mobs`: `Map<AdaptiveRunId, u64>`
- `adaptive_limit_max_aggregate_tokens`: `Map<AdaptiveRunId, u64>`
- `adaptive_limit_max_aggregate_tool_calls`: `Map<AdaptiveRunId, u64>`
- `adaptive_limit_allowed_model_classes`: `Map<AdaptiveRunId, Set<String>>`
- `adaptive_limit_allowed_tool_classes`: `Map<AdaptiveRunId, Set<String>>`
- `adaptive_limit_allowed_skill_identities`: `Map<AdaptiveRunId, Set<String>>`
- `adaptive_limit_allowed_auth_binding_refs`: `Map<AdaptiveRunId, Set<String>>`
- `adaptive_deadline_ms`: `Map<AdaptiveRunId, u64>`
- `adaptive_depth`: `Map<AdaptiveRunId, u64>`
- `adaptive_total_decisions`: `Map<AdaptiveRunId, u64>`
- `adaptive_repair_attempts`: `Map<AdaptiveRunId, u64>`
- `adaptive_layer_failures`: `Map<AdaptiveRunId, u64>`
- `adaptive_total_spawned_members`: `Map<AdaptiveRunId, u64>`
- `adaptive_active_members`: `Map<AdaptiveRunId, u64>`
- `adaptive_retained_layer_mobs`: `Map<AdaptiveRunId, u64>`
- `adaptive_aggregate_token_reserved`: `Map<AdaptiveRunId, u64>`
- `adaptive_aggregate_token_actual`: `Map<AdaptiveRunId, u64>`
- `adaptive_aggregate_tool_call_reserved`: `Map<AdaptiveRunId, u64>`
- `adaptive_aggregate_tool_call_actual`: `Map<AdaptiveRunId, u64>`
- `adaptive_active_layer`: `Map<AdaptiveRunId, AdaptiveLayerId>`
- `adaptive_layer_adaptive_run`: `Map<AdaptiveLayerId, AdaptiveRunId>`
- `adaptive_layer_phase`: `Map<AdaptiveLayerId, AdaptiveLayerPhase>`
- `adaptive_layer_attempt`: `Map<AdaptiveLayerId, u64>`
- `adaptive_layer_member_count`: `Map<AdaptiveLayerId, u64>`
- `adaptive_layer_plan_digest`: `Map<AdaptiveLayerId, String>`
- `adaptive_layer_child_mob_id`: `Map<AdaptiveLayerId, MobId>`
- `adaptive_layer_token_reservation`: `Map<AdaptiveLayerId, u64>`
- `adaptive_layer_tool_call_reservation`: `Map<AdaptiveLayerId, u64>`
- `adaptive_layer_run_id`: `Map<AdaptiveLayerId, RunId>`
- `adaptive_layer_result_digest`: `Map<AdaptiveLayerId, String>`
- `adaptive_layer_fault`: `Map<AdaptiveLayerId, AdaptiveLayerSetupFaultKind>`
- `adaptive_layer_disposition`: `Map<AdaptiveLayerId, AdaptiveLayerDispositionKind>`
- `adaptive_missing_body_digest`: `Map<AdaptiveRunId, String>`
- `mob_hosts`: `Set<HostId>`
- `host_public_keys`: `Map<HostId, PeerSigningKey>`
- `host_endpoints`: `Map<HostId, PeerAddress>`
- `host_authority_epochs`: `Map<HostId, u64>`
- `host_binding_generations`: `Map<HostId, u64>`
- `host_binding_generation_highwater`: `Map<HostId, u64>`
- `confirmed_host_binding_revocations`: `Set<HostBindingGenerationTombstone>`
- `replacement_host_bind_endpoints`: `Map<HostId, PeerAddress>`
- `replacement_host_binding_generations`: `Map<HostId, u64>`
- `host_bind_phase`: `Map<HostId, HostBindPhase>`
- `host_protocol_min`: `Map<HostId, u64>`
- `host_protocol_max`: `Map<HostId, u64>`
- `host_engine_versions`: `Map<HostId, String>`
- `host_durable_sessions`: `Map<HostId, Bool>`
- `host_autonomous_members`: `Map<HostId, Bool>`
- `host_hard_cancel_member`: `Map<HostId, Bool>`
- `host_tracked_input_cancel`: `Map<HostId, Bool>`
- `host_memory_store`: `Map<HostId, Bool>`
- `host_mcp`: `Map<HostId, Bool>`
- `host_resolvable_providers`: `Map<HostId, Set<String>>`
- `host_approval_forwarding`: `Map<HostId, Bool>`
- `host_member_work_orders`: `Map<HostId, Bool>`
- `host_live_endpoints`: `Map<HostId, LiveWsEndpointUrl>`
- `member_placement`: `Map<AgentIdentity, HostId>`
- `placed_members_with_work_orders`: `Set<AgentIdentity>`
- `pending_placed_spawn_ids`: `Map<AgentIdentity, PlacedSpawnId>`
- `pending_placed_spawn_generations`: `Map<AgentIdentity, Generation>`
- `pending_placed_spawn_fence_tokens`: `Map<AgentIdentity, FenceToken>`
- `pending_placed_spawn_hosts`: `Map<AgentIdentity, HostId>`
- `pending_autonomous_placed_spawns`: `Set<AgentIdentity>`
- `pending_placed_spawn_host_binding_generations`: `Map<AgentIdentity, u64>`
- `pending_placed_spawn_spec_digests`: `Map<AgentIdentity, String>`
- `pending_placed_spawn_provision_operation_ids`: `Map<AgentIdentity, String>`
- `pending_placed_spawn_operation_owner_session_ids`: `Map<AgentIdentity, SessionId>`
- `current_placed_spawn_ids`: `Map<AgentIdentity, PlacedSpawnId>`
- `current_placed_spawn_host_binding_generations`: `Map<AgentIdentity, u64>`
- `current_placed_spawn_provision_operation_ids`: `Map<AgentIdentity, String>`
- `current_placed_spawn_operation_owner_session_ids`: `Map<AgentIdentity, SessionId>`
- `pending_placed_carrier_cleanup`: `Set<PlacedCarrierCleanupObligation>`
- `member_materialization_failures`: `Map<AgentIdentity, String>`
- `remote_turn_dispatch_sequence`: `u64`
- `pending_remote_turn_outcomes`: `Set<RemoteTurnObligation>`
- `committed_remote_turn_outcomes`: `Set<RemoteTurnObligation>`
- `resolved_remote_turn_outcomes`: `Set<RemoteTurnObligation>`
- `placed_completion_dispatch_sequence`: `u64`
- `placed_completion_lifecycle_quiescing`: `Bool`
- `placed_completion_lifecycle_intent`: `Option<PlacedCompletionLifecycleIntentKind>`
- `pending_placed_completion_outcomes`: `Set<PlacedCompletionObligation>`
- `cancel_requested_placed_completion_outcomes`: `Set<PlacedCompletionObligation>`
- `resolved_placed_completion_outcomes`: `Set<PlacedCompletionObligation>`
- `pending_route_installs`: `Set<RouteInstallObligation>`
- `pending_external_route_installs`: `Set<ExternalRouteObligation>`
- `operator_grant_scopes`: `Map<PrincipalId, Set<ControlScope>>`
- `operator_grant_expiries`: `Map<PrincipalId, Option<u64>>`
- `spawn_profile_authority_resolved_spec_digests`: `Map<AgentIdentity, String>`
- `member_wake_attempts`: `Map<AgentIdentity, u64>`
- `member_wake_attempt_sequence`: `u64`
- `member_wake_bound`: `Set<AgentIdentity>`
- `member_materialization_epoch`: `Map<AgentIdentity, Option<RuntimeEpochId>>`
- `member_materialization_drift_count`: `u64`
- `member_boot_obligation_owed`: `Map<AgentIdentity, MemberBootObligationCause>`
- `member_restore_policy`: `MemberRestorePolicyKind`
- `composition_authority`: `CompositionAuthorityKind`
- `member_host_preparation_causes`: `Map<AgentIdentity, HostPreparationCause>`
- `boot_plan_sealed`: `Bool`
- `member_rotation_session_ids`: `Map<AgentIdentity, SessionId>`
- `member_rotation_peer_endpoints`: `Map<AgentIdentity, MemberPeerEndpoint>`
- `runtime_retire_archive_only`: `Set<AgentRuntimeId>`
- `owed_edge_repairs`: `Set<WiringEdge>`
- `owed_external_edge_repairs`: `Set<ExternalPeerEdge>`
- `member_seat_session_unborn`: `Set<AgentIdentity>`
- `unborn_seat_sessions`: `Set<SessionId>`
- `member_definition_wiring_exempt`: `Set<AgentIdentity>`
- `identity_entry_origins`: `Map<AgentIdentity, IdentityEntryOrigin>`
- `spawn_exec_entry_custody`: `Set<AgentIdentity>`
- `member_rotation_targets`: `Map<AgentIdentity, RotationTarget>`
- `member_rotation_profile_names`: `Map<AgentIdentity, String>`
- `identity_entry_unseated`: `Map<AgentIdentity, UnseatedEntryCause>`
- `identity_entry_retiring`: `Set<AgentIdentity>`
- `identity_entry_adopting`: `Set<AgentIdentity>`
- `identity_entry_archived_sessions`: `Map<AgentIdentity, SessionId>`
- `declared_apply_open`: `Bool`
- `identity_entry_tombstones`: `Set<AgentIdentity>`
- `identity_entry_unreadable`: `Set<AgentIdentity>`
- `spawn_exec_created_custody`: `Set<AgentIdentity>`
- `identity_changes_held`: `Bool`
- `identity_entry_removing`: `Set<AgentIdentity>`
- `identity_entry_archiving`: `Set<AgentIdentity>`
- `identity_entry_constructions_held`: `Map<AgentIdentity, u64>`
- `identity_entry_constructions_activating`: `Map<AgentIdentity, u64>`
- `identity_edge_owners`: `Map<WiringEdge, AgentIdentity>`
- `identity_rows_purged`: `Bool`
- `identity_entry_rowless`: `Set<AgentIdentity>`
- `operator_instruction_revision`: `Map<String, u64>`
- `operator_instruction_effect`: `Map<String, InstructionEffect>`
- `operator_instruction_digest`: `Map<String, String>`
- `operator_instruction_body_bytes`: `Map<String, u64>`
- `operator_instruction_target_kind`: `Map<String, InstructionTargetKind>`
- `operator_instruction_target_profile`: `Map<String, String>`
- `operator_instruction_target_member`: `Map<String, AgentIdentity>`
- `operator_instruction_generation`: `u64`
- `member_instruction_owed`: `Map<AgentIdentity, u64>`
- `member_instruction_attempts`: `Map<AgentIdentity, String>`
- `member_instruction_prepared_generations`: `Map<AgentIdentity, u64>`
- `member_instruction_recorded`: `Map<AgentIdentity, u64>`
- `member_instruction_blocked`: `Map<AgentIdentity, MemberInstructionBlock>`
- `member_dispatch_admission_lineage`: `Map<AgentIdentity, AgentRuntimeId>`
- `member_instruction_lineage`: `Map<AgentIdentity, AgentIdentity>`
- `member_release_closing`: `Map<AgentIdentity, AgentRuntimeId>`
- `owner_archive_cleanup_cleared`: `Bool`
- `member_operation_owner_ended`: `Set<AgentIdentity>`
- `member_released_from_owner`: `Set<AgentIdentity>`
- `placed_retirement_quiesce`: `Map<AgentRuntimeId, PlacedRetirementQuiesce>`
- `member_wake_retrying`: `Map<AgentIdentity, MemberWakeRetryableKind>`

## Inputs
- `RunFlow`(run_id: RunId, step_ids: Set<StepId>, ordered_steps: Seq<StepId>, step_status: Map<StepId, Option<StepRunStatus>>, output_recorded: Map<StepId, Bool>, step_condition_results: Map<StepId, Option<Bool>>, step_has_conditions: Map<StepId, Bool>, step_dependencies: Map<StepId, Seq<StepId>>, step_dependency_modes: Map<StepId, DependencyMode>, step_branches: Map<StepId, Option<BranchId>>, step_collection_policies: Map<StepId, CollectionPolicyKind>, step_quorum_thresholds: Map<StepId, u32>, step_target_counts: Map<StepId, u64>, step_target_success_counts: Map<StepId, u64>, step_target_terminal_failure_counts: Map<StepId, u64>, escalation_threshold: u64, max_step_retries: u32, max_active_nodes: u64, max_active_frames: u64, max_frame_depth: u64)
- `CancelFlow`(run_id: RunId)
- `FlowStatus`
- `CommitSpawnMembership`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, profile_material_digest: String, external_addressable: Bool, runtime_mode: SpawnPolicyRuntimeMode, bridge_session_id: Option<SessionId>, replacing: Option<SessionId>, member_peer_endpoint: Option<MemberPeerEndpoint>, spec_digest_echo: Option<String>, ack_engine_version: Option<String>, placed_spawn_id: Option<PlacedSpawnId>, provision_operation_id: Option<String>, definition_wiring_exempt: Bool)
- `EnsureMember`(agent_identity: AgentIdentity)
- `Reconcile`(desired: Set<AgentIdentity>, retire_stale: Bool)
- `Retire`(mob_id: MobId, agent_runtime_id: AgentRuntimeId, agent_identity: AgentIdentity, generation: Generation, releasing: Option<SessionId>, session_id: Option<SessionId>)
- `Respawn`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId)
- `RetireAll`
- `WireMembers`(edge: WiringEdge)
- `WireMembersWithTrust`(edge: WiringEdge, a_identity: AgentIdentity, b_identity: AgentIdentity)
- `UnwireMembers`(edge: WiringEdge)
- `WireExternalPeer`(key: ExternalPeerKey, edge: ExternalPeerEdge)
- `UnwireExternalPeer`(key: ExternalPeerKey, edge: ExternalPeerEdge)
- `SubmitWork`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, expected_session_id: Option<SessionId>, work_id: WorkId, origin: WorkOrigin, content_attribution: WorkContentAttribution)
- `CancelWork`(work_id: WorkId)
- `CancelAllWork`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken)
- `Stop`
- `Resume`
- `Complete`
- `Reset`
- `Destroy`
- `RosterSnapshot`
- `ListMembers`
- `ListMembersIncludingRetiring`
- `ListAllMembers`
- `MemberStatus`
- `SubscribeAgentEvents`(agent_identity: AgentIdentity)
- `SubscribeAllAgentEvents`(session_bound_runtimes: Set<AgentRuntimeId>, external_members: Set<AgentIdentity>)
- `SubscribeMobEvents`(initial_cursor: u64, channel_capacity: u64, poll_interval_ms: u64, session_bound_runtimes: Set<AgentRuntimeId>, external_members: Set<AgentIdentity>)
- `PollEvents`
- `ReplayAllEvents`
- `RecordOperatorActionProvenance`(tool_name: String, principal_token: OpaquePrincipalToken, caller_provenance: Option<MobToolCallerProvenance>, audit_invocation_id: Option<String>)
- `GetMember`
- `SetSpawnPolicy`(enabled: Bool)
- `Shutdown`
- `ForceCancel`(agent_identity: AgentIdentity)
- `ConcludeObjective`(member_id: AgentIdentity, objective_id: String, outcome: String)

## Surface-only Inputs
- `FlowStatus`
- `RosterSnapshot`
- `ListMembers`
- `ListMembersIncludingRetiring`
- `ListAllMembers`
- `MemberStatus`
- `CancelWork`
- `PollEvents`
- `ReplayAllEvents`
- `GetMember`

## Runtime-Internal Inputs
- `AdvanceDefinitionEpoch`(expected_epoch: u64, next_epoch: u64)
- `CreateRunSeed`(run_id: RunId, step_ids: Set<StepId>, ordered_steps: Seq<StepId>, step_status: Map<StepId, Option<StepRunStatus>>, output_recorded: Map<StepId, Bool>, step_condition_results: Map<StepId, Option<Bool>>, step_has_conditions: Map<StepId, Bool>, step_dependencies: Map<StepId, Seq<StepId>>, step_dependency_modes: Map<StepId, DependencyMode>, step_branches: Map<StepId, Option<BranchId>>, step_collection_policies: Map<StepId, CollectionPolicyKind>, step_quorum_thresholds: Map<StepId, u32>, step_target_counts: Map<StepId, u64>, step_target_success_counts: Map<StepId, u64>, step_target_terminal_failure_counts: Map<StepId, u64>, escalation_threshold: u64, max_step_retries: u32, max_active_nodes: u64, max_active_frames: u64, max_frame_depth: u64)
- `CreateFrameSeed`(run_id: RunId, frame_id: FrameId, frame_scope: FrameScope, loop_instance_id: Option<LoopInstanceId>, iteration: u32, tracked_nodes: Set<FlowNodeId>, ordered_nodes: Seq<FlowNodeId>, node_kind: Map<FlowNodeId, FlowNodeKind>, node_dependencies: Map<FlowNodeId, Seq<FlowNodeId>>, node_dependency_modes: Map<FlowNodeId, DependencyMode>, node_branches: Map<FlowNodeId, Option<BranchId>>, node_step_ids: Map<FlowNodeId, StepId>, node_loop_ids: Map<FlowNodeId, LoopId>, node_status: Map<FlowNodeId, NodeRunStatus>, node_failure_policy: Map<FlowNodeId, FlowNodeFailurePolicy>, ready_queue: Seq<FlowNodeId>, output_recorded: Map<FlowNodeId, Bool>, node_condition_results: Map<FlowNodeId, Option<Bool>>, last_admitted_node: Option<FlowNodeId>)
- `CreateLoopSeed`(loop_instance_id: LoopInstanceId, parent_frame_id: FrameId, parent_node_id: FlowNodeId, loop_id: LoopId, depth: u32, max_iterations: u64)
- `RecordLoopBodyFrameCompleted`(loop_instance_id: LoopInstanceId, iteration: u64)
- `RecordLoopUntilConditionMet`(loop_instance_id: LoopInstanceId, iteration: u64)
- `RecordLoopUntilConditionFailed`(loop_instance_id: LoopInstanceId, iteration: u64)
- `AuthorizeFlowRunReducerCommand`(run_id: RunId, command: FlowRunReducerCommandKind, step_id: Option<StepId>, step_status: Option<StepRunStatus>, target_count: Option<u64>, frame_id: Option<FrameId>, node_id: Option<FlowNodeId>, loop_instance_id: Option<LoopInstanceId>, retry_key: Option<String>)
- `AuthorizeFlowFrameReducerCommand`(frame_id: FrameId, command: FlowFrameReducerCommandKind, node_id: Option<FlowNodeId>, node_status: Option<NodeRunStatus>, terminal_status: Option<FrameStatus>)
- `AuthorizeLoopIterationReducerCommand`(loop_instance_id: LoopInstanceId, command: LoopIterationReducerCommandKind, body_frame_id: Option<FrameId>, body_frame_iteration: Option<u64>)
- `ClassifyFlowRunTerminality`(run_id: RunId, status: FlowRunStatus)
- `ClassifyFlowStepTerminality`(run_id: RunId, step_id: StepId, status: StepRunStatus)
- `ClassifyFlowFrameTerminalStatus`(frame_id: FrameId)
- `ClassifyFlowRunPublicResult`(run_id: RunId, status: FlowRunStatus)
- `BeginSpawnExec`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, profile_material_digest: String, external_addressable: Bool, runtime_mode: SpawnPolicyRuntimeMode, bridge_session_id: Option<SessionId>, replacing: Option<SessionId>, placement: Option<HostId>, workgraph_required: Bool, rust_bundles_present: Bool, per_spawn_external_tools_present: Bool, mob_default_external_tools_present: Bool, default_llm_client_override_present: Bool, host_surface_mcp_allowlist_present: Bool, inherited_tool_filter_present: Bool, shell_env_present: Bool, mcp_stdio_env_present: Bool, mcp_http_headers_present: Bool, memory_required: Bool, mcp_required: Bool, resume_session_id: Option<SessionId>, placed_spawn_id: Option<PlacedSpawnId>, placed_provision_operation_id: Option<String>, placed_operation_owner_session_id: Option<SessionId>, effective_profile_override_present: Bool, effective_model_override_present: Bool, entry_custody: Bool, created_custody: Bool, member_work_orders_required: Bool)
- `CommitSpawnActivation`(agent_identity: AgentIdentity)
- `AbortSpawnExec`(agent_identity: AgentIdentity)
- `AuthorizePlacedCarrierCleanup`(obligation: PlacedCarrierCleanupObligation)
- `ResolvePlacedCarrierCleanup`(obligation: PlacedCarrierCleanupObligation)
- `AuthorizeSpawnProfile`(agent_identity: AgentIdentity, profile_name: String, model: String, profile_material_digest: String, tool_config_digest: String, skills_digest: String, provider_params_digest: Option<String>, output_schema_digest: Option<String>, external_addressable: Bool, resolved_spec_digest: Option<String>)
- `ClassifySpawnManyFailure`(observation: MobSpawnManyFailureObservationKind)
- `ClassifyMemberWait`(agent_identity: AgentIdentity)
- `ObserveMemberProgress`(agent_identity: AgentIdentity, run_open: Bool, in_flight_work: u64, progress_token: String, observed_at_ms: u64)
- `ResolveFlowDelegationEdgeAdmission`(from_role: String, to_role: String, rule_verdict: MobFlowDelegationEdgeRuleVerdictKind, mode: MobFlowDelegationEdgeModeKind)
- `ClassifyRemoteMemberRuntimeObservation`(observed_state: MobRemoteMemberRuntimeObservedState)
- `ResolveSpawnMemberAdmission`(manage_scope_present: Bool, profile_scope_contains: Bool, privileged_resume_bridge_session_present: Bool, privileged_resume_session_present: Bool, privileged_backend_present: Bool, privileged_runtime_mode_present: Bool, privileged_launch_mode_present: Bool, privileged_tool_access_policy_present: Bool, privileged_tooling_present: Bool, privileged_auth_binding_present: Bool, privileged_binding_present: Bool, privileged_placement_present: Bool)
- `ResolveCurrentMobAdmission`(can_manage_mob: Bool)
- `ResolveOwnedMemberAdmission`(can_manage_mob: Bool, caller_owns_member: Bool)
- `ResolveSpawnToolAdmission`(can_manage_mob: Bool, spawn_profile_scope_present: Bool)
- `ResolveCreateMobAdmission`(can_create_mobs: Bool)
- `ResolveProfileMutationAdmission`(can_mutate_profiles: Bool)
- `ClassifyMemberOperationEligibility`
- `ClassifyBridgeRejectionRecovery`(rejection_cause: MobBridgeRejectionCause)
- `ClassifyPendingSupervisorAcceptance`(rejection_cause: MobBridgeRejectionCause)
- `ClassifyIdentityReconciliation`(intent: IdentityAuthorityCondition, lease: IdentityLeaseCondition, replacement: IdentityReplacementCondition, external_binding_required: Bool, initial_delivery_required: Bool, session_creation_receipt: IdentityReceiptCondition, retirement_receipt: IdentityReceiptCondition, session: IdentitySessionCondition, runtime: IdentityResourceCondition, member: IdentityResourceCondition, external_binding_receipt: IdentityReceiptCondition, external_trust: IdentityExternalTrustCondition, external_ceremony: IdentityExternalCeremonyCondition, initial_delivery_receipt: IdentityReceiptCondition, initial_delivery: IdentityInitialDeliveryCondition, wiring: IdentityResourceCondition)
- `ClassifyRetirePendingSpawnDisposition`(agent_identity: AgentIdentity)
- `RetireAbsent`(agent_identity: AgentIdentity)
- `RequestPendingSessionIngressDetachForMobDestroy`(mob_id: MobId, agent_runtime_id: AgentRuntimeId)
- `BindOwnerBridgeSession`(bridge_session_id: SessionId, destroy_on_owner_archive: Bool, implicit_delegation_mob: Bool)
- `CleanupRetiringMemberWiring`(edge: WiringEdge, a_identity: AgentIdentity, b_identity: AgentIdentity, agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `RestoreRetiringMemberWiring`(edge: WiringEdge, a_identity: AgentIdentity, b_identity: AgentIdentity, agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `RegisterMemberPeer`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, generation: Generation, fence_token: FenceToken, peer_endpoint: MemberPeerEndpoint)
- `AuthorizeMemberEndpointMigrationTrustCleanup`(edge: WiringEdge, agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, retained_peer_endpoint: MemberPeerEndpoint)
- `AuthorizeMemberPeerRebind`(agent_identity: AgentIdentity, expected_peer_endpoint: MemberPeerEndpoint)
- `AuthorizeMemberPeerOverlay`(agent_identity: AgentIdentity, expected_peer_endpoint: MemberPeerEndpoint)
- `AuthorizeRetiringMemberPeerOverlayCleanup`(recipient_identity: AgentIdentity, expected_recipient_endpoint: MemberPeerEndpoint, retiring_identity: AgentIdentity, retiring_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `AuthorizeMemberTrustWiring`(edge: WiringEdge, a_identity: AgentIdentity, b_identity: AgentIdentity)
- `AuthorizeMemberTrustUnwiring`(edge: WiringEdge, a_identity: AgentIdentity, b_identity: AgentIdentity)
- `AuthorizeMemberTrustCleanup`(edge: WiringEdge, a_identity: AgentIdentity, b_identity: AgentIdentity)
- `AuthorizeMemberTrustCleanupObserved`(edge: WiringEdge, a_identity: AgentIdentity, a_peer_id: PeerId, b_identity: AgentIdentity, b_peer_id: PeerId)
- `AuthorizeRetiringMemberTrustCleanupObserved`(edge: WiringEdge, a_identity: AgentIdentity, a_peer_id: PeerId, b_identity: AgentIdentity, b_peer_id: PeerId, agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `AuthorizeExternalPeerReciprocalTrust`(key: ExternalPeerKey, agent_identity: AgentIdentity)
- `CleanupRetiringExternalPeer`(key: ExternalPeerKey, edge: ExternalPeerEdge, agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `RestoreRetiringExternalPeer`(key: ExternalPeerKey, edge: ExternalPeerEdge, agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `CleanupRetiringExternalPeerObservedAbsent`(key: ExternalPeerKey, edge: ExternalPeerEdge, agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `RestoreRetiringExternalPeerObservedAbsent`(key: ExternalPeerKey, edge: ExternalPeerEdge, agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `AdmitSupervisorRotation`
- `ProvisionSupervisorAuthority`(peer_id: PeerId, signing_key: PeerSigningKey, epoch: u64, protocol_version: SupervisorProtocolVersion)
- `RecordSupervisorPendingRotation`(current_peer_id: PeerId, current_epoch: u64, current_protocol_version: SupervisorProtocolVersion, operation_id: String, pending_peer_id: PeerId, pending_signing_key: PeerSigningKey, pending_epoch: u64, pending_protocol_version: SupervisorProtocolVersion, accepted_peer_ids: Set<PeerId>, active_peer_ids: Set<PeerId>, member_target_names: Map<PeerId, String>, member_target_addresses: Map<PeerId, String>)
- `CommitSupervisorRotation`(current_peer_id: PeerId, current_epoch: u64, current_protocol_version: SupervisorProtocolVersion, operation_id: String, next_peer_id: PeerId, next_signing_key: PeerSigningKey, next_epoch: u64, next_protocol_version: SupervisorProtocolVersion)
- `ClearSupervisorAuthorityForDestroy`(current_peer_id: PeerId, current_signing_key: PeerSigningKey, current_epoch: u64, protocol_version: SupervisorProtocolVersion)
- `RestoreSupervisorAuthorityAfterDestroyRollback`(peer_id: PeerId, signing_key: PeerSigningKey, epoch: u64, protocol_version: SupervisorProtocolVersion, pending_operation_id: Option<String>, pending_peer_id: Option<PeerId>, pending_signing_key: Option<PeerSigningKey>, pending_epoch: Option<u64>, pending_protocol_version: Option<SupervisorProtocolVersion>, pending_accepted_peer_ids: Set<PeerId>, pending_member_target_names: Map<PeerId, String>, pending_member_target_addresses: Map<PeerId, String>)
- `RecordPendingRecipientTrust`(peer_id: PeerId)
- `ResolvePendingRecipientTrust`(peer_id: PeerId)
- `RollbackPendingRecipientTrust`(peer_id: PeerId)
- `BeginHostBind`(host_id: HostId, expected_endpoint: PeerAddress, binding_generation: u64)
- `CommitHostBind`(host_id: HostId, pubkey: PeerSigningKey, endpoint: PeerAddress, epoch: u64, binding_generation: u64, protocol_min: u64, protocol_max: u64, engine_version: String, durable_sessions: Bool, autonomous_members: Bool, hard_cancel_member: Bool, tracked_input_cancel: Bool, memory_store: Bool, mcp: Bool, resolvable_providers: Set<String>, approval_forwarding: Bool, live_endpoint: Option<LiveWsEndpointUrl>, member_work_orders: Bool)
- `HostRebound`(host_id: HostId, epoch: u64, binding_generation: u64, protocol_min: u64, protocol_max: u64, engine_version: String, durable_sessions: Bool, autonomous_members: Bool, hard_cancel_member: Bool, tracked_input_cancel: Bool, memory_store: Bool, mcp: Bool, resolvable_providers: Set<String>, approval_forwarding: Bool, live_endpoint: Option<LiveWsEndpointUrl>, member_work_orders: Bool)
- `RefreshHostCapabilities`(host_id: HostId, epoch: u64, binding_generation: u64, protocol_min: u64, protocol_max: u64, engine_version: String, durable_sessions: Bool, autonomous_members: Bool, hard_cancel_member: Bool, tracked_input_cancel: Bool, memory_store: Bool, mcp: Bool, resolvable_providers: Set<String>, approval_forwarding: Bool, live_endpoint: Option<LiveWsEndpointUrl>, member_work_orders: Bool)
- `RevokeHost`(host_id: HostId, binding_generation: u64)
- `PromoteCommittedPlacedSpawnCarrierBinding`(spawn_id: PlacedSpawnId, agent_identity: AgentIdentity, generation: Generation, fence_token: FenceToken, host_id: HostId, expected_host_binding_generation: u64, host_binding_generation: u64)
- `RecordMemberMaterializationFailure`(agent_identity: AgentIdentity, kind: String)
- `RecordRouteInstall`(obligation: RouteInstallObligation)
- `AuthorizeRouteRemovalBeforeUnwire`(obligation: RouteInstallObligation)
- `ResolveRouteInstall`(obligation: RouteInstallObligation)
- `RollbackRouteInstall`(obligation: RouteInstallObligation)
- `RecordExternalRouteInstall`(obligation: ExternalRouteObligation)
- `AuthorizeExternalRouteRemovalBeforeUnwire`(obligation: ExternalRouteObligation)
- `ResolveExternalRouteInstall`(obligation: ExternalRouteObligation)
- `RollbackExternalRouteInstall`(obligation: ExternalRouteObligation)
- `RecordRemoteTurnObligation`(obligation: RemoteTurnObligation)
- `AbortRemoteTurnObligation`(obligation: RemoteTurnObligation)
- `CommitRemoteTurnOutcome`(obligation: RemoteTurnObligation)
- `ResolveRemoteTurnObligation`(obligation: RemoteTurnObligation)
- `AcknowledgeRemoteTurnOutcome`(obligation: RemoteTurnObligation)
- `DisposeRemoteTurnObligation`(obligation: RemoteTurnObligation)
- `RecordPlacedCompletionObligation`(obligation: PlacedCompletionObligation)
- `RequestPlacedCompletionCancellation`(obligation: PlacedCompletionObligation)
- `ResolvePlacedCompletionOutcome`(obligation: PlacedCompletionObligation)
- `ClosePlacedCompletionOutcome`(obligation: PlacedCompletionObligation)
- `AcknowledgePlacedCompletionOutcome`(obligation: PlacedCompletionObligation)
- `DisposePlacedCompletionOutcome`(obligation: PlacedCompletionObligation)
- `BeginPlacedCompletionLifecycleQuiesce`(intent: PlacedCompletionLifecycleIntentKind)
- `EndPlacedCompletionLifecycleQuiesce`(intent: PlacedCompletionLifecycleIntentKind)
- `GrantOperatorScopes`(principal: PrincipalId, scopes: Set<ControlScope>, expires_at_ms: Option<u64>)
- `RevokeOperatorScopes`(principal: PrincipalId, revoked: Set<ControlScope>, remaining: Set<ControlScope>)
- `ResolveMemberOperatorAdmission`(agent_identity: AgentIdentity, requester_generation: Generation, requester_fence_token: FenceToken, requester_host_id: HostId, requester_host_binding_generation: u64, requester_member_session_id: SessionId, sender_peer_id: PeerId, request_id: String)
- `ClassifyFlowStepDispatch`(run_id: RunId, step_id: StepId, target: AgentIdentity, overlay_present: Bool)
- `SessionIngressDetachedForMobDestroy`(mob_id: MobId, agent_runtime_id: AgentRuntimeId)
- `SessionIngressDetachFailedForMobDestroy`(mob_id: MobId, agent_runtime_id: AgentRuntimeId, reason: String)
- `ResolveSubmitWorkRejection`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, expected_session_id: Option<SessionId>, origin: WorkOrigin)
- `ResolveRuntimeBindingRefusal`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, session_id: SessionId, refusal_code: String, reason: String, attempt: Option<u64>)
- `ResolveRuntimeIngressRefusal`(agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, session_id: SessionId, work_id: WorkId, origin: WorkOrigin, refusal_code: String, reason: String)
- `ResolveRuntimeRetireRefusal`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, session_id: SessionId, refusal_code: String, reason: String)
- `RetryRuntimeRetire`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId)
- `RecordRemoteMemberRuntimeRetired`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `RecordRemoteMemberSupervisorRevoked`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `ResolveCancelAllWorkRejection`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken)
- `SubscribeStructuralEvents`(after_cursor: u64, latest_cursor: u64, explicit_after_cursor: Bool, batch_limit: u64, channel_capacity: u64)
- `AuthorizeMobEventRouterMemberSubscription`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken)
- `AuthorizeMobEventRouterMemberRemoval`(agent_identity: AgentIdentity)
- `PollEventsStrict`(after_cursor: u64, latest_cursor: u64, limit: u64)
- `ResolveSpawnPolicy`(agent_identity: AgentIdentity, revision: u64, profile_name: Option<String>, runtime_mode: Option<SpawnPolicyRuntimeMode>)
- `ResolveAutonomousShutdownMemberAction`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, session_id: Option<SessionId>, session_has_live_actor: Bool, session_projection_visible: Bool, runtime_residue_present: Bool, archive_authority_known: Bool, placed_release_confirmed: Bool, keeps_durable_run: Bool)
- `KickoffMarkPending`(member_id: AgentIdentity, objective_id: String)
- `BindObjectiveOwner`(owner_id: AgentIdentity, objective_id: String)
- `KickoffMarkStarting`(member_id: AgentIdentity)
- `StartPlacedKickoff`(obligation: PlacedKickoffObligation)
- `ResolvePlacedKickoffStarted`(obligation: PlacedKickoffObligation)
- `ResolvePlacedKickoffCallbackPending`(obligation: PlacedKickoffObligation)
- `ResolvePlacedKickoffFailed`(obligation: PlacedKickoffObligation, error: String)
- `ResolvePlacedKickoffCancelled`(obligation: PlacedKickoffObligation)
- `RejectPlacedKickoffBeforeAdmission`(obligation: PlacedKickoffObligation, error: String)
- `AcknowledgePlacedKickoffOutcome`(obligation: PlacedKickoffObligation)
- `DisposePlacedKickoffObligation`(obligation: PlacedKickoffObligation)
- `StartupMarkReady`(agent_runtime_id: AgentRuntimeId, fence_token: FenceToken)
- `KickoffResolveStarted`(member_id: AgentIdentity)
- `KickoffResolveCallbackPending`(member_id: AgentIdentity)
- `KickoffResolveFailed`(member_id: AgentIdentity, error: String)
- `KickoffCancelRequested`(member_id: AgentIdentity)
- `KickoffClear`(member_id: AgentIdentity)
- `KickoffQuiesced`(member_id: AgentIdentity)
- `CancelPendingSpawn`(agent_identity: AgentIdentity)
- `ProbeMemberAdmission`(agent_identity: AgentIdentity, entry_custody: Bool, created_custody: Bool)
- `ComputeRespawnGeneration`(agent_identity: AgentIdentity)
- `ClassifyStepOutputFault`(run_id: RunId, step_id: StepId, target_retry_key: String, fault: StepOutputFaultKind, attempt: u32, max_retries: u32, deadline_elapsed: Bool, cancel_requested: Bool)
- `EscalateToSupervisor`(run_id: RunId, step_id: StepId, supervisor_identity: AgentIdentity, turn_timeout_ms: u64)
- `EscalateToSupervisorNoEligibleTarget`(run_id: RunId, step_id: StepId)
- `EvaluateTopologyEdge`(from_role: String, to_role: String, rule_match: Option<PolicyDecision>)
- `SetExternalMemberRebindCapability`(agent_identity: AgentIdentity, capability: ExternalMemberRebindCapability)
- `ClassifyTurnTimeoutDisposition`(timed_out_run_id: RunId, retryable: Bool)
- `SeedOrphanBudget`(budget: u64)
- `RecordCoordinationWorkIntent`(intent_id: WorkIntentId, requested_status: MobCoordinationWorkIntentStatus, owner_present: Bool, summary_present: Bool, metadata_public: Bool, draft_mob_id: MobId, authority_mob_id: MobId, resource_tokens: Set<CoordinationResourceRef>, expires_at_ms: Option<u64>)
- `RecordCoordinationResourceClaim`(claim_id: ResourceClaimId, requested_kind: MobCoordinationResourceClaimKind, requested_status: MobCoordinationResourceClaimStatus, owner_present: Bool, metadata_public: Bool, draft_mob_id: MobId, authority_mob_id: MobId, resource_tokens: Set<CoordinationResourceRef>, expires_at_ms: Option<u64>)
- `UpdateCoordinationWorkIntentStatus`(intent_id: WorkIntentId, expected_revision: u64, requested_status: MobCoordinationWorkIntentStatus, now_ms: u64)
- `UpdateCoordinationResourceClaimStatus`(claim_id: ResourceClaimId, expected_revision: u64, requested_status: MobCoordinationResourceClaimStatus, now_ms: u64)
- `ObserveCoordinationResourceClaimOverlap`(claim_id: ResourceClaimId, now_ms: u64, candidate_overlap_ids: Seq<ResourceClaimId>)
- `InitializeAdaptiveRun`(adaptive_run_id: AdaptiveRunId, max_depth: u64, max_total_decisions: u64, max_repair_attempts: u64, max_layer_failures: u64, max_attempts_per_layer: u64, max_members_per_layer: u64, max_total_spawned_members: u64, max_active_members: u64, max_retained_layer_mobs: u64, max_aggregate_tokens: u64, max_aggregate_tool_calls: u64, allowed_model_classes: Set<String>, allowed_tool_classes: Set<String>, allowed_skill_identities: Set<String>, allowed_auth_binding_refs: Set<String>, deadline_ms: u64)
- `RecordPlanningDecision`(adaptive_run_id: AdaptiveRunId, decision_kind: AdaptiveDecisionKind)
- `RecordPlanRejected`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId)
- `ResolveLayerAdmission`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64, plan_digest: String, child_mob_id: MobId, member_count: u64, token_reservation: u64, tool_call_reservation: u64, used_model_classes: Set<String>, used_tool_classes: Set<String>, used_skill_identities: Set<String>, used_auth_binding_refs: Set<String>, observed_at_ms: u64)
- `RecordLayerProvisioned`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64)
- `RecordLayerRunStarted`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64, child_run_id: RunId)
- `IngestLayerTerminal`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64, result_class: FlowRunPublicResultClassKind, actual_tokens: u64, actual_tool_calls: u64)
- `RecordLayerSetupFault`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64, fault: AdaptiveLayerSetupFaultKind, spawned_members: u64, requested_members: u64)
- `RecordLayerInterrupted`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64)
- `RecordLayerResultValidated`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64, result_digest: String)
- `RecordLayerResultInvalid`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64)
- `RecordLayerMobDestroyed`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64)
- `RecordLayerMobRetained`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64, disposition: AdaptiveLayerDispositionKind)
- `RecordCleanupResolved`(adaptive_run_id: AdaptiveRunId)
- `RecordBodyEvidenceMissing`(adaptive_run_id: AdaptiveRunId, missing_digest: String)
- `ResolveAdaptiveFinish`(adaptive_run_id: AdaptiveRunId, final_result_digest: String)
- `RequestAdaptiveCancel`(adaptive_run_id: AdaptiveRunId)
- `RecordDeadlineObserved`(adaptive_run_id: AdaptiveRunId, observed_at_ms: u64)
- `BeginExplicitResume`(attempt: ResumeAttemptId)
- `CancelExplicitResume`(attempt: ResumeAttemptId)
- `SettleExplicitResumePreparation`(attempt: ResumeAttemptId)
- `AuthorizeExplicitResumeMember`(attempt: ResumeAttemptId, agent_identity: AgentIdentity, binding: ResumeMemberBinding)
- `ClassifyExplicitResumeMemberLive`(attempt: ResumeAttemptId, agent_identity: AgentIdentity, binding: ResumeMemberBinding, observation: MemberLiveMaterializationObservationKind, reason: String)
- `ClassifyExplicitResumeMemberOutcome`(attempt: ResumeAttemptId, agent_identity: AgentIdentity, binding: ResumeMemberBinding)
- `SettleExplicitResumeMember`(attempt: ResumeAttemptId, agent_identity: AgentIdentity, binding: ResumeMemberBinding)
- `BeginExplicitResumeReadiness`(attempt: ResumeAttemptId)
- `SettleExplicitResumeReadiness`(attempt: ResumeAttemptId)
- `BeginExplicitResumeTopology`(attempt: ResumeAttemptId)
- `SettleExplicitResumeTopology`(attempt: ResumeAttemptId)
- `BeginExplicitResumeCleanup`(attempt: ResumeAttemptId)
- `SettleExplicitResumeCleanup`(attempt: ResumeAttemptId)
- `FinishExplicitResume`(attempt: ResumeAttemptId)
- `RetireAtScope`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, session_id: SessionId)
- `SeedMemberResidency`(policy: MemberRestorePolicyKind, composition_authority: CompositionAuthorityKind, host_pending: Set<AgentIdentity>)
- `WakeMember`(agent_identity: AgentIdentity, cause: MemberWakeCause, observed_missing: Bool, input_class: PeerInputClass, sender_waking: Bool)
- `PlanBootMaterialization`(agent_identity: AgentIdentity, obligation: MemberRecoveryObligationKind, host_required: Bool, orchestrator_notified: Bool)
- `SealBootMaterializationPlan`
- `ClassifyPeerNotice`(recipient: AgentIdentity, sender: AgentIdentity, notice_class: PeerInputClass)
- `CommitDormantSeat`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, external_addressable: Bool, runtime_mode: SpawnPolicyRuntimeMode, bridge_session_id: SessionId, member_peer_endpoint: Option<MemberPeerEndpoint>, session_archived: Bool, kickoff_owed: Bool, session_unborn: Bool, fresh_launch: Bool, definition_wiring_exempt: Bool)
- `ResolveMemberHostPreparation`(agent_identity: AgentIdentity)
- `BeginMemberRotation`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, session_id: SessionId, peer_endpoint: Option<MemberPeerEndpoint>, session_archived: Bool, target: RotationTarget, profile_name: String)
- `CommitMemberRotation`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, session_id: Option<SessionId>, disposal: MemberSessionDisposal, next_agent_runtime_id: AgentRuntimeId, next_fence_token: FenceToken, next_generation: Generation, runtime_mode: SpawnPolicyRuntimeMode, external_addressable: Bool, kickoff_owed: Bool, kickoff_objective_id: String, definition_wiring_exempt: Bool)
- `ClassifyMemberRelease`(agent_identity: AgentIdentity, scope_agent_runtime_id: Option<AgentRuntimeId>, scope_fence_token: Option<FenceToken>, scope_session_id: Option<SessionId>, has_dependents_for_edit: Bool)
- `AdoptLegacyIdentityEntry`(agent_identity: AgentIdentity, generation: Generation, durable_identity_marker: Bool, own_identity_label: Bool, listed: Bool, intent_row: Bool)
- `ResolveAgentLaneMemberAdmission`(agent_identity: AgentIdentity)
- `DeclareIdentityEntry`(agent_identity: AgentIdentity, profile_name: String, runtime_mode: SpawnPolicyRuntimeMode, placement: EntryPlacementKind, held_creation: Bool, declared_migration_from: Option<String>, intent_managed: Bool, session_memory_only: Bool, resume_session_role: Option<String>, first_boot: FirstBootRequestKind, created_custody: Bool, preparation_required: Bool, legacy_marker: Bool, legacy_label: Bool, legacy_generation: Generation)
- `SealDeclaredRoster`(desired: Set<AgentIdentity>, intent_named: Set<AgentIdentity>)
- `ForgetArchivedSession`(agent_identity: AgentIdentity, session_id: SessionId, reason: ArchivedSessionForgetReason)
- `OpenDeclaredApply`
- `CloseDeclaredApply`
- `AdmitReset`
- `AdmitIdentityChange`(receipt: IdentityChangeReceiptKind, consent: IdentityChangeConsentKind, permit_binds: Bool, permit_admits: Bool, host_operator: Bool, grant_current: Bool, spec_current: Bool)
- `RecordCreatedIdentityEntry`(agent_identity: AgentIdentity, preparation_required: Bool, placement: EntryPlacementKind, held_creation: Bool)
- `SetIdentityChangesHeld`(held: Bool)
- `RemoveIdentityEntry`(agent_identity: AgentIdentity)
- `ArchiveIdentityEntry`(agent_identity: AgentIdentity)
- `UnarchiveIdentityEntry`(agent_identity: AgentIdentity)
- `BeginPreparationConstruction`(agent_identity: AgentIdentity, attempt: u64, constructed: Bool)
- `SettleHostPreparation`(agent_identity: AgentIdentity, attempt: Option<u64>, constructed: Bool, before_deadline: Bool, binding_matches: Bool)
- `EndPreparationConstruction`(agent_identity: AgentIdentity, attempt: u64, end: ConstructionEndKind)
- `UnlistIdentityEntry`(agent_identity: AgentIdentity)
- `TakeOverIdentityEntry`(agent_identity: AgentIdentity)
- `ResolveMemberBuildPreparation`(agent_identity: AgentIdentity)
- `DeclareOwnedIdentityEdge`(edge: WiringEdge, owner: AgentIdentity)
- `EndOwnedIdentityEdge`(edge: WiringEdge, owner: AgentIdentity, cause: OwnedEdgeEndCause)
- `AdmitMemberUnwire`(edge: WiringEdge)
- `AdoptIdentityIntoStore`(agent_identity: AgentIdentity, source: IdentityAdoptionSource, generation: Option<Generation>, spawn_overridden: Bool)
- `PurgeIdentityRows`(receipt: IdentityChangeReceiptKind, host_operator: Bool, rows_present: Bool)
- `ImportIdentityRecord`(agent_identity: AgentIdentity, kind: ImportedRecordKind, adopted_from_roster: Bool, row: ImportedRowState, last_session: Option<SessionId>)
- `AdmitOwnedEdgeRealization`(edge: WiringEdge)
- `RestoreOwnedIdentityEdge`(edge: WiringEdge, owner: AgentIdentity)
- `ResolveMemberDispatchAdmission`(agent_identity: AgentIdentity, lineage: MemberDispatchAdmissionLineage, host_answer: MemberDispatchAdmissionHostAnswer)
- `RecordMemberDispatchAdmissionLineage`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId)
- `RecordMemberInstructionLineage`(agent_identity: AgentIdentity, root_identity: AgentIdentity)
- `AuthorizeExternalPeerReciprocalTrustRemoval`(key: ExternalPeerKey, agent_identity: AgentIdentity)
- `ResolvePeerWakeAdmission`(agent_identity: AgentIdentity, signer_peer_id: PeerId)
- `BeginMemberReleaseClose`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken)
- `ResolveMemberReleaseClosed`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId)
- `EndMemberReleaseClose`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId)
- `ClearOwnerArchiveCleanup`
- `MarkMemberOperationOwnerEnded`(agent_identity: AgentIdentity)
- `UnmarkMemberOperationOwnerEnded`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, session_id: Option<SessionId>)
- `ReleaseMemberOperationOwner`(agent_identity: AgentIdentity, conditioned: Bool, closed_live_registration: Bool, reports_to_owner: Bool, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, session_id: SessionId)
- `RecordExplicitResumeMemberOperationOwnerEndedDormant`(attempt: ResumeAttemptId, agent_identity: AgentIdentity, binding: ResumeMemberBinding)
- `BeginPlacedMemberRetirementQuiesce`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken)
- `ResolvePlacedMemberRetirementQuiesce`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, outcome: PlacedRetirementQuiesce)
- `ClassifyMemberBuildDelivery`(agent_identity: AgentIdentity, build_release_owed: Bool, registered: Bool)
- `ClassifyScheduledFlowRecovery`(run_id: RunId, status: Option<FlowRunStatus>, replay_safe: Bool)
- `ClassifyFlowStepAdmission`(run_id: RunId, step_id: StepId, target: AgentIdentity, deadline_elapsed: Bool, cancel_requested: Bool)

## Signals
- `ObserveRuntimeReady`(agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, runtime_epoch_id: Option<RuntimeEpochId>)
- `RetireMember`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, session_id: Option<SessionId>)
- `AdmitDestroyMemberRetire`(mob_id: MobId, agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, session_id: Option<SessionId>)
- `ObserveRuntimeRetired`(agent_runtime_id: AgentRuntimeId, fence_token: FenceToken)
- `ObserveMemberRetirementArchived`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, session_id: Option<SessionId>, disposal: MemberSessionDisposal, preserve_machine_topology: Bool)
- `ObserveRemoteMemberRetirementArchivedAndSupervisorRevoked`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, preserve_machine_topology: Bool)
- `ObserveDestroyMemberRetirementArchived`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, session_id: Option<SessionId>, disposal: MemberSessionDisposal)
- `ResolveRespawnTopologyRestore`(agent_identity: AgentIdentity, failed_peer_ids: Seq<RespawnTopologyPeerId>)
- `DestroyMob`(session_id: SessionId)
- `ObserveRuntimeDestroyed`(agent_runtime_id: AgentRuntimeId, fence_token: FenceToken)
- `RecoverRosterMember`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, profile_name: String, runtime_mode: SpawnPolicyRuntimeMode, external_addressable: Bool)
- `RecoverMemberSessionBinding`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, bridge_session_id: SessionId, replacing: Option<SessionId>)
- `RecoverSpawnedMemberPeerEndpoint`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, peer_endpoint: MemberPeerEndpoint)
- `RecoverMemberPeerEndpoint`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, bridge_session_id: SessionId, peer_endpoint: MemberPeerEndpoint)
- `RecoverRosterMemberReset`(agent_identity: AgentIdentity, previous_agent_runtime_id: AgentRuntimeId, previous_generation: Generation, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `RecoverRosterMemberRetiring`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, session_id: Option<SessionId>, host_id: Option<HostId>)
- `RecoverRosterMemberRetirementStarted`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, generation: Generation, releasing: Option<SessionId>, session_id: Option<SessionId>, retiring_peer_endpoint: Option<MemberPeerEndpoint>, preserve_machine_topology: Bool)
- `ObserveRespawnTopologyPreservationStarted`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `ObserveRespawnTopologyAbandoned`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `RecoverRemoteMemberRuntimeRetired`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `RecoverRemoteMemberSupervisorRevoked`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation)
- `RecoverRosterMemberRetired`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, generation: Generation, preserve_machine_topology: Bool, preservation_started: Bool, session_archived: Bool, hosted_incarnation: Bool)
- `ConvergeRecoveredRosterTopology`(edge: WiringEdge, a_identity: AgentIdentity, b_identity: AgentIdentity)
- `ConvergeRecoveredRespawnTopology`(agent_identity: AgentIdentity)
- `RecoverMemberKickoff`(member_id: AgentIdentity, phase: KickoffPhase, error: Option<String>)
- `RecoverObjectiveBinding`(member_id: AgentIdentity, objective_id: String)
- `RecoverFinalizedPlacedKickoff`(obligation: PlacedKickoffObligation, outcome_kind: PlacedKickoffOutcomeKind, outcome_error: Option<String>, closure_kind: PlacedKickoffClosureKind)
- `RecoverObjectiveConclusion`(member_id: AgentIdentity, objective_id: String, outcome: String)
- `RecoverRosterWiring`(edge: WiringEdge)
- `RecoverRosterUnwire`(edge: WiringEdge)
- `RecoverExternalPeerWiring`(key: ExternalPeerKey, edge: ExternalPeerEdge)
- `RecoverExternalPeerUnwire`(key: ExternalPeerKey)
- `RecoverSupervisorAuthority`(peer_id: PeerId, signing_key: PeerSigningKey, epoch: u64, protocol_version: SupervisorProtocolVersion, pending_operation_id: Option<String>, pending_peer_id: Option<PeerId>, pending_signing_key: Option<PeerSigningKey>, pending_epoch: Option<u64>, pending_protocol_version: Option<SupervisorProtocolVersion>, pending_accepted_peer_ids: Set<PeerId>, pending_member_target_names: Map<PeerId, String>, pending_member_target_addresses: Map<PeerId, String>)
- `RecoverHostBindRequest`(host_id: HostId, expected_endpoint: PeerAddress, binding_generation: u64, replacement: Bool)
- `RecoverHostBinding`(host_id: HostId, pubkey: PeerSigningKey, endpoint: PeerAddress, epoch: u64, binding_generation: u64, protocol_min: u64, protocol_max: u64, engine_version: String, durable_sessions: Bool, autonomous_members: Bool, hard_cancel_member: Bool, tracked_input_cancel: Bool, memory_store: Bool, mcp: Bool, resolvable_providers: Set<String>, approval_forwarding: Bool, live_endpoint: Option<LiveWsEndpointUrl>, member_work_orders: Bool)
- `RecoverHostBindingGenerationHighwater`(host_id: HostId, binding_generation: u64)
- `RecoverConfirmedHostBindingRevocation`(host_id: HostId, binding_generation: u64)
- `RecoverRemoteTurnDispatchSequence`(dispatch_sequence: u64)
- `RecoverPlacedCompletionDispatchSequence`(dispatch_sequence: u64)
- `RecoverPendingPlacedCompletion`(obligation: PlacedCompletionObligation, cancellation_requested: Bool)
- `RecoverResolvedPlacedCompletion`(obligation: PlacedCompletionObligation)
- `RecoverCompletedWithCleanupCustody`
- `RecoverOwnerBridgeSession`(bridge_session_id: SessionId, destroy_on_owner_archive: Bool, implicit_delegation_mob: Bool)
- `RecoverMemberRestoreFailure`(agent_identity: AgentIdentity, reason: String)
- `RecoverPendingPlacedSpawn`(spawn_id: PlacedSpawnId, agent_identity: AgentIdentity, generation: Generation, fence_token: FenceToken, host_id: HostId, host_binding_generation: u64, spec_digest: String, runtime_mode: SpawnPolicyRuntimeMode, provision_operation_id: String, operation_owner_session_id: SessionId)
- `RecoverCommittedPlacedSpawn`(spawn_id: PlacedSpawnId, agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, generation: Generation, fence_token: FenceToken, host_id: HostId, host_binding_generation: u64, member_session_id: SessionId, member_peer_endpoint: MemberPeerEndpoint, profile_name: String, runtime_mode: SpawnPolicyRuntimeMode, external_addressable: Bool, provision_operation_id: String, operation_owner_session_id: SessionId, member_work_orders: Bool)
- `RecoverPlacedCarrierCleanup`(obligation: PlacedCarrierCleanupObligation)
- `ClassifyMemberLiveMaterialization`(agent_identity: AgentIdentity, observation: MemberLiveMaterializationObservationKind, reason: String)
- `ResolveMemberRevivalSucceeded`(agent_identity: AgentIdentity, attempt: u64)
- `ResolveRecreatedMemberSessionSucceeded`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, bridge_session_id: SessionId, attempt: u64)
- `ResolveMemberRevivalFailed`(agent_identity: AgentIdentity, reason: String, attempt: u64)
- `AdmitDestroyCleanup`
- `AdmitDestroyStorageFinalizing`
- `MarkCompleted`
- `StartRun`
- `FinishRun`
- `BeginCleanup`
- `FinishCleanup`
- `InitializeOrchestrator`
- `BindCoordinator`
- `UnbindCoordinator`
- `StageSpawn`(agent_identity: AgentIdentity, session_id: SessionId)
- `CompleteSpawn`(agent_identity: AgentIdentity)
- `StartFlow`
- `CompleteFlow`
- `StopOrchestrator`
- `ResumeOrchestrator`
- `DestroyOrchestrator`
- `ForceCancelMember`
- `MemberPeerExposed`
- `MemberTerminalized`
- `OperationPeerTrusted`
- `PeerInputAdmitted`
- `CreateRun`
- `RecoverIdentityGenerationHighwater`(agent_identity: AgentIdentity, generation: Generation)
- `SealIdentityGenerationHighwater`
- `ResolveMemberRevivalHostRefused`(agent_identity: AgentIdentity, refusal_code: String, reason: String, attempt: u64)
- `RecoverMemberRestoreHostRefused`(agent_identity: AgentIdentity, refusal_code: String, reason: String)
- `ResolveMemberRevivalBound`(agent_identity: AgentIdentity, attempt: u64)
- `ResolveMemberRevivalRetryable`(agent_identity: AgentIdentity, attempt: u64, kind: MemberWakeRetryableKind)
- `AbandonMemberWake`(agent_identity: AgentIdentity, attempt: u64, kind: MemberWakeAbandonKind, reason: String)
- `ReleaseMemberMaterialization`(agent_runtime_id: Option<AgentRuntimeId>, fence_token: Option<FenceToken>, runtime_epoch_id: Option<RuntimeEpochId>, cause: MemberMaterializationLossCause)
- `ResolveWiringEdgeRealization`(edge: WiringEdge, realized: Bool)
- `ResolveExternalEdgeRealization`(edge: ExternalPeerEdge, realized: Bool)
- `ResolveMemberRevivalSessionCreated`(agent_identity: AgentIdentity, attempt: u64)
- `RecoverMemberSeatSession`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, unborn: Bool)
- `ExemptMemberFromDefinitionWiring`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId)
- `RecoverIdentityEntry`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, origin: IdentityEntryOrigin)
- `RecoverMemberRotationIntent`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, target: RotationTarget, session_id: SessionId, peer_endpoint: Option<MemberPeerEndpoint>, profile_name: String)
- `RecoverIdentityEntryRetiring`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId)
- `RecoverCreatedIdentityEntry`(agent_identity: AgentIdentity, presence: RecoveredPresence, last_session: Option<SessionId>)
- `SetOperatorInstruction`(slot: String, revision: u64, digest: String, body_bytes: u64, target_kind: InstructionTargetKind, target_profile: String, target_member: Option<AgentIdentity>)
- `RevokeOperatorInstruction`(slot: String, revision: u64)
- `RecoverOperatorInstruction`(slot: String, revision: u64, effect: InstructionEffect, digest: String, body_bytes: u64, target_kind: InstructionTargetKind, target_profile: String, target_member: Option<AgentIdentity>, generation: u64)
- `RecoverOperatorInstructionGenerationHighwater`(generation: u64)
- `PrepareMemberInstructionDelivery`(agent_identity: AgentIdentity)
- `RecordMemberInstructionTarget`(agent_identity: AgentIdentity, session_id: SessionId, generation: u64)
- `RefuseMemberInstructionTarget`(agent_identity: AgentIdentity, session_id: SessionId, generation: u64, block: MemberInstructionBlock)
- `ResolveMemberInstructionRelease`(agent_identity: AgentIdentity, session_id: SessionId, disposal: MemberSessionDisposal)
- `RecordMemberCustodyUnrestored`(agent_identity: AgentIdentity, restore: MemberCustodyRestoreKind, cause: MemberCustodyCauseKind)
- `ResolveMemberCustodyRestored`(agent_identity: AgentIdentity)
- `RecoverIdentityEntryAdopting`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId)
- `RecoverOwnedIdentityEdge`(edge: WiringEdge, owner: AgentIdentity)
- `RecoverRowlessCreatedEntry`(agent_identity: AgentIdentity)
- `EndIdentityLife`(agent_identity: AgentIdentity)
- `RecoverIdentityLifeResets`(resets: u64)
- `RecoverOwnerArchiveCleanupCleared`
- `RecoverMemberOperationOwnerEnded`(agent_identity: AgentIdentity)
- `RecoverMemberReleasedFromOperationOwner`(agent_identity: AgentIdentity)
- `RecoverMemberOperationOwnerEndNotApplied`(agent_identity: AgentIdentity)
- `RecoverMemberSeatBegan`(agent_identity: AgentIdentity)
- `BindMemberInstructionAttempt`(agent_identity: AgentIdentity, attempt: String)
- `AuthorizeMemberInstructionFeedback`(agent_identity: AgentIdentity, attempt: String, session_id: SessionId, generation: u64, mob_id: MobId, authority_mob_id: MobId, agent_runtime_id: AgentRuntimeId, member_generation: Generation, fence_token: FenceToken, host_id: Option<HostId>, binding_generation: Option<u64>)

## Effects
- `HoldMemberRunStarts`
- `ReleaseMemberRunStarts`
- `DefinitionEpochAdvanced`(previous_epoch: u64, epoch: u64)
- `RequestRuntimeBinding`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Option<Generation>, session_id: SessionId, attempt: Option<u64>)
- `SpawnProfileAuthorized`(agent_identity: AgentIdentity, profile_name: String, model: String, profile_material_digest: String, tool_config_digest: String, skills_digest: String, provider_params_digest: Option<String>, output_schema_digest: Option<String>, external_addressable: Bool, resolved_spec_digest: Option<String>)
- `RequestRuntimeIngress`(agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Option<Generation>, session_id: SessionId, work_id: WorkId, origin: WorkOrigin, content_attribution: WorkContentAttribution)
- `RequestPeerRuntimeIngress`(agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Option<Generation>, work_id: WorkId, origin: WorkOrigin, content_attribution: WorkContentAttribution)
- `SubmitWorkRejected`(agent_runtime_id: AgentRuntimeId, origin: WorkOrigin, reason: SubmitWorkRejectReasonKind, expected_fence_token: Option<FenceToken>, actual_fence_token: Option<FenceToken>)
- `CancelAllWorkRejected`(agent_runtime_id: AgentRuntimeId, reason: CancelAllWorkRejectReasonKind, expected_fence_token: Option<FenceToken>, actual_fence_token: Option<FenceToken>)
- `RequestRuntimeRetire`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, session_id: SessionId)
- `RequestRuntimeDestroy`(session_id: SessionId)
- `RuntimeBindingRefusalClassified`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, session_id: SessionId, refusal_code: String, reason: String)
- `RuntimeIngressRefusalClassified`(agent_runtime_id: AgentRuntimeId, session_id: SessionId, work_id: WorkId, origin: WorkOrigin, refusal_code: String, reason: String)
- `RuntimeRetireRefusalClassified`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, session_id: SessionId, refusal_code: String, reason: String)
- `PendingSpawnOperationOwnerAuthorized`(agent_identity: AgentIdentity, session_id: SessionId)
- `RequestSessionIngressDetachForMobDestroy`(mob_id: MobId, agent_runtime_id: AgentRuntimeId)
- `AppendLifecycleJournal`(kind: MobLifecycleJournalKind, agent_identity: Option<AgentIdentity>, agent_runtime_id: Option<AgentRuntimeId>, fence_token: Option<FenceToken>, generation: Option<Generation>, session_id: Option<SessionId>)
- `PersistPlacedCompletionLifecycleIntent`(intent: PlacedCompletionLifecycleIntentKind, active: Bool)
- `AppendOperatorActionProvenance`(tool_name: String, principal_token: OpaquePrincipalToken, caller_provenance: Option<MobToolCallerProvenance>, audit_invocation_id: Option<String>)
- `EmitMemberLifecycleNotice`(kind: MemberLifecycleKind)
- `EmitRunLifecycleNotice`
- `EmitFlowRunNotice`
- `AppendFailureLedger`
- `FlowTerminalized`
- `FlowRunTerminal`(run_id: RunId)
- `FlowRunNonTerminal`(run_id: RunId)
- `FlowStepTerminal`(run_id: RunId, step_id: StepId)
- `FlowStepNonTerminal`(run_id: RunId, step_id: StepId)
- `FlowFrameTerminalStatusClassified`(frame_id: FrameId, terminal_status: FrameStatus)
- `FlowFrameTerminalStatusUnavailable`(frame_id: FrameId)
- `FlowRunPublicResultClassified`(run_id: RunId, result: FlowRunPublicResultClassKind)
- `EscalateSupervisor`
- `NotifyCoordinator`
- `ExposePendingSpawn`
- `EmitMemberTerminalNotice`
- `AdmitPeerInput`
- `EmitProgressNote`
- `PersistKickoffUpdate`(member_id: AgentIdentity, phase: KickoffPhase)
- `PersistKickoffFailureUpdate`(member_id: AgentIdentity, phase: KickoffPhase, error: String)
- `EmitKickoffLifecycleNotice`(member_id: AgentIdentity, intent: KickoffIntent)
- `PersistObjectiveOwnerBinding`(owner_id: AgentIdentity, objective_id: String)
- `PersistObjectiveConclusion`(member_id: AgentIdentity, objective_id: String, outcome: String)
- `RequestKickoffQuiesce`(member_id: AgentIdentity)
- `RequestPendingSpawnQuiesceForDestroy`
- `MemberAdmissionProbed`(agent_identity: AgentIdentity, verdict: MemberAdmissionVerdictKind)
- `RespawnGenerationComputed`(agent_identity: AgentIdentity, next_generation: Generation)
- `StepOutputFaultClassified`(run_id: RunId, step_id: StepId, target_retry_key: String, disposition: StepFaultDispositionKind, terminal_cause: StepOutputFaultKind)
- `SupervisorEscalationRequested`(run_id: RunId, step_id: StepId, supervisor_identity: AgentIdentity, turn_timeout_ms: u64)
- `SupervisorEscalationFailed`(run_id: RunId, step_id: StepId, cause: SupervisorEscalationFailureCause)
- `TopologyEdgeVerdictResolved`(from_role: String, to_role: String, verdict: PolicyDecision)
- `TurnTimeoutDispositionClassified`(timed_out_run_id: RunId, disposition: TurnTimeoutDisposition)
- `MemberSpawnRequired`(agent_identity: AgentIdentity)
- `MemberRetainRequired`(agent_identity: AgentIdentity)
- `MemberRetireRequired`(agent_identity: AgentIdentity)
- `AutonomousShutdownMemberActionResolved`(action: AutonomousShutdownMemberActionKind, agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, generation: Generation, session_id: Option<SessionId>)
- `SpawnPolicyResolutionRecorded`(agent_identity: AgentIdentity, revision: u64, profile_name: Option<String>, runtime_mode: Option<SpawnPolicyRuntimeMode>)
- `OwnerBridgeSessionBound`(bridge_session_id: SessionId, destroy_on_owner_archive: Bool, implicit_delegation_mob: Bool)
- `RespawnTopologyRestoreResolved`(agent_identity: AgentIdentity, result: RespawnTopologyRestoreResultKind, failed_peer_ids: Seq<RespawnTopologyPeerId>)
- `MemberLiveMaterializationClassified`(agent_identity: AgentIdentity, observation: MemberLiveMaterializationObservationKind, verdict: MemberRevivalVerdictKind, reason: String, attempt: Option<u64>)
- `SpawnManyFailureClassified`(observation: MobSpawnManyFailureObservationKind, cause: MobSpawnManyFailureCauseKind)
- `MemberWaitClassified`(agent_identity: AgentIdentity, result: MemberWaitClassificationKind)
- `FlowDelegationEdgeAdmissionResolved`(from_role: String, to_role: String, admission: MobFlowDelegationEdgeAdmissionKind)
- `RemoteMemberRuntimeTerminalityClassified`(observed_state: MobRemoteMemberRuntimeObservedState, terminality: MobRemoteMemberRuntimeTerminality)
- `SpawnMemberAdmissionResolved`(admission: MobSpawnMemberAdmissionKind)
- `CurrentMobAdmissionResolved`(admission: MobCurrentMobAdmissionKind)
- `OwnedMemberAdmissionResolved`(admission: MobCurrentMobAdmissionKind)
- `SpawnToolAdmissionResolved`(admission: MobSpawnToolAdmissionKind)
- `CreateMobAdmissionResolved`(admission: MobCreateMobAdmissionKind)
- `ProfileMutationAdmissionResolved`(admission: MobProfileMutationAdmissionKind)
- `MemberOperationEligibilityResolved`(admission: MobMemberOperationEligibilityKind)
- `RetirePendingSpawnCancellationAuthorized`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, generation: Generation, pending_spawn_session_id: SessionId)
- `RetireCommittedIncarnationWithoutPendingSpawnResolved`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, generation: Generation)
- `RetireAbsentPendingSpawnPreservationResolved`(agent_identity: AgentIdentity)
- `BridgeRejectionRecoveryClassified`(rejection_cause: MobBridgeRejectionCause, recovery: MobBridgeRejectionRecovery)
- `PendingSupervisorAcceptanceClassified`(rejection_cause: MobBridgeRejectionCause, verdict: MobPendingSupervisorAcceptanceKind)
- `IdentityReconciliationClassified`(decision: IdentityReconcileDecision)
- `FrameSeedConfirmed`(frame_id: FrameId, disposition: MobFrameSeedDisposition)
- `WiringGraphChanged`(epoch: u64)
- `MemberSessionBindingChanged`(epoch: u64, agent_identity: AgentIdentity, old_session_id: Option<SessionId>, new_session_id: Option<SessionId>)
- `SessionProvisionOperationOwnerAuthorized`(agent_identity: AgentIdentity, session_id: SessionId)
- `MemberTrustWiringRequested`(edge: WiringEdge, a_peer_id: PeerId, b_peer_id: PeerId, a_endpoint: MemberPeerEndpoint, b_endpoint: MemberPeerEndpoint, epoch: u64)
- `MemberTrustUnwiringRequested`(edge: WiringEdge, a_peer_id: PeerId, b_peer_id: PeerId, epoch: u64)
- `WiringTrustRepairRequested`(edge: WiringEdge)
- `ExternalPeerTrustWiringRequested`(edge: ExternalPeerEdge, local_peer_id: PeerId, peer_id: PeerId, epoch: u64)
- `ExternalPeerTrustUnwiringRequested`(edge: ExternalPeerEdge, local_peer_id: PeerId, peer_id: PeerId, epoch: u64)
- `ExternalPeerTrustRepairRequested`(edge: ExternalPeerEdge, local_peer_id: PeerId, peer_id: PeerId, epoch: u64)
- `MemberPeerRegistered`(agent_identity: AgentIdentity, peer_id: PeerId)
- `MemberPeerRebindAuthorized`(agent_identity: AgentIdentity, peer_id: PeerId, peer_endpoint: MemberPeerEndpoint)
- `MemberPeerOverlayAuthorized`(agent_identity: AgentIdentity, peer_id: PeerId, peer_overlay_endpoints: Set<MemberPeerEndpoint>, epoch: u64)
- `ExternalPeerReciprocalTrustRequested`(key: ExternalPeerKey, edge: ExternalPeerEdge, peer_id: PeerId, peer_endpoint: MemberPeerEndpoint, epoch: u64)
- `PersistSupervisorAuthority`(peer_id: PeerId, signing_key: PeerSigningKey, epoch: u64, protocol_version: SupervisorProtocolVersion, pending_operation_id: Option<String>, pending_peer_id: Option<PeerId>, pending_signing_key: Option<PeerSigningKey>, pending_epoch: Option<u64>, pending_protocol_version: Option<SupervisorProtocolVersion>, pending_accepted_peer_ids: Set<PeerId>, pending_member_target_names: Map<PeerId, String>, pending_member_target_addresses: Map<PeerId, String>)
- `DeleteSupervisorAuthority`(peer_id: PeerId, signing_key: PeerSigningKey, epoch: u64, protocol_version: SupervisorProtocolVersion)
- `EmitWiringLifecycleNotice`(kind: WiringLifecycleKind, edge: WiringEdge)
- `EmitExternalPeerWiringLifecycleNotice`(kind: WiringLifecycleKind, edge: ExternalPeerEdge)
- `AuthorizeAgentEventSubscription`(agent_identity: AgentIdentity, session_id: SessionId)
- `RejectAgentEventSubscription`(agent_identity: AgentIdentity, reason: EventSubscriptionRejectReasonKind)
- `AuthorizeAllAgentEventSubscription`(session_bound_runtimes: Set<AgentRuntimeId>, external_members: Set<AgentIdentity>)
- `RejectAllAgentEventSubscription`(reason: EventSubscriptionRejectReasonKind)
- `AuthorizeMobEventRouter`(initial_cursor: u64, channel_capacity: u64, poll_interval_ms: u64, session_bound_runtimes: Set<AgentRuntimeId>)
- `AuthorizeMobEventRouterMemberSubscription`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, fence_token: FenceToken, session_id: SessionId)
- `AuthorizeMobEventRouterMemberRemoval`(agent_identity: AgentIdentity)
- `AuthorizeStructuralEventSubscription`(after_cursor: u64, explicit_after_cursor: Bool, batch_limit: u64, channel_capacity: u64)
- `RejectStructuralEventSubscription`(after_cursor: u64, latest_cursor: u64)
- `AuthorizeStrictEventPoll`(after_cursor: u64, limit: u64)
- `RejectStrictEventPoll`(after_cursor: u64, latest_cursor: u64)
- `WorkIntentRecorded`(intent_id: WorkIntentId, status: MobCoordinationWorkIntentStatus, revision: u64, resource_tokens: Set<CoordinationResourceRef>, expires_at_ms: Option<u64>, event_kind: MobCoordinationEventKind, sequence: u64)
- `ResourceClaimRecorded`(claim_id: ResourceClaimId, kind: MobCoordinationResourceClaimKind, status: MobCoordinationResourceClaimStatus, revision: u64, resource_tokens: Set<CoordinationResourceRef>, expires_at_ms: Option<u64>, event_kind: MobCoordinationEventKind, sequence: u64)
- `WorkIntentStatusChanged`(intent_id: WorkIntentId, status: MobCoordinationWorkIntentStatus, revision: u64, event_kind: MobCoordinationEventKind, sequence: u64)
- `ResourceClaimStatusChanged`(claim_id: ResourceClaimId, status: MobCoordinationResourceClaimStatus, revision: u64, event_kind: MobCoordinationEventKind, sequence: u64)
- `ResourceClaimOverlapObserved`(claim_id: ResourceClaimId, overlap_ids: Seq<ResourceClaimId>, event_kind: MobCoordinationEventKind, sequence: u64)
- `AdaptiveRunInitialized`(adaptive_run_id: AdaptiveRunId)
- `AdaptivePlanningDecisionRecorded`(adaptive_run_id: AdaptiveRunId, decision_kind: AdaptiveDecisionKind)
- `AdaptivePlanRejected`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId)
- `AdaptiveLayerAdmissionResolved`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, admission: AdaptiveLayerAdmissionKind)
- `AdaptiveLayerProvisioned`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64)
- `AdaptiveLayerRunStarted`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, attempt: u64, child_run_id: RunId)
- `AdaptiveLayerTerminalIngested`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, result_class: FlowRunPublicResultClassKind)
- `AdaptiveLayerSetupFaultRecorded`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, fault: AdaptiveLayerSetupFaultKind)
- `AdaptiveLayerInterrupted`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId)
- `AdaptiveLayerResultValidated`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, result_digest: String)
- `AdaptiveLayerResultInvalid`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId)
- `AdaptiveLayerCleanupObserved`(adaptive_run_id: AdaptiveRunId, layer_id: AdaptiveLayerId, disposition: AdaptiveLayerDispositionKind)
- `AdaptiveCleanupResolved`(adaptive_run_id: AdaptiveRunId)
- `AdaptiveBodyEvidenceMissing`(adaptive_run_id: AdaptiveRunId, missing_digest: String)
- `AdaptiveRunTerminalized`(adaptive_run_id: AdaptiveRunId, reason: AdaptiveStopReason)
- `RequestHostBind`(host_id: HostId, endpoint: PeerAddress, binding_generation: u64)
- `HostRegistered`(host_id: HostId, epoch: u64, binding_generation: u64)
- `HostReboundRecorded`(host_id: HostId, epoch: u64, binding_generation: u64)
- `HostCapabilitiesRefreshed`(host_id: HostId, epoch: u64, binding_generation: u64)
- `HostRevoked`(host_id: HostId, binding_generation: u64)
- `PersistPendingPlacedSpawn`(spawn_id: PlacedSpawnId, agent_identity: AgentIdentity, generation: Generation, fence_token: FenceToken, host: HostId, host_binding_generation: u64, spec_digest: String, effective_profile_override_present: Bool, effective_model_override_present: Bool, provision_operation_id: String, operation_owner_session_id: SessionId)
- `RequestMemberMaterialization`(spawn_id: PlacedSpawnId, agent_identity: AgentIdentity, generation: Generation, fence_token: FenceToken, spec_digest: String, host: HostId, host_binding_generation: u64, provision_operation_id: String, operation_owner_session_id: SessionId)
- `CommitPlacedSpawnCarrier`(spawn_id: PlacedSpawnId, agent_identity: AgentIdentity, generation: Generation, fence_token: FenceToken, host: HostId, host_binding_generation: u64, spec_digest: String, member_session_id: SessionId, member_peer_endpoint: MemberPeerEndpoint, ack_engine_version: String, provision_operation_id: String, operation_owner_session_id: SessionId)
- `PromoteCommittedPlacedSpawnCarrierBinding`(spawn_id: PlacedSpawnId, agent_identity: AgentIdentity, generation: Generation, fence_token: FenceToken, host: HostId, expected_host_binding_generation: u64, host_binding_generation: u64)
- `PlacedCarrierCleanupRequested`(obligation: PlacedCarrierCleanupObligation)
- `PlacedCarrierCleanupAuthorized`(obligation: PlacedCarrierCleanupObligation)
- `PlacedCarrierCleanupResolved`(obligation: PlacedCarrierCleanupObligation)
- `RequestMemberRelease`(agent_identity: AgentIdentity, generation: Generation, fence_token: FenceToken, host: HostId)
- `RouteInstallRequested`(obligation: RouteInstallObligation)
- `ExternalRouteInstallRequested`(obligation: ExternalRouteObligation)
- `MemberOperatorAdmitted`(agent_identity: AgentIdentity, request_id: String)
- `MemberOperatorRejected`(agent_identity: AgentIdentity, request_id: String, cause: MemberOperatorRejectKind)
- `FlowStepDispatchClassified`(run_id: RunId, step_id: StepId, target: AgentIdentity, dispatch: FlowStepDispatchKind)
- `AuthorizeExternalAgentEventSubscription`(agent_identity: AgentIdentity, host: HostId)
- `GrantRecorded`(principal: PrincipalId, scopes: Set<ControlScope>, expires_at_ms: Option<u64>)
- `GrantRevoked`(principal: PrincipalId, revoked: Set<ControlScope>, remaining: Set<ControlScope>)
- `ExplicitResumeMemberOutcomeClassified`(attempt: ResumeAttemptId, agent_identity: AgentIdentity, binding: ResumeMemberBinding, disposition: ResumeMemberOutcomeDisposition)
- `ExplicitResumeFinished`(attempt: ResumeAttemptId, cancelled: Bool)
- `RetireAtScopeResolved`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, verdict: RetireAtScopeVerdictKind, expected_fence_token: Option<FenceToken>, actual_fence_token: Option<FenceToken>, current_session_id: Option<SessionId>)
- `MaterializeMember`(agent_identity: AgentIdentity, cause: MemberWakeCause, attempt: u64)
- `VerifyMember`(agent_identity: AgentIdentity)
- `BootMaterializationPlanned`(agent_identity: AgentIdentity, verdict: BootMaterializationKind, attempt: Option<u64>)
- `MemberWakeClassified`(agent_identity: AgentIdentity, cause: MemberWakeCause, verdict: MemberWakeVerdictKind, refusal: Option<MemberWakeRefusalKind>, attempt: Option<u64>, session_id: Option<SessionId>)
- `MemberWakeFeedbackResolved`(agent_identity: AgentIdentity, attempt: u64, verdict: MemberWakeFeedbackVerdict)
- `MemberWakesAbandoned`(cause: MemberWakeAbandonCause)
- `RotationSessionsAbandoned`(rotations: Map<AgentIdentity, SessionId>)
- `CloseMemberPeerIngress`(reason: MemberWakeRefusalKind)
- `ReopenMemberPeerIngress`
- `PublishWakeRoute`(agent_identity: AgentIdentity)
- `RetractWakeRoute`(agent_identity: AgentIdentity)
- `RebuildWakeRoutes`
- `PeerNoticeClassified`(recipient: AgentIdentity, sender: AgentIdentity, notice_class: PeerInputClass, disposition: PeerNoticeDisposition)
- `MemberMaterializationReleased`(agent_runtime_id: Option<AgentRuntimeId>, cause: MemberMaterializationLossCause, outcome: MemberMaterializationReleaseOutcome)
- `MemberReleaseClassified`(agent_identity: AgentIdentity, verdict: MemberReleaseVerdict)
- `RuntimeBindingRefusalStale`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, session_id: SessionId, attempt: Option<u64>)
- `OwedMemberWakesRecorded`
- `OwedEdgeRepairsRecorded`
- `PersistMemberSeatSessionBorn`(agent_identity: AgentIdentity, agent_runtime_id: AgentRuntimeId, session_id: SessionId)
- `LegacyIdentityEntryAdoptionResolved`(agent_identity: AgentIdentity, verdict: LegacyIdentityEntryAdoptionKind)
- `AgentLaneMemberAdmissionResolved`(agent_identity: AgentIdentity, admission: AgentLaneMemberAdmissionKind)
- `RespawnRefused`(agent_identity: AgentIdentity, reason: RespawnRefusalReason)
- `IdentityEntryDeclared`(agent_identity: AgentIdentity, verdict: IdentityEntryVerdict, archived_session: Option<SessionId>, would_be: Option<IdentityEntryVerdict>)
- `DeclaredRosterSealed`(verdict: DeclaredRosterSealVerdict)
- `ArchivedSessionForgotten`(agent_identity: AgentIdentity, session_id: SessionId, reason: ArchivedSessionForgetReason)
- `ExplicitResumeMemberHeld`(agent_identity: AgentIdentity, cause: HostPreparationCause)
- `DeclaredApplyOpenResolved`(verdict: DeclaredApplyOpenVerdict)
- `OperatorInstructionCommitted`(slot: String, revision: u64, effect: InstructionEffect, generation: u64)
- `OperatorInstructionDuplicate`(slot: String, revision: u64, generation: u64)
- `OperatorInstructionRefused`(slot: String, refusal: OperatorInstructionRefusal, current_revision: Option<u64>)
- `MemberInstructionDeliveryPrepared`(agent_identity: AgentIdentity, session_id: SessionId, generation: u64)
- `MemberInstructionDeliveryDeferred`(agent_identity: AgentIdentity, reason: MemberInstructionDeferReason)
- `MemberInstructionTargetRecorded`(agent_identity: AgentIdentity, session_id: SessionId, generation: u64)
- `MemberInstructionTargetBlocked`(agent_identity: AgentIdentity, generation: u64, block: MemberInstructionBlock)
- `MemberInstructionReleaseAuthorized`(agent_identity: AgentIdentity, session_id: SessionId)
- `MemberInstructionReleaseNotNeeded`(agent_identity: AgentIdentity)
- `IdentityChangeAdmissionResolved`(verdict: IdentityChangeAdmissionKind)
- `CreatedIdentityEntryRecorded`(agent_identity: AgentIdentity, verdict: CreatedIdentityRecordVerdict)
- `IdentityEntryChangeResolved`(agent_identity: AgentIdentity, verdict: IdentityEntryChangeVerdict)
- `PreparationConstructionResolved`(agent_identity: AgentIdentity, attempt: u64, verdict: PreparationConstructionVerdict, held_attempt: Option<u64>, activating_attempt: Option<u64>)
- `PreparationSettleResolved`(agent_identity: AgentIdentity, verdict: PreparationSettleVerdict, held_attempt: Option<u64>, activating_attempt: Option<u64>)
- `PreparationConstructionEnded`(agent_identity: AgentIdentity, attempt: u64, verdict: ConstructionEndVerdict)
- `IdentityEntryUnlisted`(agent_identity: AgentIdentity, verdict: UnlistEntryVerdict)
- `IdentityEntryTakenOver`(agent_identity: AgentIdentity, verdict: HostAdoptionEntryVerdict)
- `MemberBuildPreparationRetryArmed`(agent_identity: AgentIdentity)
- `OwnedIdentityEdgeDeclared`(edge: WiringEdge, verdict: OwnedEdgeDeclareVerdict)
- `OwnedIdentityEdgeEnded`(edge: WiringEdge, cause: OwnedEdgeEndCause, verdict: OwnedEdgeEndVerdict)
- `MemberUnwireAdmissionResolved`(edge: WiringEdge, verdict: MemberUnwireAdmission)
- `IdentityAdoptionResolved`(agent_identity: AgentIdentity, verdict: IdentityAdoptionVerdict, reason: Option<IdentityNotAdoptableReason>)
- `IdentityRowsPurgeResolved`(verdict: IdentityRowsPurgeVerdict)
- `IdentityRecordImportResolved`(agent_identity: AgentIdentity, verdict: IdentityImportVerdict)
- `OwnedEdgeRealizationResolved`(edge: WiringEdge, verdict: OwnedEdgeRealization)
- `OwnedIdentityEdgeRestored`(edge: WiringEdge, verdict: OwnedEdgeRestoreVerdict)
- `IdentityEnded`(agent_identity: AgentIdentity)
- `DeclaredRosterSealRefused`
- `MemberDispatchAdmissionResolved`(lineage: MemberDispatchAdmissionLineage, host_answer: MemberDispatchAdmissionHostAnswer, verdict: MemberDispatchAdmissionVerdict)
- `ExternalPeerReciprocalTrustRemovalRequested`(key: ExternalPeerKey, edge: ExternalPeerEdge, peer_id: PeerId, epoch: u64)
- `PeerWakeAdmissionResolved`(agent_identity: AgentIdentity, signer_peer_id: PeerId, linked: Bool)
- `OwnerArchiveCleanupCleared`
- `MemberOperationOwnerEndedMarked`(agent_identity: AgentIdentity)
- `MemberOperationOwnerEndedUnmarked`(agent_identity: AgentIdentity)
- `MemberReleasedFromOperationOwner`(agent_identity: AgentIdentity)
- `SessionProvisionOperationOwnerEnded`(agent_identity: AgentIdentity, session_id: SessionId)
- `MemberLiveMaterializationOperationOwnerEnded`(agent_identity: AgentIdentity, observation: MemberLiveMaterializationObservationKind, reason: String)
- `MemberWakeRefusedOperationOwnerEnded`(agent_identity: AgentIdentity, cause: MemberWakeCause)
- `ExplicitResumeMemberOperationOwnerEnded`(agent_identity: AgentIdentity)
- `SpawnMemberWorkOrdersNotDeclared`(agent_identity: AgentIdentity, host_id: HostId)
- `MemberBuildDeliveryClassified`(agent_identity: AgentIdentity, release_pending: Bool)
- `ObserveScheduledFlow`(run_id: RunId)
- `RedriveScheduledFlow`(run_id: RunId)
- `DeferScheduledFlow`(run_id: RunId)
- `MemberInstructionFeedbackAuthorized`(agent_identity: AgentIdentity, session_id: SessionId, generation: u64)
- `FlowStepAdmissionClassified`(run_id: RunId, step_id: StepId, target: AgentIdentity, admission: FlowStepAdmissionKind)

## Helpers
- `work_member_stands`(destroying: Bool, destroyed: Bool, placements: Map<AgentIdentity, HostId>, remote_orders: Set<AgentIdentity>, sessions: Map<AgentIdentity, SessionId>, bindings: Map<AgentIdentity, AgentRuntimeId>, generations: Map<AgentIdentity, Generation>, failures: Map<AgentIdentity, String>, markers: Map<AgentRuntimeId, MobMemberState>, detaching: Set<AgentRuntimeId>, live: Set<AgentRuntimeId>, member: AgentIdentity, runtime: AgentRuntimeId, generation: Generation) -> `Bool`
- `mob_machine_placed_carrier_binding_active`(member_placement: Map<AgentIdentity, HostId>, current_binding_generations: Map<AgentIdentity, u64>, host_bind_phase: Map<HostId, HostBindPhase>, host_binding_generations: Map<HostId, u64>, agent_identity: AgentIdentity) -> `Bool`
- `mob_machine_placed_carrier_binding_confirmed_revoked`(member_placement: Map<AgentIdentity, HostId>, current_binding_generations: Map<AgentIdentity, u64>, host_bind_phase: Map<HostId, HostBindPhase>, confirmed_revocations: Set<HostBindingGenerationTombstone>, agent_identity: AgentIdentity) -> `Bool`
- `identity_reconcile_decision`(intent: IdentityAuthorityCondition, lease: IdentityLeaseCondition, replacement: IdentityReplacementCondition, external_binding_required: Bool, initial_delivery_required: Bool, session_creation_receipt: IdentityReceiptCondition, retirement_receipt: IdentityReceiptCondition, session: IdentitySessionCondition, runtime: IdentityResourceCondition, member: IdentityResourceCondition, external_binding_receipt: IdentityReceiptCondition, external_trust: IdentityExternalTrustCondition, external_ceremony: IdentityExternalCeremonyCondition, initial_delivery_receipt: IdentityReceiptCondition, initial_delivery: IdentityInitialDeliveryCondition, wiring: IdentityResourceCondition) -> `IdentityReconcileDecision`
- `legacy_adoption_verdict`(is_entry: Bool, declared_entry: Bool, name_reserved: Bool, seated: Bool, observation_current: Bool, durable_identity_marker: Bool, own_identity_label: Bool, listed: Bool, intent_row: Bool, hosted: Bool, session_bound: Bool, retiring: Bool) -> `LegacyIdentityEntryAdoptionKind`
- `identity_entry_verdict`(composition_authoritative: Bool, intent_managed: Bool, worker_holds_name: Bool, lifecycle_in_flight: Bool, seated: Bool, ever_created: Bool, placement: EntryPlacementKind, held_creation: Bool, profile_matches: Bool, migration_declared_from_current: Bool, session_memory_only: Bool, mode_matches: Bool, resume_role_moved: Bool, migration_declared_from_resume_role: Bool, preparation_required: Bool, record_only: Bool) -> `IdentityEntryVerdict`
- `identity_change_admission`(composition_authoritative: Bool, receipt: IdentityChangeReceiptKind, rows_purged: Bool, changes_held: Bool, consent: IdentityChangeConsentKind, permit_binds: Bool, permit_admits: Bool, host_operator: Bool, grant_current: Bool, spec_current: Bool) -> `IdentityChangeAdmissionKind`
- `created_identity_record_verdict`(composition_authoritative: Bool, changes_held: Bool, name_unreadable: Bool, name_tombstoned: Bool, held_by_identity: Bool, held_by_worker: Bool) -> `CreatedIdentityRecordVerdict`
- `identity_entry_change_verdict`(kind: IdentityEntryChangeKind, composition_authoritative: Bool, changes_held: Bool, name_unreadable: Bool, name_tombstoned: Bool, entry_recorded: Bool, entry_store_owned: Bool, in_flight: Bool, seated: Bool, archived: Bool, preparation_pending: Bool) -> `IdentityEntryChangeVerdict`
- `identity_adoption_verdict`(source: IdentityAdoptionSource, composition_authoritative: Bool, changes_held: Bool, declared_apply_open: Bool, name_unreadable: Bool, name_tombstoned: Bool, origin_declared: Bool, origin_created: Bool, seated: Bool, generation_current: Bool, unsettled: Bool, placed: Bool, session_bound: Bool, seat_owed: Bool, spawn_overridden: Bool) -> `IdentityAdoptionVerdict`
- `identity_not_adoptable_reason`(source: IdentityAdoptionSource, origin_declared: Bool, origin_created: Bool, seated: Bool, placed: Bool, session_bound: Bool, hosted_on_first_use: Bool, held_creation: Bool) -> `IdentityNotAdoptableReason`
- `identity_rows_purge_verdict`(composition_authoritative: Bool, receipt: IdentityChangeReceiptKind, rows_purged: Bool, host_operator: Bool, changes_held: Bool, rows_present: Bool) -> `IdentityRowsPurgeVerdict`
- `identity_import_verdict`(kind: ImportedRecordKind, adopted_from_roster: Bool, row: ImportedRowState, composition_authoritative: Bool, changes_held: Bool, rows_purged: Bool, unsettled: Bool, rowless: Bool, origin_declared: Bool, origin_created: Bool, name_reserved: Bool, seated: Bool, placed: Bool, session_bound: Bool, seat_owed: Bool, session_matches: Bool) -> `IdentityImportVerdict`
- `owned_edge_in_force`(owned: Bool, a_is_an_entry: Bool, b_is_an_entry: Bool) -> `Bool`
- `owned_edge_out_of_force`(owned: Bool, a_is_an_entry: Bool, b_is_an_entry: Bool) -> `Bool`
- `created_entry_cause`(preparation_required: Bool, placement: EntryPlacementKind, held_creation: Bool) -> `UnseatedEntryCause`
- `unlist_entry_verdict`(composition_authoritative: Bool, declared_entry: Bool, in_flight: Bool, seated: Bool) -> `UnlistEntryVerdict`
- `host_adoption_entry_verdict`(composition_authoritative: Bool, declared_entry: Bool, in_flight: Bool, seated: Bool) -> `HostAdoptionEntryVerdict`
- `preparation_construction_verdict`(composition_authoritative: Bool, preparation_pending: Bool, constructed: Bool, construction_open: Bool) -> `PreparationConstructionVerdict`
- `preparation_settle_verdict`(composition_authoritative: Bool, preparation_pending: Bool, constructed: Bool, attempt_named: Bool, names_held_attempt: Bool, names_activating_attempt: Bool, construction_open: Bool, before_deadline: Bool, binding_matches: Bool) -> `PreparationSettleVerdict`
- `construction_end_verdict`(names_held_attempt: Bool, names_activating_attempt: Bool, end: ConstructionEndKind) -> `ConstructionEndVerdict`
- `member_wake_refusal`(member_present: Bool, session_bound: Bool, placed: Bool, broken: Bool, retiring: Bool, mob_admitting: Bool, composition_authoritative: Bool, origin_open: Bool, host_pending: Bool, input_class: PeerInputClass, sender_waking: Bool, observed_missing: Bool, phase: Option<MemberMaterializationPhase>) -> `Option<MemberWakeRefusalKind>`
- `member_may_be_woken`(released_refusal: Option<MemberWakeRefusalKind>, phase: Option<MemberMaterializationPhase>, observed_missing: Bool, owner_ended: Bool, released_from_owner: Bool) -> `Bool`
- `member_boot_materialization`(policy: MemberRestorePolicyKind, composition_authoritative: Bool, host_pending: Bool, origin_open: Bool, obligation: MemberRecoveryObligationKind, kickoff_pending: Bool, network_transport: Bool, orchestrator_notified: Bool, has_durable_endpoint: Bool, host_required: Bool, session_unborn: Bool, owner_ended: Bool) -> `BootMaterializationKind`
- `peer_notice_disposition`(recipient_phase: Option<MemberMaterializationPhase>, sender_phase: Option<MemberMaterializationPhase>, notice_class: PeerInputClass) -> `PeerNoticeDisposition`
- `member_registration_releasable`(residency: Option<MemberMaterializationPhase>, placed: Bool, sealed: Bool, has_endpoint: Bool, epoch_recorded: Bool, wired_to_placed: Bool) -> `Bool`
- `member_release_verdict`(seated: Bool, placed: Bool, residency: Option<MemberMaterializationPhase>, releasable: Bool, wired_to_placed: Bool, has_dependents_for_edit: Bool) -> `MemberReleaseVerdict`
- `operator_instruction_target_applies`(kind: InstructionTargetKind, profile: String, member: Option<AgentIdentity>, member_profile: Option<String>, agent_identity: AgentIdentity, lineage_root: Option<AgentIdentity>) -> `Bool`
- `operator_instruction_write_well_formed`(revision: u64, digest: String, kind: InstructionTargetKind, profile: String, member: Option<AgentIdentity>) -> `Bool`

## Command Plans
### `AuthorizedMobSpawnStart`
- Authority: `PendingSpawnOperationOwnerAuthorized`
- Source Inputs: `CancelPendingSpawn`
- Source Signals: `StageSpawn`, `CompleteSpawn`
- Transitions: `StageSpawnRunning`, `CompleteSpawnRunning`, `CompleteSpawnStopped`, `CompleteSpawnLateArrivalRunning`, `CompleteSpawnLateArrivalStopped`, `CompleteSpawnLateArrivalCompleted`, `CompleteSpawnDestroyed`, `CancelPendingSpawnPresentRunning`, `CancelPendingSpawnPresentStopped`, `CancelPendingSpawnPresentCompleted`, `CancelPendingSpawnAbsentRunning`, `CancelPendingSpawnAbsentStopped`, `CancelPendingSpawnAbsentCompleted`, `CancelPendingSpawnDestroyed`
- Guard Expansion:
  - `StageSpawnRunning`: `lifecycle_origin_open`, `pending_identity_unused`
  - `CompleteSpawnRunning`: `pending_spawns_present`, `pending_identity_present`
  - `CompleteSpawnStopped`: `pending_spawns_present`, `pending_identity_present`
  - `CompleteSpawnLateArrivalRunning`: `pending_identity_absent`
  - `CompleteSpawnLateArrivalStopped`: `pending_identity_absent`
  - `CompleteSpawnLateArrivalCompleted`: `pending_identity_absent`
  - `CompleteSpawnDestroyed`: `<none>`
  - `CancelPendingSpawnPresentRunning`: `pending_spawns_present`, `pending_identity_present`
  - `CancelPendingSpawnPresentStopped`: `pending_spawns_present`, `pending_identity_present`
  - `CancelPendingSpawnPresentCompleted`: `pending_spawns_present`, `pending_identity_present`
  - `CancelPendingSpawnAbsentRunning`: `pending_identity_absent`
  - `CancelPendingSpawnAbsentStopped`: `pending_identity_absent`
  - `CancelPendingSpawnAbsentCompleted`: `pending_identity_absent`
  - `CancelPendingSpawnDestroyed`: `<none>`
- Command Effects: `PendingSpawnOperationOwnerAuthorized`, `ExposePendingSpawn`, `EmitMemberLifecycleNotice`
- Effect Closure:
  - `PendingSpawnOperationOwnerAuthorized` via `PendingSpawnOperationOwnerAuthorized` (LocalPendingSpawnOwner) states: `Authorized`, `Attempted`, `Realized`, `Failed`, `Cancelled`, `Abandoned`
  - `EmitMemberLifecycleNotice` via `CompleteSpawn` (LocalSpawnCompletion) states: `Authorized`, `Attempted`, `Realized`, `Failed`, `Cancelled`, `Abandoned`
- Emitted By Transitions: `EmitMemberLifecycleNotice`, `ExposePendingSpawn`, `HoldMemberRunStarts`, `PendingSpawnOperationOwnerAuthorized`

### `CanStartSpawn`
- Authority: `CanStartSpawn`
- Source Signals: `StageSpawn`
- Transitions: `StageSpawnRunning`
- Guard Expansion:
  - `StageSpawnRunning`: `lifecycle_origin_open`, `pending_identity_unused`
- Command Effects: `PendingSpawnOperationOwnerAuthorized`
- Effect Closure:
  - `PendingSpawnOperationOwnerAuthorized` via `CanStartSpawn` (LocalPendingSpawnOwner) states: `Authorized`, `Attempted`, `Realized`, `Failed`, `Cancelled`, `Abandoned`
- Emitted By Transitions: `ExposePendingSpawn`, `PendingSpawnOperationOwnerAuthorized`

### `SpawnStarted`
- Authority: `SpawnStarted`
- Source Signals: `StageSpawn`
- Transitions: `StageSpawnRunning`
- Guard Expansion:
  - `StageSpawnRunning`: `lifecycle_origin_open`, `pending_identity_unused`
- Command Effects: `ExposePendingSpawn`
- Effect Closure:
  - `ExposePendingSpawn` via `SpawnStarted` (LocalSpawnStarted) states: `Authorized`, `Attempted`, `Realized`, `Failed`, `Cancelled`, `Abandoned`
- Emitted By Transitions: `ExposePendingSpawn`, `PendingSpawnOperationOwnerAuthorized`

### `SpawnEffect`
- Authority: `SpawnEffect`
- Source Inputs: `CancelPendingSpawn`
- Source Signals: `CompleteSpawn`
- Transitions: `StageSpawnRunning`, `CompleteSpawnRunning`, `CompleteSpawnStopped`, `CompleteSpawnLateArrivalRunning`, `CompleteSpawnLateArrivalStopped`, `CompleteSpawnLateArrivalCompleted`, `CompleteSpawnDestroyed`, `CancelPendingSpawnPresentRunning`, `CancelPendingSpawnPresentStopped`, `CancelPendingSpawnPresentCompleted`, `CancelPendingSpawnAbsentRunning`, `CancelPendingSpawnAbsentStopped`, `CancelPendingSpawnAbsentCompleted`, `CancelPendingSpawnDestroyed`
- Guard Expansion:
  - `StageSpawnRunning`: `lifecycle_origin_open`, `pending_identity_unused`
  - `CompleteSpawnRunning`: `pending_spawns_present`, `pending_identity_present`
  - `CompleteSpawnStopped`: `pending_spawns_present`, `pending_identity_present`
  - `CompleteSpawnLateArrivalRunning`: `pending_identity_absent`
  - `CompleteSpawnLateArrivalStopped`: `pending_identity_absent`
  - `CompleteSpawnLateArrivalCompleted`: `pending_identity_absent`
  - `CompleteSpawnDestroyed`: `<none>`
  - `CancelPendingSpawnPresentRunning`: `pending_spawns_present`, `pending_identity_present`
  - `CancelPendingSpawnPresentStopped`: `pending_spawns_present`, `pending_identity_present`
  - `CancelPendingSpawnPresentCompleted`: `pending_spawns_present`, `pending_identity_present`
  - `CancelPendingSpawnAbsentRunning`: `pending_identity_absent`
  - `CancelPendingSpawnAbsentStopped`: `pending_identity_absent`
  - `CancelPendingSpawnAbsentCompleted`: `pending_identity_absent`
  - `CancelPendingSpawnDestroyed`: `<none>`
- Command Effects: `EmitMemberLifecycleNotice`
- Effect Closure:
  - `EmitMemberLifecycleNotice` via `SpawnEffect` (LocalSpawnCompletion) states: `Authorized`, `Attempted`, `Realized`, `Failed`, `Cancelled`, `Abandoned`
- Emitted By Transitions: `EmitMemberLifecycleNotice`, `ExposePendingSpawn`, `HoldMemberRunStarts`, `PendingSpawnOperationOwnerAuthorized`

### `FailSpawn`
- Authority: `FailSpawn`
- Source Inputs: `CancelPendingSpawn`
- Transitions: `CancelPendingSpawnPresentRunning`, `CancelPendingSpawnPresentStopped`, `CancelPendingSpawnPresentCompleted`, `CancelPendingSpawnAbsentRunning`, `CancelPendingSpawnAbsentStopped`, `CancelPendingSpawnAbsentCompleted`, `CancelPendingSpawnDestroyed`
- Guard Expansion:
  - `CancelPendingSpawnPresentRunning`: `pending_spawns_present`, `pending_identity_present`
  - `CancelPendingSpawnPresentStopped`: `pending_spawns_present`, `pending_identity_present`
  - `CancelPendingSpawnPresentCompleted`: `pending_spawns_present`, `pending_identity_present`
  - `CancelPendingSpawnAbsentRunning`: `pending_identity_absent`
  - `CancelPendingSpawnAbsentStopped`: `pending_identity_absent`
  - `CancelPendingSpawnAbsentCompleted`: `pending_identity_absent`
  - `CancelPendingSpawnDestroyed`: `<none>`
- Command Effects: `EmitMemberLifecycleNotice`
- Effect Closure:
  - `EmitMemberLifecycleNotice` via `FailSpawn` (LocalSpawnFailure) states: `Authorized`, `Attempted`, `Realized`, `Failed`, `Cancelled`, `Abandoned`

## Invariants
- `stopped_mob_holds_member_run_starts`
- `bindings_require_known_identity`
- `placed_spawn_pending_attempt_is_complete`
- `pending_autonomous_placed_spawn_is_an_exact_pending_attempt`
- `placed_spawn_committed_attempt_is_complete`
- `placed_spawn_attempt_is_not_both_pending_and_committed`
- `identity_runtime_history_is_coherent`
- `next_generation_above_highwater`
- `current_runtime_binding_has_history`
- `pending_respawn_topology_has_no_current_runtime`
- `member_peer_endpoint_material_is_coherent`
- `member_prior_peer_endpoints_are_generation_scoped`
- `member_peer_id_ownership_is_global_across_generations`
- `pending_session_ingress_detach_has_session_correlation`
- `remote_runtime_retired_is_still_retiring`
- `remote_supervisor_revoked_has_retired_runtime_anchor`
- `spawn_exec_membership_commit_requires_runtime`
- `external_peer_edges_are_keyed_coherently`
- `supervisor_authority_tuple_consistent`
- `supervisor_pending_authority_tuple_consistent`
- `supervisor_pending_authority_member_targets_aligned`
- `supervisor_pending_authority_acceptance_has_target`
- `supervisor_pending_authority_requires_current`
- `owner_bridge_cleanup_requires_owner`
- `implicit_delegation_requires_owner`
- `implicit_delegation_requires_cleanup`
- `owner_archive_cleanup_cleared_requires_owed_cleanup`
- `placement_never_targets_half_bound_host`
- `placed_members_require_owner_bridge`
- `live_endpoints_subset_of_bound_hosts`
- `host_epochs_present_for_hosts`
- `host_binding_generations_cover_tracked_hosts`
- `replacement_host_bind_requests_are_exact_and_disjoint`
- `host_capability_maps_cover_bound_hosts`
- `placed_members_with_work_orders_are_placed`
- `remote_committed_members_have_peer_endpoints`
- `live_member_peer_ids_are_unique`
- `live_member_peer_ids_are_disjoint_from_hosts`
- `remote_turn_custody_sets_are_pairwise_disjoint`
- `placed_completion_custody_is_well_partitioned`
- `placed_completion_lifecycle_intent_matches_quiesce`
- `placed_completion_lifecycle_intent_owns_no_adaptive_custody`
- `placed_completion_custody_is_input_and_sequence_injective`
- `kickoff_starting_excludes_pending_and_cancelled`
- `placed_kickoff_custody_sets_are_disjoint`
- `placed_kickoff_custody_is_identity_and_input_injective`
- `retained_placed_kickoff_correlations_are_injective_and_live`
- `placed_kickoff_and_flow_correlations_are_disjoint`
- `placed_completion_correlations_are_disjoint`
- `pending_route_ledger_is_install_only`
- `pending_external_route_ledger_is_install_only`
- `remote_turn_custody_requires_exact_current_placement`
- `placed_completion_custody_requires_exact_current_placement`
- `placed_kickoff_custody_requires_exact_current_placement`
- `remote_turn_custody_sequences_are_bounded_and_injective`
- `placed_completion_sequences_are_bounded`
- `failed_or_canceled_runs_have_only_terminal_steps`
- `materialization_domain_is_session_bound_membership`
- `local_session_bound_member_is_live_or_wakeable`
- `dormant_is_local`
- `broken_member_has_no_phase`
- `dormant_member_has_durable_endpoint`
- `endpoint_pending_member_has_no_endpoint`
- `dormant_member_requests_no_runtime_binding`
- `wiring_edges_connect_seated_members`
- `live_member_records_its_epoch`
- `waking_is_one_attempt`
- `retiring_incarnation_never_waking`
- `candidate_composition_never_wakes`
- `waking_has_an_open_attempt`
- `attempt_and_epoch_follow_the_phase`
- `release_closing_follows_the_phase`
- `only_a_running_mob_wakes`
- `rotation_intent_is_a_retiring_member`
- `rotation_target_recorded_with_its_intent`
- `same_session_rotation_keeps_its_binding`
- `rotation_started_role_is_a_same_session_rotations`
- `archive_only_retirement_is_retiring`
- `seat_session_unborn_is_seated`
- `seat_session_unborn_is_never_bound`
- `unborn_seat_session_is_recorded`
- `spawn_profile_authority_is_a_pending_grant`
- `definition_wiring_exempt_member_is_seated`
- `entry_is_seated_or_has_an_unseated_cause`
- `unseated_entry_is_not_a_member`
- `retiring_entry_is_a_declared_entry`
- `adopting_entry_is_a_seated_declared_entry`
- `marked_entry_has_no_spawn_in_flight`
- `held_creation_entry_was_never_created`
- `archived_session_record_is_unseated`
- `build_preparation_retry_belongs_to_a_member`
- `role_hold_belongs_to_an_entry`
- `placed_entry_custody_is_hosted_on_first_use`
- `worker_reconcile_spares_entries`
- `archived_entry_is_store_owned`
- `entry_ending_marks_are_seated_and_disjoint`
- `tombstone_is_never_an_entry`
- `owned_edge_owner_is_a_store_owned_end`
- `owned_edge_joins_no_tombstone`
- `created_origin_without_row_is_unreadable`
- `construction_is_held_or_activating`
- `entry_custodies_are_disjoint`
- `entry_custody_ladder_is_open`
- `owed_edge_repairs_join_seated_members`
- `destroyed_mob_holds_no_member_lifecycle`
- `wake_retrying_members_are_dormant_or_waking`
- `custody_unrestored_members_are_seated`
- `operator_instruction_records_lockstep`
- `operator_instruction_records_well_formed`
- `operator_instruction_slot_count_bounded`
- `operator_instruction_active_bytes_bounded`
- `member_instruction_facts_only_for_members`
- `member_instruction_generations_bounded`
- `destroyed_mob_holds_no_operator_instructions`
- `member_instruction_lineage_names_another_member`

## Transitions
### `ClassifyFlowRunTerminalityTerminalRunning`
- From: `Running`
- On: `ClassifyFlowRunTerminality`(run_id, status)
- Guards:
  - `run_status_terminal`
- Emits: `FlowRunTerminal`
- To: `Running`

### `ClassifyFlowRunTerminalityNonTerminalRunning`
- From: `Running`
- On: `ClassifyFlowRunTerminality`(run_id, status)
- Guards:
  - `run_status_non_terminal`
- Emits: `FlowRunNonTerminal`
- To: `Running`

### `ClassifyFlowStepTerminalityTerminalRunning`
- From: `Running`
- On: `ClassifyFlowStepTerminality`(run_id, step_id, status)
- Guards:
  - `step_status_terminal`
- Emits: `FlowStepTerminal`
- To: `Running`

### `ClassifyFlowStepTerminalityNonTerminalRunning`
- From: `Running`
- On: `ClassifyFlowStepTerminality`(run_id, step_id, status)
- Guards:
  - `step_status_non_terminal`
- Emits: `FlowStepNonTerminal`
- To: `Running`

### `ClassifyFlowFrameTerminalStatusFailedRunning`
- From: `Running`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `frame_running`
  - `all_nodes_terminal`
  - `any_escalating_node_failed`
- Emits: `FlowFrameTerminalStatusClassified`
- To: `Running`

### `ClassifyFlowFrameTerminalStatusFailedStopped`
- From: `Stopped`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `frame_running`
  - `all_nodes_terminal`
  - `any_escalating_node_failed`
- Emits: `FlowFrameTerminalStatusClassified`
- To: `Stopped`

### `ClassifyFlowFrameTerminalStatusFailedCompleted`
- From: `Completed`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `frame_running`
  - `all_nodes_terminal`
  - `any_escalating_node_failed`
- Emits: `FlowFrameTerminalStatusClassified`
- To: `Completed`

### `ClassifyFlowFrameTerminalStatusCanceledRunning`
- From: `Running`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `frame_running`
  - `all_nodes_terminal`
  - `no_escalating_node_failed`
  - `any_node_canceled`
- Emits: `FlowFrameTerminalStatusClassified`
- To: `Running`

### `ClassifyFlowFrameTerminalStatusCanceledStopped`
- From: `Stopped`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `frame_running`
  - `all_nodes_terminal`
  - `no_escalating_node_failed`
  - `any_node_canceled`
- Emits: `FlowFrameTerminalStatusClassified`
- To: `Stopped`

### `ClassifyFlowFrameTerminalStatusCanceledCompleted`
- From: `Completed`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `frame_running`
  - `all_nodes_terminal`
  - `no_escalating_node_failed`
  - `any_node_canceled`
- Emits: `FlowFrameTerminalStatusClassified`
- To: `Completed`

### `ClassifyFlowFrameTerminalStatusCompletedRunning`
- From: `Running`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `frame_running`
  - `all_nodes_terminal`
  - `no_escalating_node_failed`
  - `no_node_canceled`
- Emits: `FlowFrameTerminalStatusClassified`
- To: `Running`

### `ClassifyFlowFrameTerminalStatusCompletedStopped`
- From: `Stopped`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `frame_running`
  - `all_nodes_terminal`
  - `no_escalating_node_failed`
  - `no_node_canceled`
- Emits: `FlowFrameTerminalStatusClassified`
- To: `Stopped`

### `ClassifyFlowFrameTerminalStatusCompletedCompleted`
- From: `Completed`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `frame_running`
  - `all_nodes_terminal`
  - `no_escalating_node_failed`
  - `no_node_canceled`
- Emits: `FlowFrameTerminalStatusClassified`
- To: `Completed`

### `ClassifyFlowFrameTerminalStatusUnavailableRunning`
- From: `Running`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `terminal_status_unavailable`
- Emits: `FlowFrameTerminalStatusUnavailable`
- To: `Running`

### `ClassifyFlowFrameTerminalStatusUnavailableStopped`
- From: `Stopped`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `terminal_status_unavailable`
- Emits: `FlowFrameTerminalStatusUnavailable`
- To: `Stopped`

### `ClassifyFlowFrameTerminalStatusUnavailableCompleted`
- From: `Completed`
- On: `ClassifyFlowFrameTerminalStatus`(frame_id)
- Guards:
  - `known_frame`
  - `frame_tracked_nodes_known`
  - `frame_node_status_known`
  - `terminal_status_unavailable`
- Emits: `FlowFrameTerminalStatusUnavailable`
- To: `Completed`

### `ObserveExistingScheduledFlowRunning`
- From: `Running`
- On: `ClassifyScheduledFlowRecovery`(run_id, status, replay_safe)
- Guards:
  - `exact_run`
- Emits: `ObserveScheduledFlow`
- To: `Running`

### `RedriveReplayableScheduledFlowRunning`
- From: `Running`
- On: `ClassifyScheduledFlowRecovery`(run_id, status, replay_safe)
- Guards:
  - `target_permits_reentry`
- Emits: `RedriveScheduledFlow`
- To: `Running`

### `DeferUncertainScheduledFlowRunning`
- From: `Running`
- On: `ClassifyScheduledFlowRecovery`(run_id, status, replay_safe)
- Guards:
  - `unresolved_begin`
- Emits: `DeferScheduledFlow`
- To: `Running`

### `ClassifyFlowRunPublicResultSuccessRunning`
- From: `Running`
- On: `ClassifyFlowRunPublicResult`(run_id, status)
- Guards:
  - `run_status_success`
- Emits: `FlowRunPublicResultClassified`
- To: `Running`

### `ClassifyFlowRunPublicResultFailureRunning`
- From: `Running`
- On: `ClassifyFlowRunPublicResult`(run_id, status)
- Guards:
  - `run_status_failure`
- Emits: `FlowRunPublicResultClassified`
- To: `Running`

### `ClassifyMemberWaitRuntimeMaterialPresentRunning`
- From: `Running`
- On: `ClassifyMemberWait`(agent_identity)
- Guards:
  - `runtime_material_present`
- Emits: `MemberWaitClassified`
- To: `Running`

### `ObserveMemberProgressChangedOpenRunning`
- From: `Running`
- On: `ObserveMemberProgress`(agent_identity, run_open, in_flight_work, progress_token, observed_at_ms)
- Guards:
  - `observation_monotonic`
  - `member_progress_changed`
  - `run_open`
- To: `Running`

### `ObserveMemberProgressChangedIdleRunning`
- From: `Running`
- On: `ObserveMemberProgress`(agent_identity, run_open, in_flight_work, progress_token, observed_at_ms)
- Guards:
  - `observation_monotonic`
  - `member_progress_changed`
  - `run_idle`
- To: `Running`

### `ObserveMemberProgressUnchangedIdleRunning`
- From: `Running`
- On: `ObserveMemberProgress`(agent_identity, run_open, in_flight_work, progress_token, observed_at_ms)
- Guards:
  - `observation_monotonic`
  - `member_progress_unchanged`
  - `run_idle`
- To: `Running`

### `ObserveMemberProgressUnchangedOpenHealthyRunning`
- From: `Running`
- On: `ObserveMemberProgress`(agent_identity, run_open, in_flight_work, progress_token, observed_at_ms)
- Guards:
  - `observation_monotonic`
  - `member_progress_unchanged`
  - `run_open`
  - `progress_recent`
- To: `Running`

### `ObserveMemberProgressUnchangedOpenDegradedRunning`
- From: `Running`
- On: `ObserveMemberProgress`(agent_identity, run_open, in_flight_work, progress_token, observed_at_ms)
- Guards:
  - `observation_monotonic`
  - `member_progress_unchanged`
  - `run_open`
  - `progress_degraded`
- To: `Running`

### `ObserveMemberProgressUnchangedOpenWedgedRunning`
- From: `Running`
- On: `ObserveMemberProgress`(agent_identity, run_open, in_flight_work, progress_token, observed_at_ms)
- Guards:
  - `observation_monotonic`
  - `member_progress_unchanged`
  - `run_open`
  - `progress_wedged`
- To: `Running`

### `ObserveMemberProgressStaleRunning`
- From: `Running`
- On: `ObserveMemberProgress`(agent_identity, run_open, in_flight_work, progress_token, observed_at_ms)
- Guards:
  - `observation_stale`
- To: `Running`

### `ClassifyMemberWaitRuntimeMaterialPresentStopped`
- From: `Stopped`
- On: `ClassifyMemberWait`(agent_identity)
- Guards:
  - `runtime_material_present`
- Emits: `MemberWaitClassified`
- To: `Stopped`

### `ClassifyMemberWaitRuntimeMaterialPresentCompleted`
- From: `Completed`
- On: `ClassifyMemberWait`(agent_identity)
- Guards:
  - `runtime_material_present`
- Emits: `MemberWaitClassified`
- To: `Completed`

### `ClassifyMemberWaitRuntimeMaterialPresentDestroyed`
- From: `Destroyed`
- On: `ClassifyMemberWait`(agent_identity)
- Guards:
  - `runtime_material_present`
- Emits: `MemberWaitClassified`
- To: `Destroyed`

### `ClassifyMemberWaitMissingRuntimeMaterialRunning`
- From: `Running`
- On: `ClassifyMemberWait`(agent_identity)
- Guards:
  - `runtime_material_missing`
- Emits: `MemberWaitClassified`
- To: `Running`

### `ClassifyMemberWaitMissingRuntimeMaterialStopped`
- From: `Stopped`
- On: `ClassifyMemberWait`(agent_identity)
- Guards:
  - `runtime_material_missing`
- Emits: `MemberWaitClassified`
- To: `Stopped`

### `ClassifyMemberWaitMissingRuntimeMaterialCompleted`
- From: `Completed`
- On: `ClassifyMemberWait`(agent_identity)
- Guards:
  - `runtime_material_missing`
- Emits: `MemberWaitClassified`
- To: `Completed`

### `ClassifyMemberWaitMissingRuntimeMaterialDestroyed`
- From: `Destroyed`
- On: `ClassifyMemberWait`(agent_identity)
- Guards:
  - `runtime_material_missing`
- Emits: `MemberWaitClassified`
- To: `Destroyed`

### `ResolveAutonomousShutdownMemberActionLocalTerminalRetryAnchorRunning`
- From: `Running`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `retirement_session_present`
  - `retirement_session_exact`
  - `retirement_session_binding_absent_or_exact`
  - `member_retiring`
  - `runtime_not_live`
  - `session_ingress_detach_closed`
  - `kickoff_quiesced`
  - `member_disposal_complete`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Running`

### `ResolveAutonomousShutdownMemberActionLocalTerminalRetryAnchorStopped`
- From: `Stopped`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `retirement_session_present`
  - `retirement_session_exact`
  - `retirement_session_binding_absent_or_exact`
  - `member_retiring`
  - `runtime_not_live`
  - `session_ingress_detach_closed`
  - `kickoff_quiesced`
  - `member_disposal_complete`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Stopped`

### `ResolveAutonomousShutdownMemberActionLocalTerminalRetryAnchorCompleted`
- From: `Completed`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `retirement_session_present`
  - `retirement_session_exact`
  - `retirement_session_binding_absent_or_exact`
  - `member_retiring`
  - `runtime_not_live`
  - `session_ingress_detach_closed`
  - `kickoff_quiesced`
  - `member_disposal_complete`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Completed`

### `ResolveAutonomousShutdownMemberActionPeerOnlyTerminalRetryAnchorRunning`
- From: `Running`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `member_retiring`
  - `session_ingress_detach_closed`
  - `kickoff_quiesced`
  - `sessionless_peer_only_shape`
  - `remote_retirement_terminal`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Running`

### `ResolveAutonomousShutdownMemberActionPeerOnlyTerminalRetryAnchorStopped`
- From: `Stopped`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `member_retiring`
  - `session_ingress_detach_closed`
  - `kickoff_quiesced`
  - `sessionless_peer_only_shape`
  - `remote_retirement_terminal`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Stopped`

### `ResolveAutonomousShutdownMemberActionPeerOnlyTerminalRetryAnchorCompleted`
- From: `Completed`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `member_retiring`
  - `session_ingress_detach_closed`
  - `kickoff_quiesced`
  - `sessionless_peer_only_shape`
  - `remote_retirement_terminal`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Completed`

### `ResolveAutonomousShutdownMemberActionPlacedTerminalRetryAnchorRunning`
- From: `Running`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `member_retiring`
  - `session_ingress_detach_closed`
  - `kickoff_quiesced`
  - `placed_session_shape`
  - `placed_release_terminal`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Running`

### `ResolveAutonomousShutdownMemberActionPlacedTerminalRetryAnchorStopped`
- From: `Stopped`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `member_retiring`
  - `session_ingress_detach_closed`
  - `kickoff_quiesced`
  - `placed_session_shape`
  - `placed_release_terminal`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Stopped`

### `ResolveAutonomousShutdownMemberActionPlacedTerminalRetryAnchorCompleted`
- From: `Completed`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `member_retiring`
  - `session_ingress_detach_closed`
  - `kickoff_quiesced`
  - `placed_session_shape`
  - `placed_release_terminal`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Completed`

### `ResolveAutonomousShutdownMemberActionInterruptRunning`
- From: `Running`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `not_local_terminal_retry_anchor`
  - `not_peer_only_terminal_retry_anchor`
  - `not_placed_terminal_retry_anchor`
  - `not_kept_for_resume`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Running`

### `ResolveAutonomousShutdownMemberActionInterruptStopped`
- From: `Stopped`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `not_local_terminal_retry_anchor`
  - `not_peer_only_terminal_retry_anchor`
  - `not_placed_terminal_retry_anchor`
  - `not_kept_for_resume`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Stopped`

### `ResolveAutonomousShutdownMemberActionInterruptCompleted`
- From: `Completed`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `not_local_terminal_retry_anchor`
  - `not_peer_only_terminal_retry_anchor`
  - `not_placed_terminal_retry_anchor`
  - `not_kept_for_resume`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Completed`

### `ResolveFlowDelegationEdgeAdmissionAllowedRunning`
- From: `Running`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_allows_edge`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Running`

### `ResolveFlowDelegationEdgeAdmissionAllowedStopped`
- From: `Stopped`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_allows_edge`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Stopped`

### `ResolveFlowDelegationEdgeAdmissionAllowedCompleted`
- From: `Completed`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_allows_edge`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Completed`

### `ResolveFlowDelegationEdgeAdmissionAllowedDestroyed`
- From: `Destroyed`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_allows_edge`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Destroyed`

### `ResolveFlowDelegationEdgeAdmissionDeniedStrictRunning`
- From: `Running`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_denies_edge_strict_mode`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Running`

### `ResolveFlowDelegationEdgeAdmissionDeniedStrictStopped`
- From: `Stopped`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_denies_edge_strict_mode`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Stopped`

### `ResolveFlowDelegationEdgeAdmissionDeniedStrictCompleted`
- From: `Completed`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_denies_edge_strict_mode`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Completed`

### `ResolveFlowDelegationEdgeAdmissionDeniedStrictDestroyed`
- From: `Destroyed`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_denies_edge_strict_mode`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Destroyed`

### `ResolveFlowDelegationEdgeAdmissionDeniedAdvisoryRunning`
- From: `Running`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_denies_edge_advisory_mode`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Running`

### `ResolveFlowDelegationEdgeAdmissionDeniedAdvisoryStopped`
- From: `Stopped`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_denies_edge_advisory_mode`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Stopped`

### `ResolveFlowDelegationEdgeAdmissionDeniedAdvisoryCompleted`
- From: `Completed`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_denies_edge_advisory_mode`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Completed`

### `ResolveFlowDelegationEdgeAdmissionDeniedAdvisoryDestroyed`
- From: `Destroyed`
- On: `ResolveFlowDelegationEdgeAdmission`(from_role, to_role, rule_verdict, mode)
- Guards:
  - `rule_denies_edge_advisory_mode`
- Emits: `FlowDelegationEdgeAdmissionResolved`
- To: `Destroyed`

### `ClassifyRemoteMemberRuntimeObservationTerminalRunning`
- From: `Running`
- On: `ClassifyRemoteMemberRuntimeObservation`(observed_state)
- Guards:
  - `observed_state_terminal`
- Emits: `RemoteMemberRuntimeTerminalityClassified`
- To: `Running`

### `ClassifyRemoteMemberRuntimeObservationTerminalStopped`
- From: `Stopped`
- On: `ClassifyRemoteMemberRuntimeObservation`(observed_state)
- Guards:
  - `observed_state_terminal`
- Emits: `RemoteMemberRuntimeTerminalityClassified`
- To: `Stopped`

### `ClassifyRemoteMemberRuntimeObservationTerminalCompleted`
- From: `Completed`
- On: `ClassifyRemoteMemberRuntimeObservation`(observed_state)
- Guards:
  - `observed_state_terminal`
- Emits: `RemoteMemberRuntimeTerminalityClassified`
- To: `Completed`

### `ClassifyRemoteMemberRuntimeObservationTerminalDestroyed`
- From: `Destroyed`
- On: `ClassifyRemoteMemberRuntimeObservation`(observed_state)
- Guards:
  - `observed_state_terminal`
- Emits: `RemoteMemberRuntimeTerminalityClassified`
- To: `Destroyed`

### `ClassifyRemoteMemberRuntimeObservationNonTerminalRunning`
- From: `Running`
- On: `ClassifyRemoteMemberRuntimeObservation`(observed_state)
- Guards:
  - `observed_state_non_terminal`
- Emits: `RemoteMemberRuntimeTerminalityClassified`
- To: `Running`

### `ClassifyRemoteMemberRuntimeObservationNonTerminalStopped`
- From: `Stopped`
- On: `ClassifyRemoteMemberRuntimeObservation`(observed_state)
- Guards:
  - `observed_state_non_terminal`
- Emits: `RemoteMemberRuntimeTerminalityClassified`
- To: `Stopped`

### `ClassifyRemoteMemberRuntimeObservationNonTerminalCompleted`
- From: `Completed`
- On: `ClassifyRemoteMemberRuntimeObservation`(observed_state)
- Guards:
  - `observed_state_non_terminal`
- Emits: `RemoteMemberRuntimeTerminalityClassified`
- To: `Completed`

### `ClassifyRemoteMemberRuntimeObservationNonTerminalDestroyed`
- From: `Destroyed`
- On: `ClassifyRemoteMemberRuntimeObservation`(observed_state)
- Guards:
  - `observed_state_non_terminal`
- Emits: `RemoteMemberRuntimeTerminalityClassified`
- To: `Destroyed`

### `ResolveSpawnMemberAdmissionManageScopeRunning`
- From: `Running`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `manage_scope_allows`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `ResolveSpawnMemberAdmissionManageScopeStopped`
- From: `Stopped`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `manage_scope_allows`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Stopped`

### `ResolveSpawnMemberAdmissionManageScopeCompleted`
- From: `Completed`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `manage_scope_allows`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Completed`

### `ResolveSpawnMemberAdmissionManageScopeDestroyed`
- From: `Destroyed`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `manage_scope_allows`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Destroyed`

### `ResolveSpawnMemberAdmissionPrivilegedArgsDeniedRunning`
- From: `Running`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `privileged_args_without_manage_scope`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `ResolveSpawnMemberAdmissionPrivilegedArgsDeniedStopped`
- From: `Stopped`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `privileged_args_without_manage_scope`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Stopped`

### `ResolveSpawnMemberAdmissionPrivilegedArgsDeniedCompleted`
- From: `Completed`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `privileged_args_without_manage_scope`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Completed`

### `ResolveSpawnMemberAdmissionPrivilegedArgsDeniedDestroyed`
- From: `Destroyed`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `privileged_args_without_manage_scope`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Destroyed`

### `ResolveSpawnMemberAdmissionProfileScopeRunning`
- From: `Running`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `profile_scope_allows`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `ResolveSpawnMemberAdmissionProfileScopeStopped`
- From: `Stopped`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `profile_scope_allows`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Stopped`

### `ResolveSpawnMemberAdmissionProfileScopeCompleted`
- From: `Completed`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `profile_scope_allows`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Completed`

### `ResolveSpawnMemberAdmissionProfileScopeDestroyed`
- From: `Destroyed`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `profile_scope_allows`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Destroyed`

### `ResolveSpawnMemberAdmissionDeniedRunning`
- From: `Running`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `no_scope_denies`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `ResolveSpawnMemberAdmissionDeniedStopped`
- From: `Stopped`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `no_scope_denies`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Stopped`

### `ResolveSpawnMemberAdmissionDeniedCompleted`
- From: `Completed`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `no_scope_denies`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Completed`

### `ResolveSpawnMemberAdmissionDeniedDestroyed`
- From: `Destroyed`
- On: `ResolveSpawnMemberAdmission`(manage_scope_present, profile_scope_contains, privileged_resume_bridge_session_present, privileged_resume_session_present, privileged_backend_present, privileged_runtime_mode_present, privileged_launch_mode_present, privileged_tool_access_policy_present, privileged_tooling_present, privileged_auth_binding_present, privileged_binding_present, privileged_placement_present)
- Guards:
  - `no_scope_denies`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Destroyed`

### `ResolveCurrentMobAdmissionAllowedRunning`
- From: `Running`
- On: `ResolveCurrentMobAdmission`(can_manage_mob)
- Guards:
  - `manage_scope_allows`
- Emits: `CurrentMobAdmissionResolved`
- To: `Running`

### `ResolveCurrentMobAdmissionAllowedStopped`
- From: `Stopped`
- On: `ResolveCurrentMobAdmission`(can_manage_mob)
- Guards:
  - `manage_scope_allows`
- Emits: `CurrentMobAdmissionResolved`
- To: `Stopped`

### `ResolveCurrentMobAdmissionAllowedCompleted`
- From: `Completed`
- On: `ResolveCurrentMobAdmission`(can_manage_mob)
- Guards:
  - `manage_scope_allows`
- Emits: `CurrentMobAdmissionResolved`
- To: `Completed`

### `ResolveCurrentMobAdmissionAllowedDestroyed`
- From: `Destroyed`
- On: `ResolveCurrentMobAdmission`(can_manage_mob)
- Guards:
  - `manage_scope_allows`
- Emits: `CurrentMobAdmissionResolved`
- To: `Destroyed`

### `ResolveCurrentMobAdmissionDeniedRunning`
- From: `Running`
- On: `ResolveCurrentMobAdmission`(can_manage_mob)
- Guards:
  - `no_manage_scope_denies`
- Emits: `CurrentMobAdmissionResolved`
- To: `Running`

### `ResolveCurrentMobAdmissionDeniedStopped`
- From: `Stopped`
- On: `ResolveCurrentMobAdmission`(can_manage_mob)
- Guards:
  - `no_manage_scope_denies`
- Emits: `CurrentMobAdmissionResolved`
- To: `Stopped`

### `ResolveCurrentMobAdmissionDeniedCompleted`
- From: `Completed`
- On: `ResolveCurrentMobAdmission`(can_manage_mob)
- Guards:
  - `no_manage_scope_denies`
- Emits: `CurrentMobAdmissionResolved`
- To: `Completed`

### `ResolveCurrentMobAdmissionDeniedDestroyed`
- From: `Destroyed`
- On: `ResolveCurrentMobAdmission`(can_manage_mob)
- Guards:
  - `no_manage_scope_denies`
- Emits: `CurrentMobAdmissionResolved`
- To: `Destroyed`

### `ResolveOwnedMemberAdmissionAllowedRunning`
- From: `Running`
- On: `ResolveOwnedMemberAdmission`(can_manage_mob, caller_owns_member)
- Guards:
  - `manage_scope_or_ownership_allows`
- Emits: `OwnedMemberAdmissionResolved`
- To: `Running`

### `ResolveOwnedMemberAdmissionAllowedStopped`
- From: `Stopped`
- On: `ResolveOwnedMemberAdmission`(can_manage_mob, caller_owns_member)
- Guards:
  - `manage_scope_or_ownership_allows`
- Emits: `OwnedMemberAdmissionResolved`
- To: `Stopped`

### `ResolveOwnedMemberAdmissionAllowedCompleted`
- From: `Completed`
- On: `ResolveOwnedMemberAdmission`(can_manage_mob, caller_owns_member)
- Guards:
  - `manage_scope_or_ownership_allows`
- Emits: `OwnedMemberAdmissionResolved`
- To: `Completed`

### `ResolveOwnedMemberAdmissionAllowedDestroyed`
- From: `Destroyed`
- On: `ResolveOwnedMemberAdmission`(can_manage_mob, caller_owns_member)
- Guards:
  - `manage_scope_or_ownership_allows`
- Emits: `OwnedMemberAdmissionResolved`
- To: `Destroyed`

### `ResolveOwnedMemberAdmissionDeniedRunning`
- From: `Running`
- On: `ResolveOwnedMemberAdmission`(can_manage_mob, caller_owns_member)
- Guards:
  - `neither_manage_scope_nor_ownership_denies`
- Emits: `OwnedMemberAdmissionResolved`
- To: `Running`

### `ResolveOwnedMemberAdmissionDeniedStopped`
- From: `Stopped`
- On: `ResolveOwnedMemberAdmission`(can_manage_mob, caller_owns_member)
- Guards:
  - `neither_manage_scope_nor_ownership_denies`
- Emits: `OwnedMemberAdmissionResolved`
- To: `Stopped`

### `ResolveOwnedMemberAdmissionDeniedCompleted`
- From: `Completed`
- On: `ResolveOwnedMemberAdmission`(can_manage_mob, caller_owns_member)
- Guards:
  - `neither_manage_scope_nor_ownership_denies`
- Emits: `OwnedMemberAdmissionResolved`
- To: `Completed`

### `ResolveOwnedMemberAdmissionDeniedDestroyed`
- From: `Destroyed`
- On: `ResolveOwnedMemberAdmission`(can_manage_mob, caller_owns_member)
- Guards:
  - `neither_manage_scope_nor_ownership_denies`
- Emits: `OwnedMemberAdmissionResolved`
- To: `Destroyed`

### `ResolveSpawnToolAdmissionAllowedRunning`
- From: `Running`
- On: `ResolveSpawnToolAdmission`(can_manage_mob, spawn_profile_scope_present)
- Guards:
  - `spawn_scope_allows`
- Emits: `SpawnToolAdmissionResolved`
- To: `Running`

### `ResolveSpawnToolAdmissionAllowedStopped`
- From: `Stopped`
- On: `ResolveSpawnToolAdmission`(can_manage_mob, spawn_profile_scope_present)
- Guards:
  - `spawn_scope_allows`
- Emits: `SpawnToolAdmissionResolved`
- To: `Stopped`

### `ResolveSpawnToolAdmissionAllowedCompleted`
- From: `Completed`
- On: `ResolveSpawnToolAdmission`(can_manage_mob, spawn_profile_scope_present)
- Guards:
  - `spawn_scope_allows`
- Emits: `SpawnToolAdmissionResolved`
- To: `Completed`

### `ResolveSpawnToolAdmissionAllowedDestroyed`
- From: `Destroyed`
- On: `ResolveSpawnToolAdmission`(can_manage_mob, spawn_profile_scope_present)
- Guards:
  - `spawn_scope_allows`
- Emits: `SpawnToolAdmissionResolved`
- To: `Destroyed`

### `ResolveSpawnToolAdmissionDeniedRunning`
- From: `Running`
- On: `ResolveSpawnToolAdmission`(can_manage_mob, spawn_profile_scope_present)
- Guards:
  - `no_spawn_scope_denies`
- Emits: `SpawnToolAdmissionResolved`
- To: `Running`

### `ResolveSpawnToolAdmissionDeniedStopped`
- From: `Stopped`
- On: `ResolveSpawnToolAdmission`(can_manage_mob, spawn_profile_scope_present)
- Guards:
  - `no_spawn_scope_denies`
- Emits: `SpawnToolAdmissionResolved`
- To: `Stopped`

### `ResolveSpawnToolAdmissionDeniedCompleted`
- From: `Completed`
- On: `ResolveSpawnToolAdmission`(can_manage_mob, spawn_profile_scope_present)
- Guards:
  - `no_spawn_scope_denies`
- Emits: `SpawnToolAdmissionResolved`
- To: `Completed`

### `ResolveSpawnToolAdmissionDeniedDestroyed`
- From: `Destroyed`
- On: `ResolveSpawnToolAdmission`(can_manage_mob, spawn_profile_scope_present)
- Guards:
  - `no_spawn_scope_denies`
- Emits: `SpawnToolAdmissionResolved`
- To: `Destroyed`

### `ResolveCreateMobAdmissionAllowedRunning`
- From: `Running`
- On: `ResolveCreateMobAdmission`(can_create_mobs)
- Guards:
  - `create_capability_allows`
- Emits: `CreateMobAdmissionResolved`
- To: `Running`

### `ResolveCreateMobAdmissionAllowedStopped`
- From: `Stopped`
- On: `ResolveCreateMobAdmission`(can_create_mobs)
- Guards:
  - `create_capability_allows`
- Emits: `CreateMobAdmissionResolved`
- To: `Stopped`

### `ResolveCreateMobAdmissionAllowedCompleted`
- From: `Completed`
- On: `ResolveCreateMobAdmission`(can_create_mobs)
- Guards:
  - `create_capability_allows`
- Emits: `CreateMobAdmissionResolved`
- To: `Completed`

### `ResolveCreateMobAdmissionAllowedDestroyed`
- From: `Destroyed`
- On: `ResolveCreateMobAdmission`(can_create_mobs)
- Guards:
  - `create_capability_allows`
- Emits: `CreateMobAdmissionResolved`
- To: `Destroyed`

### `ResolveCreateMobAdmissionDeniedRunning`
- From: `Running`
- On: `ResolveCreateMobAdmission`(can_create_mobs)
- Guards:
  - `no_create_capability_denies`
- Emits: `CreateMobAdmissionResolved`
- To: `Running`

### `ResolveCreateMobAdmissionDeniedStopped`
- From: `Stopped`
- On: `ResolveCreateMobAdmission`(can_create_mobs)
- Guards:
  - `no_create_capability_denies`
- Emits: `CreateMobAdmissionResolved`
- To: `Stopped`

### `ResolveCreateMobAdmissionDeniedCompleted`
- From: `Completed`
- On: `ResolveCreateMobAdmission`(can_create_mobs)
- Guards:
  - `no_create_capability_denies`
- Emits: `CreateMobAdmissionResolved`
- To: `Completed`

### `ResolveCreateMobAdmissionDeniedDestroyed`
- From: `Destroyed`
- On: `ResolveCreateMobAdmission`(can_create_mobs)
- Guards:
  - `no_create_capability_denies`
- Emits: `CreateMobAdmissionResolved`
- To: `Destroyed`

### `InitializeAdaptiveRunRunningRunning`
- From: `Running`
- On: `InitializeAdaptiveRun`(adaptive_run_id, max_depth, max_total_decisions, max_repair_attempts, max_layer_failures, max_attempts_per_layer, max_members_per_layer, max_total_spawned_members, max_active_members, max_retained_layer_mobs, max_aggregate_tokens, max_aggregate_tool_calls, allowed_model_classes, allowed_tool_classes, allowed_skill_identities, allowed_auth_binding_refs, deadline_ms)
- Guards:
  - `lifecycle_origin_open`
  - `no_active_adaptive_run`
  - `adaptive_run_id_unused`
  - `prior_adaptive_custody_drained`
  - `limits_complete`
- Emits: `AdaptiveRunInitialized`
- To: `Running`

### `InitializeAdaptiveRunReplayRunning`
- From: `Running`
- On: `InitializeAdaptiveRun`(adaptive_run_id, max_depth, max_total_decisions, max_repair_attempts, max_layer_failures, max_attempts_per_layer, max_members_per_layer, max_total_spawned_members, max_active_members, max_retained_layer_mobs, max_aggregate_tokens, max_aggregate_tool_calls, allowed_model_classes, allowed_tool_classes, allowed_skill_identities, allowed_auth_binding_refs, deadline_ms)
- Guards:
  - `lifecycle_origin_open`
  - `same_active_run`
  - `run_still_unstarted`
  - `exact_initialization_replay`
- Emits: `AdaptiveRunInitialized`
- To: `Running`

### `RecordAdaptivePlanningDecisionActiveRunning`
- From: `Running`
- On: `RecordPlanningDecision`(adaptive_run_id, decision_kind)
- Guards:
  - `lifecycle_origin_open`
  - `run_active`
  - `decision_limit_available`
- Emits: `AdaptivePlanningDecisionRecorded`
- To: `Running`

### `RecordAdaptivePlanningDecisionPlanLimitRunning`
- From: `Running`
- On: `RecordPlanningDecision`(adaptive_run_id, decision_kind)
- Guards:
  - `run_active`
  - `decision_limit_exhausted`
  - `adaptive_run_custody_drained`
- Emits: `AdaptiveRunTerminalized`
- To: `Running`

### `RecordAdaptivePlanRejectedActiveRunning`
- From: `Running`
- On: `RecordPlanRejected`(adaptive_run_id, layer_id)
- Guards:
  - `lifecycle_origin_open`
  - `run_active`
  - `repair_limit_available`
- Emits: `AdaptivePlanRejected`
- To: `Running`

### `RecordAdaptivePlanRejectedRepairLimitRunning`
- From: `Running`
- On: `RecordPlanRejected`(adaptive_run_id, layer_id)
- Guards:
  - `run_active`
  - `repair_limit_exhausted`
  - `adaptive_run_custody_drained`
- Emits: `AdaptiveRunTerminalized`
- To: `Running`

### `ResolveAdaptiveLayerAdmissionAllowedRunning`
- From: `Running`
- On: `ResolveLayerAdmission`(adaptive_run_id, layer_id, attempt, plan_digest, child_mob_id, member_count, token_reservation, tool_call_reservation, used_model_classes, used_tool_classes, used_skill_identities, used_auth_binding_refs, observed_at_ms)
- Guards:
  - `lifecycle_origin_open`
  - `run_active`
  - `deadline_available`
  - `depth_available`
  - `failure_limit_available`
  - `member_count_available`
  - `total_spawn_available`
  - `active_member_capacity_available`
  - `token_reservation_available`
  - `tool_call_reservation_available`
  - `model_classes_allowed`
  - `tool_classes_allowed`
  - `skill_identities_allowed`
  - `auth_bindings_allowed`
  - `no_active_layer`
  - `layer_not_previously_admitted`
- Emits: `AdaptiveLayerAdmissionResolved`
- To: `Running`

### `ResolveAdaptiveLayerAdmissionRejectedRunning`
- From: `Running`
- On: `ResolveLayerAdmission`(adaptive_run_id, layer_id, attempt, plan_digest, child_mob_id, member_count, token_reservation, tool_call_reservation, used_model_classes, used_tool_classes, used_skill_identities, used_auth_binding_refs, observed_at_ms)
- Guards:
  - `lifecycle_origin_open`
  - `run_active`
  - `limit_exceeded`
- Emits: `AdaptiveLayerAdmissionResolved`
- To: `Running`

### `RecordAdaptiveLayerProvisionedRunning`
- From: `Running`
- On: `RecordLayerProvisioned`(adaptive_run_id, layer_id, attempt)
- Guards:
  - `layer_owner_matches`
  - `active_layer_matches`
  - `layer_admitted`
  - `attempt_matches`
- Emits: `AdaptiveLayerProvisioned`
- To: `Running`

### `RecordAdaptiveLayerRunStartedRunning`
- From: `Running`
- On: `RecordLayerRunStarted`(adaptive_run_id, layer_id, attempt, child_run_id)
- Guards:
  - `lifecycle_origin_open`
  - `layer_owner_matches`
  - `active_layer_matches`
  - `layer_provisioning`
  - `attempt_matches`
- Emits: `AdaptiveLayerRunStarted`
- To: `Running`

### `IngestAdaptiveLayerTerminalSuccessRunning`
- From: `Running`
- On: `IngestLayerTerminal`(adaptive_run_id, layer_id, attempt, result_class, actual_tokens, actual_tool_calls)
- Guards:
  - `layer_owner_matches`
  - `active_layer_matches`
  - `layer_running`
  - `attempt_matches`
  - `result_success`
- Emits: `AdaptiveLayerTerminalIngested`
- To: `Running`

### `IngestAdaptiveLayerTerminalFailureRunning`
- From: `Running`
- On: `IngestLayerTerminal`(adaptive_run_id, layer_id, attempt, result_class, actual_tokens, actual_tool_calls)
- Guards:
  - `layer_owner_matches`
  - `active_layer_matches`
  - `layer_running`
  - `attempt_matches`
  - `result_failure`
- Emits: `AdaptiveLayerTerminalIngested`
- To: `Running`

### `RecordAdaptiveLayerSetupFaultRunning`
- From: `Running`
- On: `RecordLayerSetupFault`(adaptive_run_id, layer_id, attempt, fault, spawned_members, requested_members)
- Guards:
  - `layer_owner_matches`
  - `active_layer_matches`
  - `layer_admitted_or_provisioning`
  - `attempt_matches`
  - `setup_counts_valid`
- Emits: `AdaptiveLayerSetupFaultRecorded`
- To: `Running`

### `RecordAdaptiveLayerInterruptedNonterminalRunning`
- From: `Running`
- On: `RecordLayerInterrupted`(adaptive_run_id, layer_id, attempt)
- Guards:
  - `layer_owner_matches`
  - `layer_nonterminal_after_acquisition`
  - `active_layer_matches`
  - `attempt_matches`
- Emits: `AdaptiveLayerInterrupted`
- To: `Running`

### `RecordAdaptiveLayerInterruptedAlreadyTerminalRunning`
- From: `Running`
- On: `RecordLayerInterrupted`(adaptive_run_id, layer_id, attempt)
- Guards:
  - `layer_owner_matches`
  - `layer_already_terminal`
  - `attempt_matches`
- Emits: `AdaptiveLayerInterrupted`
- To: `Running`

### `RecordAdaptiveLayerResultValidatedRunning`
- From: `Running`
- On: `RecordLayerResultValidated`(adaptive_run_id, layer_id, attempt, result_digest)
- Guards:
  - `layer_owner_matches`
  - `active_layer_matches`
  - `layer_collecting`
  - `attempt_matches`
- Emits: `AdaptiveLayerResultValidated`
- To: `Running`

### `RecordAdaptiveLayerResultInvalidRunning`
- From: `Running`
- On: `RecordLayerResultInvalid`(adaptive_run_id, layer_id, attempt)
- Guards:
  - `layer_owner_matches`
  - `active_layer_matches`
  - `layer_collecting`
  - `attempt_matches`
- Emits: `AdaptiveLayerResultInvalid`
- To: `Running`

### `RecordAdaptiveLayerMobDestroyedRunning`
- From: `Running`
- On: `RecordLayerMobDestroyed`(adaptive_run_id, layer_id, attempt)
- Guards:
  - `layer_owner_matches`
  - `layer_terminal`
  - `attempt_matches`
  - `disposition_absent`
  - `active_member_debit_present`
- Emits: `AdaptiveLayerCleanupObserved`
- To: `Running`

### `RecordAdaptiveLayerMobDestroyedReplayRunning`
- From: `Running`
- On: `RecordLayerMobDestroyed`(adaptive_run_id, layer_id, attempt)
- Guards:
  - `layer_owner_matches`
  - `attempt_matches`
  - `exact_disposition_replay`
- To: `Running`

### `RecordAdaptiveLayerMobRetainedRunning`
- From: `Running`
- On: `RecordLayerMobRetained`(adaptive_run_id, layer_id, attempt, disposition)
- Guards:
  - `retained_disposition`
  - `layer_owner_matches`
  - `layer_terminal`
  - `attempt_matches`
  - `disposition_absent`
  - `retention_capacity_available`
  - `active_member_debit_present`
- Emits: `AdaptiveLayerCleanupObserved`
- To: `Running`

### `RecordAdaptiveLayerMobRetainedCleanupRequiredRunning`
- From: `Running`
- On: `RecordLayerMobRetained`(adaptive_run_id, layer_id, attempt, disposition)
- Guards:
  - `retained_disposition`
  - `layer_owner_matches`
  - `layer_terminal`
  - `attempt_matches`
  - `disposition_absent`
  - `retention_capacity_exhausted`
  - `active_member_debit_present`
- Emits: `AdaptiveLayerCleanupObserved`
- To: `Running`

### `RecordAdaptiveLayerMobRetainedReplayRunning`
- From: `Running`
- On: `RecordLayerMobRetained`(adaptive_run_id, layer_id, attempt, disposition)
- Guards:
  - `retained_disposition`
  - `layer_owner_matches`
  - `attempt_matches`
  - `exact_disposition_replay`
- To: `Running`

### `RecordAdaptiveCleanupResolvedRunning`
- From: `Running`
- On: `RecordCleanupResolved`(adaptive_run_id)
- Guards:
  - `lifecycle_origin_open`
  - `cleanup_pause_active`
- Emits: `AdaptiveCleanupResolved`
- To: `Running`

### `RecordAdaptiveBodyEvidenceMissingRunning`
- From: `Running`
- On: `RecordBodyEvidenceMissing`(adaptive_run_id, missing_digest)
- Guards:
  - `run_active`
  - `adaptive_run_custody_drained`
- Emits: `AdaptiveBodyEvidenceMissing`
- To: `Running`

### `ResolveAdaptiveFinishRunningRunning`
- From: `Running`
- On: `ResolveAdaptiveFinish`(adaptive_run_id, final_result_digest)
- Guards:
  - `run_active`
  - `adaptive_run_custody_drained`
- Emits: `AdaptiveRunTerminalized`
- To: `Running`

### `RequestAdaptiveCancelRunningRunning`
- From: `Running`
- On: `RequestAdaptiveCancel`(adaptive_run_id)
- Guards:
  - `run_cancelable`
- Emits: `AdaptiveRunTerminalized`
- To: `Running`

### `RequestAdaptiveCancelReplayRunning`
- From: `Running`
- On: `RequestAdaptiveCancel`(adaptive_run_id)
- Guards:
  - `already_terminal`
- To: `Running`

### `RecordAdaptiveDeadlineObservedExpiredRunning`
- From: `Running`
- On: `RecordDeadlineObserved`(adaptive_run_id, observed_at_ms)
- Guards:
  - `run_active`
  - `deadline_expired`
  - `adaptive_run_custody_drained`
- Emits: `AdaptiveRunTerminalized`
- To: `Running`

### `ResolveProfileMutationAdmissionAllowedRunning`
- From: `Running`
- On: `ResolveProfileMutationAdmission`(can_mutate_profiles)
- Guards:
  - `mutate_capability_allows`
- Emits: `ProfileMutationAdmissionResolved`
- To: `Running`

### `ResolveProfileMutationAdmissionAllowedStopped`
- From: `Stopped`
- On: `ResolveProfileMutationAdmission`(can_mutate_profiles)
- Guards:
  - `mutate_capability_allows`
- Emits: `ProfileMutationAdmissionResolved`
- To: `Stopped`

### `ResolveProfileMutationAdmissionAllowedCompleted`
- From: `Completed`
- On: `ResolveProfileMutationAdmission`(can_mutate_profiles)
- Guards:
  - `mutate_capability_allows`
- Emits: `ProfileMutationAdmissionResolved`
- To: `Completed`

### `ResolveProfileMutationAdmissionAllowedDestroyed`
- From: `Destroyed`
- On: `ResolveProfileMutationAdmission`(can_mutate_profiles)
- Guards:
  - `mutate_capability_allows`
- Emits: `ProfileMutationAdmissionResolved`
- To: `Destroyed`

### `ResolveProfileMutationAdmissionDeniedRunning`
- From: `Running`
- On: `ResolveProfileMutationAdmission`(can_mutate_profiles)
- Guards:
  - `no_mutate_capability_denies`
- Emits: `ProfileMutationAdmissionResolved`
- To: `Running`

### `ResolveProfileMutationAdmissionDeniedStopped`
- From: `Stopped`
- On: `ResolveProfileMutationAdmission`(can_mutate_profiles)
- Guards:
  - `no_mutate_capability_denies`
- Emits: `ProfileMutationAdmissionResolved`
- To: `Stopped`

### `ResolveProfileMutationAdmissionDeniedCompleted`
- From: `Completed`
- On: `ResolveProfileMutationAdmission`(can_mutate_profiles)
- Guards:
  - `no_mutate_capability_denies`
- Emits: `ProfileMutationAdmissionResolved`
- To: `Completed`

### `ResolveProfileMutationAdmissionDeniedDestroyed`
- From: `Destroyed`
- On: `ResolveProfileMutationAdmission`(can_mutate_profiles)
- Guards:
  - `no_mutate_capability_denies`
- Emits: `ProfileMutationAdmissionResolved`
- To: `Destroyed`

### `ClassifyMemberOperationEligibilityAdmittedRunning`
- From: `Running`
- On: `ClassifyMemberOperationEligibility`()
- Guards:
  - `running_and_not_destroying_is_eligible`
  - `lifecycle_origin_open`
- Emits: `MemberOperationEligibilityResolved`
- To: `Running`

### `ClassifyMemberOperationEligibilityRunningDestroyDeniedRunning`
- From: `Running`
- On: `ClassifyMemberOperationEligibility`()
- Guards:
  - `running_but_destroying_is_denied`
- Emits: `MemberOperationEligibilityResolved`
- To: `Running`

### `ClassifyMemberOperationEligibilityRunningLifecycleDeniedRunning`
- From: `Running`
- On: `ClassifyMemberOperationEligibility`()
- Guards:
  - `not_destroying`
  - `lifecycle_origin_closed`
- Emits: `MemberOperationEligibilityResolved`
- To: `Running`

### `ClassifyMemberOperationEligibilityNotRunningStopped`
- From: `Stopped`
- On: `ClassifyMemberOperationEligibility`()
- Emits: `MemberOperationEligibilityResolved`
- To: `Stopped`

### `ClassifyMemberOperationEligibilityNotRunningCompleted`
- From: `Completed`
- On: `ClassifyMemberOperationEligibility`()
- Emits: `MemberOperationEligibilityResolved`
- To: `Completed`

### `ClassifyMemberOperationEligibilityNotRunningDestroyed`
- From: `Destroyed`
- On: `ClassifyMemberOperationEligibility`()
- Emits: `MemberOperationEligibilityResolved`
- To: `Destroyed`

### `ClassifyBridgeRejectionRecoveryRebindRunning`
- From: `Running`
- On: `ClassifyBridgeRejectionRecovery`(rejection_cause)
- Guards:
  - `rejection_recoverable_by_rebind`
- Emits: `BridgeRejectionRecoveryClassified`
- To: `Running`

### `ClassifyBridgeRejectionRecoveryRebindStopped`
- From: `Stopped`
- On: `ClassifyBridgeRejectionRecovery`(rejection_cause)
- Guards:
  - `rejection_recoverable_by_rebind`
- Emits: `BridgeRejectionRecoveryClassified`
- To: `Stopped`

### `ClassifyBridgeRejectionRecoveryRebindCompleted`
- From: `Completed`
- On: `ClassifyBridgeRejectionRecovery`(rejection_cause)
- Guards:
  - `rejection_recoverable_by_rebind`
- Emits: `BridgeRejectionRecoveryClassified`
- To: `Completed`

### `ClassifyBridgeRejectionRecoveryRebindDestroyed`
- From: `Destroyed`
- On: `ClassifyBridgeRejectionRecovery`(rejection_cause)
- Guards:
  - `rejection_recoverable_by_rebind`
- Emits: `BridgeRejectionRecoveryClassified`
- To: `Destroyed`

### `ClassifyBridgeRejectionRecoveryFatalRunning`
- From: `Running`
- On: `ClassifyBridgeRejectionRecovery`(rejection_cause)
- Guards:
  - `rejection_fatal`
- Emits: `BridgeRejectionRecoveryClassified`
- To: `Running`

### `ClassifyBridgeRejectionRecoveryFatalStopped`
- From: `Stopped`
- On: `ClassifyBridgeRejectionRecovery`(rejection_cause)
- Guards:
  - `rejection_fatal`
- Emits: `BridgeRejectionRecoveryClassified`
- To: `Stopped`

### `ClassifyBridgeRejectionRecoveryFatalCompleted`
- From: `Completed`
- On: `ClassifyBridgeRejectionRecovery`(rejection_cause)
- Guards:
  - `rejection_fatal`
- Emits: `BridgeRejectionRecoveryClassified`
- To: `Completed`

### `ClassifyBridgeRejectionRecoveryFatalDestroyed`
- From: `Destroyed`
- On: `ClassifyBridgeRejectionRecovery`(rejection_cause)
- Guards:
  - `rejection_fatal`
- Emits: `BridgeRejectionRecoveryClassified`
- To: `Destroyed`

### `ClassifyPendingSupervisorAcceptanceNotConfirmedRunning`
- From: `Running`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_not_confirmed_reattempt`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Running`

### `ClassifyPendingSupervisorAcceptanceNotConfirmedStopped`
- From: `Stopped`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_not_confirmed_reattempt`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Stopped`

### `ClassifyPendingSupervisorAcceptanceNotConfirmedCompleted`
- From: `Completed`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_not_confirmed_reattempt`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Completed`

### `ClassifyPendingSupervisorAcceptanceNotConfirmedDestroyed`
- From: `Destroyed`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_not_confirmed_reattempt`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Destroyed`

### `ClassifyPendingSupervisorAcceptanceStaleRunning`
- From: `Running`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_stale_authority`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Running`

### `ClassifyPendingSupervisorAcceptanceStaleStopped`
- From: `Stopped`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_stale_authority`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Stopped`

### `ClassifyPendingSupervisorAcceptanceStaleCompleted`
- From: `Completed`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_stale_authority`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Completed`

### `ClassifyPendingSupervisorAcceptanceStaleDestroyed`
- From: `Destroyed`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_stale_authority`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Destroyed`

### `ClassifyPendingSupervisorAcceptanceFatalRunning`
- From: `Running`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_fatal`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Running`

### `ClassifyPendingSupervisorAcceptanceFatalStopped`
- From: `Stopped`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_fatal`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Stopped`

### `ClassifyPendingSupervisorAcceptanceFatalCompleted`
- From: `Completed`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_fatal`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Completed`

### `ClassifyPendingSupervisorAcceptanceFatalDestroyed`
- From: `Destroyed`
- On: `ClassifyPendingSupervisorAcceptance`(rejection_cause)
- Guards:
  - `pending_acceptance_fatal`
- Emits: `PendingSupervisorAcceptanceClassified`
- To: `Destroyed`

### `ClassifyIdentityReconciliationRunning`
- From: `Running`
- On: `ClassifyIdentityReconciliation`(intent, lease, replacement, external_binding_required, initial_delivery_required, session_creation_receipt, retirement_receipt, session, runtime, member, external_binding_receipt, external_trust, external_ceremony, initial_delivery_receipt, initial_delivery, wiring)
- Emits: `IdentityReconciliationClassified`
- To: `Running`

### `ClassifyIdentityReconciliationStopped`
- From: `Stopped`
- On: `ClassifyIdentityReconciliation`(intent, lease, replacement, external_binding_required, initial_delivery_required, session_creation_receipt, retirement_receipt, session, runtime, member, external_binding_receipt, external_trust, external_ceremony, initial_delivery_receipt, initial_delivery, wiring)
- Emits: `IdentityReconciliationClassified`
- To: `Stopped`

### `ClassifyIdentityReconciliationCompleted`
- From: `Completed`
- On: `ClassifyIdentityReconciliation`(intent, lease, replacement, external_binding_required, initial_delivery_required, session_creation_receipt, retirement_receipt, session, runtime, member, external_binding_receipt, external_trust, external_ceremony, initial_delivery_receipt, initial_delivery, wiring)
- Emits: `IdentityReconciliationClassified`
- To: `Completed`

### `ClassifyIdentityReconciliationDestroyed`
- From: `Destroyed`
- On: `ClassifyIdentityReconciliation`(intent, lease, replacement, external_binding_required, initial_delivery_required, session_creation_receipt, retirement_receipt, session, runtime, member, external_binding_receipt, external_trust, external_ceremony, initial_delivery_receipt, initial_delivery, wiring)
- Emits: `IdentityReconciliationClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureProfileNotFoundRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `profile_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureProfileNotFoundStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `profile_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureProfileNotFoundCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `profile_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureProfileNotFoundDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `profile_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureMemberNotFoundRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureMemberNotFoundStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureMemberNotFoundCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureMemberNotFoundDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureMemberAlreadyExistsRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_already_exists`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureMemberAlreadyExistsStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_already_exists`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureMemberAlreadyExistsCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_already_exists`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureMemberAlreadyExistsDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_already_exists`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureNotExternallyAddressableRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `not_externally_addressable`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureNotExternallyAddressableStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `not_externally_addressable`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureNotExternallyAddressableCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `not_externally_addressable`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureNotExternallyAddressableDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `not_externally_addressable`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureInvalidTransitionRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `invalid_transition`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureInvalidTransitionStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `invalid_transition`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureInvalidTransitionCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `invalid_transition`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureInvalidTransitionDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `invalid_transition`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureWiringErrorRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `wiring_error`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureWiringErrorStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `wiring_error`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureWiringErrorCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `wiring_error`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureWiringErrorDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `wiring_error`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureBridgeCommandRejectedRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `bridge_command_rejected`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureBridgeCommandRejectedStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `bridge_command_rejected`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureBridgeCommandRejectedCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `bridge_command_rejected`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureBridgeCommandRejectedDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `bridge_command_rejected`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureMemberRestoreFailedRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_restore_failed`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureMemberRestoreFailedStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_restore_failed`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureMemberRestoreFailedCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_restore_failed`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureMemberRestoreFailedDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `member_restore_failed`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureKickoffWaitTimedOutRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `kickoff_wait_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureKickoffWaitTimedOutStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `kickoff_wait_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureKickoffWaitTimedOutCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `kickoff_wait_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureKickoffWaitTimedOutDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `kickoff_wait_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureReadyWaitTimedOutRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `ready_wait_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureReadyWaitTimedOutStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `ready_wait_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureReadyWaitTimedOutCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `ready_wait_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureReadyWaitTimedOutDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `ready_wait_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureDefinitionErrorRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `definition_error`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureDefinitionErrorStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `definition_error`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureDefinitionErrorCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `definition_error`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureDefinitionErrorDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `definition_error`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureFlowNotFoundRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureFlowNotFoundStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureFlowNotFoundCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureFlowNotFoundDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureFlowFailedRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_failed`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureFlowFailedStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_failed`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureFlowFailedCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_failed`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureFlowFailedDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_failed`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureRunNotFoundRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `run_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureRunNotFoundStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `run_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureRunNotFoundCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `run_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureRunNotFoundDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `run_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureRunCanceledRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `run_canceled`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureRunCanceledStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `run_canceled`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureRunCanceledCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `run_canceled`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureRunCanceledDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `run_canceled`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureFlowTurnTimedOutRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_turn_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureFlowTurnTimedOutStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_turn_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureFlowTurnTimedOutCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_turn_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureFlowTurnTimedOutDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `flow_turn_timed_out`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureFrameDepthLimitExceededRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `frame_depth_limit_exceeded`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureFrameDepthLimitExceededStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `frame_depth_limit_exceeded`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureFrameDepthLimitExceededCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `frame_depth_limit_exceeded`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureFrameDepthLimitExceededDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `frame_depth_limit_exceeded`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureFrameAtomicPersistenceUnavailableRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `frame_atomic_persistence_unavailable`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureFrameAtomicPersistenceUnavailableStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `frame_atomic_persistence_unavailable`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureFrameAtomicPersistenceUnavailableCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `frame_atomic_persistence_unavailable`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureFrameAtomicPersistenceUnavailableDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `frame_atomic_persistence_unavailable`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureSpecRevisionConflictRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `spec_revision_conflict`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureSpecRevisionConflictStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `spec_revision_conflict`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureSpecRevisionConflictCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `spec_revision_conflict`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureSpecRevisionConflictDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `spec_revision_conflict`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureSchemaValidationRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `schema_validation`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureSchemaValidationStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `schema_validation`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureSchemaValidationCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `schema_validation`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureSchemaValidationDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `schema_validation`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureInsufficientTargetsRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `insufficient_targets`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureInsufficientTargetsStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `insufficient_targets`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureInsufficientTargetsCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `insufficient_targets`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureInsufficientTargetsDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `insufficient_targets`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureTopologyViolationRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `topology_violation`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureTopologyViolationStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `topology_violation`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureTopologyViolationCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `topology_violation`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureTopologyViolationDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `topology_violation`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureBridgeDeliveryRejectedRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `bridge_delivery_rejected`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureBridgeDeliveryRejectedStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `bridge_delivery_rejected`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureBridgeDeliveryRejectedCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `bridge_delivery_rejected`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureBridgeDeliveryRejectedDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `bridge_delivery_rejected`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureSupervisorEscalationRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `supervisor_escalation`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureSupervisorEscalationStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `supervisor_escalation`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureSupervisorEscalationCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `supervisor_escalation`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureSupervisorEscalationDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `supervisor_escalation`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureUnsupportedForModeRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `unsupported_for_mode`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureUnsupportedForModeStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `unsupported_for_mode`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureUnsupportedForModeCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `unsupported_for_mode`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureUnsupportedForModeDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `unsupported_for_mode`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureMissingMemberCapabilityRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `missing_member_capability`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureMissingMemberCapabilityStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `missing_member_capability`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureMissingMemberCapabilityCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `missing_member_capability`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureMissingMemberCapabilityDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `missing_member_capability`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureResetBarrierRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `reset_barrier`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureResetBarrierStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `reset_barrier`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureResetBarrierCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `reset_barrier`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureResetBarrierDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `reset_barrier`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureStorageErrorRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `storage_error`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureStorageErrorStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `storage_error`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureStorageErrorCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `storage_error`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureStorageErrorDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `storage_error`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureSessionErrorRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `session_error`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureSessionErrorStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `session_error`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureSessionErrorCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `session_error`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureSessionErrorDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `session_error`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureCommsErrorRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `comms_error`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureCommsErrorStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `comms_error`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureCommsErrorCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `comms_error`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureCommsErrorDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `comms_error`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureCallbackPendingRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `callback_pending`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureCallbackPendingStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `callback_pending`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureCallbackPendingCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `callback_pending`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureCallbackPendingDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `callback_pending`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureStaleFenceTokenRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `stale_fence_token`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureStaleFenceTokenStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `stale_fence_token`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureStaleFenceTokenCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `stale_fence_token`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureStaleFenceTokenDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `stale_fence_token`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureStaleEventCursorRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `stale_event_cursor`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureStaleEventCursorStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `stale_event_cursor`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureStaleEventCursorCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `stale_event_cursor`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureStaleEventCursorDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `stale_event_cursor`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureWorkNotFoundRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `work_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureWorkNotFoundStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `work_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureWorkNotFoundCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `work_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureWorkNotFoundDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `work_not_found`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `ClassifySpawnManyFailureInternalRunning`
- From: `Running`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `internal`
- Emits: `SpawnManyFailureClassified`
- To: `Running`

### `ClassifySpawnManyFailureInternalStopped`
- From: `Stopped`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `internal`
- Emits: `SpawnManyFailureClassified`
- To: `Stopped`

### `ClassifySpawnManyFailureInternalCompleted`
- From: `Completed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `internal`
- Emits: `SpawnManyFailureClassified`
- To: `Completed`

### `ClassifySpawnManyFailureInternalDestroyed`
- From: `Destroyed`
- On: `ClassifySpawnManyFailure`(observation)
- Guards:
  - `internal`
- Emits: `SpawnManyFailureClassified`
- To: `Destroyed`

### `CommitSpawnMembershipFresh`
- From: `Running`
- On: `CommitSpawnMembership`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, member_peer_endpoint, spec_digest_echo, ack_engine_version, placed_spawn_id, provision_operation_id, definition_wiring_exempt)
- Guards:
  - `spawn_exec_opened`
  - `name_not_reserved`
  - `pending_entry_publishes_its_accepted_activation`
  - `ack_fields_absent`
  - `no_prior_session_binding`
  - `current_binding_absent`
  - `generation_is_next`
  - `replacing_absent`
  - `bridge_session_present`
- Emits: `RequestRuntimeBinding`, `AppendLifecycleJournal`, `MemberSessionBindingChanged`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`
- To: `Running`

### `CommitSpawnMembershipFreshPeerOnly`
- From: `Running`
- On: `CommitSpawnMembership`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, member_peer_endpoint, spec_digest_echo, ack_engine_version, placed_spawn_id, provision_operation_id, definition_wiring_exempt)
- Guards:
  - `spawn_exec_opened`
  - `name_not_reserved`
  - `pending_entry_publishes_its_accepted_activation`
  - `ack_fields_absent`
  - `no_prior_session_binding`
  - `current_binding_absent`
  - `generation_is_next`
  - `replacing_absent`
  - `bridge_session_absent`
- Emits: `AppendLifecycleJournal`, `EmitMemberLifecycleNotice`
- To: `Running`

### `CommitSpawnMembershipRemote`
- From: `Running`
- On: `CommitSpawnMembership`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, member_peer_endpoint, spec_digest_echo, ack_engine_version, placed_spawn_id, provision_operation_id, definition_wiring_exempt)
- Guards:
  - `spawn_exec_materialize_pending`
  - `name_not_reserved`
  - `pending_entry_publishes_its_accepted_activation`
  - `placement_present`
  - `placed_not_exempt`
  - `no_prior_session_binding`
  - `current_binding_absent`
  - `generation_is_next`
  - `replacing_absent`
  - `bridge_session_present`
  - `ack_endpoint_present`
  - `ack_peer_id_unowned`
  - `ack_peer_id_is_not_host`
  - `placed_spawn_id_matches`
  - `placed_generation_matches`
  - `placed_fence_matches`
  - `placed_host_matches`
  - `placed_host_binding_generation_current`
  - `provision_operation_id_matches_pending`
  - `spec_digest_echo_matches`
  - `engine_version_matches_bound_host`
- Emits: `CommitPlacedSpawnCarrier`, `AppendLifecycleJournal`, `MemberSessionBindingChanged`, `MemberPeerRegistered`, `EmitMemberLifecycleNotice`
- To: `Running`

### `BeginSpawnExecFresh`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody, created_custody, member_work_orders_required)
- Guards:
  - `lifecycle_origin_open`
  - `placement_absent`
  - `placed_spawn_attempt_absent`
  - `effective_profile_override_presence_local`
  - `effective_model_override_presence_local`
  - `no_pending_placed_spawn`
  - `no_current_placed_spawn`
  - `no_placed_carrier_cleanup`
  - `coordinator_bound`
  - `spawn_exec_settled`
  - `no_prior_session_binding`
  - `current_binding_absent`
  - `entry_name_free`
  - `name_not_reserved`
  - `generation_is_next`
  - `replacing_absent`
  - `identity_not_external_peer`
  - `spawn_profile_name_authorized`
  - `spawn_profile_authorized`
  - `spawn_profile_addressability_authorized`
  - `bridge_session_present`
- To: `Running`

### `BeginSpawnExecFreshPeerOnly`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody, created_custody)
- Guards:
  - `lifecycle_origin_open`
  - `placement_absent`
  - `placed_spawn_attempt_absent`
  - `effective_profile_override_presence_local`
  - `effective_model_override_presence_local`
  - `no_pending_placed_spawn`
  - `no_current_placed_spawn`
  - `no_placed_carrier_cleanup`
  - `coordinator_bound`
  - `spawn_exec_settled`
  - `no_prior_session_binding`
  - `current_binding_absent`
  - `entry_name_free`
  - `name_not_reserved`
  - `generation_is_next`
  - `replacing_absent`
  - `identity_not_external_peer`
  - `spawn_profile_name_authorized`
  - `spawn_profile_authorized`
  - `spawn_profile_addressability_authorized`
  - `bridge_session_absent`
- To: `Running`

### `BeginSpawnExecDeniedNonPortableRustBundles`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `rust_bundles_present`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedNonPortablePerSpawnExternalTools`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `per_spawn_external_tools_present`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedNonPortableMobDefaultExternalTools`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `mob_default_external_tools_present`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedNonPortableDefaultLlmClientOverride`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `default_llm_client_override_present`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedNonPortableHostSurfaceMcpAllowlist`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `host_surface_mcp_allowlist_present`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedNonPortableInheritedToolFilter`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `inherited_tool_filter_present`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedNonPortableWorkgraphTools`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `workgraph_required`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedSecretBearingShellEnv`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `shell_env_present`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedSecretBearingMcpStdioEnv`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `mcp_stdio_env_present`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedSecretBearingMcpHttpHeaders`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `mcp_http_headers_present`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedHostNotBound`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `portability_clean`
  - `host_not_bound`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedMissingCapabilityAutonomousMembers`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `portability_clean`
  - `host_bound`
  - `host_binding_generation_positive`
  - `autonomous_members_missing`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedMissingCapabilityDurableSessions`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `portability_clean`
  - `host_bound`
  - `autonomous_members_satisfied`
  - `durable_sessions_missing`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedMissingCapabilityTrackedInputCancel`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `portability_clean`
  - `host_bound`
  - `autonomous_members_satisfied`
  - `tracked_input_cancel_missing`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedMissingCapabilityProtocolV4`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `portability_clean`
  - `host_bound`
  - `tracked_turn_capabilities_satisfied`
  - `protocol_v4_missing`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedMissingCapabilityMemoryStore`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `portability_clean`
  - `host_bound`
  - `autonomous_members_satisfied`
  - `memory_store_missing`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedMissingCapabilityMcp`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody)
- Guards:
  - `placement_present`
  - `portability_clean`
  - `host_bound`
  - `autonomous_members_satisfied`
  - `memory_store_satisfied`
  - `mcp_missing`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedMissingCapabilityMemberWorkOrders`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody, member_work_orders_required)
- Guards:
  - `placement_present`
  - `portability_clean`
  - `host_bound`
  - `autonomous_members_satisfied`
  - `memory_store_satisfied`
  - `mcp_satisfied`
  - `member_work_orders_missing`
- Emits: `SpawnMemberWorkOrdersNotDeclared`
- To: `Running`

### `BeginSpawnExecDeniedOwnerBridgeAbsent`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody, member_work_orders_required)
- Guards:
  - `placement_present`
  - `portability_clean`
  - `host_bound`
  - `autonomous_members_satisfied`
  - `memory_store_satisfied`
  - `mcp_satisfied`
  - `member_work_orders_satisfied`
  - `owner_bridge_absent`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedResumePlacementMismatch`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody, member_work_orders_required)
- Guards:
  - `placement_present`
  - `portability_clean`
  - `host_bound`
  - `autonomous_members_satisfied`
  - `memory_store_satisfied`
  - `mcp_satisfied`
  - `member_work_orders_satisfied`
  - `owner_bridge_present`
  - `resume_placement_mismatch`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecDeniedDigestAbsent`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody, member_work_orders_required)
- Guards:
  - `placement_present`
  - `portability_clean`
  - `host_bound`
  - `autonomous_members_satisfied`
  - `memory_store_satisfied`
  - `mcp_satisfied`
  - `member_work_orders_satisfied`
  - `owner_bridge_present`
  - `resume_placement_consistent`
  - `resolved_spec_digest_absent`
- Emits: `SpawnMemberAdmissionResolved`
- To: `Running`

### `BeginSpawnExecRemote`
- From: `Running`
- On: `BeginSpawnExec`(agent_identity, agent_runtime_id, fence_token, generation, profile_material_digest, external_addressable, runtime_mode, bridge_session_id, replacing, placement, workgraph_required, rust_bundles_present, per_spawn_external_tools_present, mob_default_external_tools_present, default_llm_client_override_present, host_surface_mcp_allowlist_present, inherited_tool_filter_present, shell_env_present, mcp_stdio_env_present, mcp_http_headers_present, memory_required, mcp_required, resume_session_id, placed_spawn_id, placed_provision_operation_id, placed_operation_owner_session_id, effective_profile_override_present, effective_model_override_present, entry_custody, created_custody, member_work_orders_required)
- Guards:
  - `lifecycle_origin_open`
  - `placement_present`
  - `entry_name_free`
  - `name_not_reserved`
  - `placed_custody_hosted_on_first_use`
  - `placed_spawn_id_present`
  - `placed_operation_owner_present`
  - `portability_clean`
  - `host_bound`
  - `autonomous_members_satisfied`
  - `memory_store_satisfied`
  - `mcp_satisfied`
  - `member_work_orders_satisfied`
  - `owner_bridge_present`
  - `operation_owner_is_owner_bridge`
  - `resume_placement_consistent`
  - `resolved_spec_digest_present`
  - `coordinator_bound`
  - `spawn_exec_settled`
  - `no_pending_placed_spawn`
  - `no_current_placed_spawn`
  - `no_placed_carrier_cleanup`
  - `no_prior_session_binding`
  - `current_binding_absent`
  - `generation_is_next`
  - `replacing_absent`
  - `bridge_session_absent`
  - `identity_not_external_peer`
  - `spawn_profile_name_authorized`
  - `spawn_profile_authorized`
  - `spawn_profile_addressability_authorized`
- Emits: `PersistPendingPlacedSpawn`, `RequestMemberMaterialization`, `OwedMemberWakesRecorded`
- To: `Running`

### `RecordMemberMaterializationFailureRunning`
- From: `Running`
- On: `RecordMemberMaterializationFailure`(agent_identity, kind)
- Guards:
  - `spawn_exec_materialize_pending`
- To: `Running`

### `CommitSpawnActivationFinalRunning`
- From: `Running`
- On: `CommitSpawnActivation`(agent_identity)
- Guards:
  - `spawn_exec_membership_committed`
- To: `Running`

### `CommitSpawnActivationFinalStopped`
- From: `Stopped`
- On: `CommitSpawnActivation`(agent_identity)
- Guards:
  - `spawn_exec_membership_committed`
- To: `Stopped`

### `CommitSpawnActivationFinalCompleted`
- From: `Completed`
- On: `CommitSpawnActivation`(agent_identity)
- Guards:
  - `spawn_exec_membership_committed`
- To: `Completed`

### `CommitSpawnActivationLateArrivalRunning`
- From: `Running`
- On: `CommitSpawnActivation`(agent_identity)
- Guards:
  - `not_committed`
- To: `Running`

### `CommitSpawnActivationLateArrivalStopped`
- From: `Stopped`
- On: `CommitSpawnActivation`(agent_identity)
- Guards:
  - `not_committed`
- To: `Stopped`

### `CommitSpawnActivationLateArrivalCompleted`
- From: `Completed`
- On: `CommitSpawnActivation`(agent_identity)
- Guards:
  - `not_committed`
- To: `Completed`

### `CommitSpawnActivationDestroyed`
- From: `Destroyed`
- On: `CommitSpawnActivation`(agent_identity)
- To: `Destroyed`

### `AbortSpawnExecActiveRunning`
- From: `Running`
- On: `AbortSpawnExec`(agent_identity)
- Guards:
  - `spawn_exec_in_flight`
  - `not_materialize_pending`
- To: `Running`

### `AbortSpawnExecActiveStopped`
- From: `Stopped`
- On: `AbortSpawnExec`(agent_identity)
- Guards:
  - `spawn_exec_in_flight`
  - `not_materialize_pending`
- To: `Stopped`

### `AbortSpawnExecActiveCompleted`
- From: `Completed`
- On: `AbortSpawnExec`(agent_identity)
- Guards:
  - `spawn_exec_in_flight`
  - `not_materialize_pending`
- To: `Completed`

### `AbortSpawnExecMaterializePendingRunning`
- From: `Running`
- On: `AbortSpawnExec`(agent_identity)
- Guards:
  - `spawn_exec_materialize_pending`
- Emits: `PlacedCarrierCleanupRequested`
- To: `Running`

### `AbortSpawnExecMaterializePendingStopped`
- From: `Stopped`
- On: `AbortSpawnExec`(agent_identity)
- Guards:
  - `spawn_exec_materialize_pending`
- Emits: `PlacedCarrierCleanupRequested`
- To: `Stopped`

### `AbortSpawnExecMaterializePendingCompleted`
- From: `Completed`
- On: `AbortSpawnExec`(agent_identity)
- Guards:
  - `spawn_exec_materialize_pending`
- Emits: `PlacedCarrierCleanupRequested`
- To: `Completed`

### `AbortSpawnExecLateArrivalRunning`
- From: `Running`
- On: `AbortSpawnExec`(agent_identity)
- Guards:
  - `spawn_exec_settled`
- To: `Running`

### `AbortSpawnExecLateArrivalStopped`
- From: `Stopped`
- On: `AbortSpawnExec`(agent_identity)
- Guards:
  - `spawn_exec_settled`
- To: `Stopped`

### `AbortSpawnExecLateArrivalCompleted`
- From: `Completed`
- On: `AbortSpawnExec`(agent_identity)
- Guards:
  - `spawn_exec_settled`
- To: `Completed`

### `AbortSpawnExecDestroyed`
- From: `Destroyed`
- On: `AbortSpawnExec`(agent_identity)
- To: `Destroyed`

### `AuthorizePlacedCarrierCleanupActiveRunning`
- From: `Running`
- On: `AuthorizePlacedCarrierCleanup`(obligation)
- Guards:
  - `cleanup_pending`
- Emits: `PlacedCarrierCleanupAuthorized`
- To: `Running`

### `AuthorizePlacedCarrierCleanupActiveStopped`
- From: `Stopped`
- On: `AuthorizePlacedCarrierCleanup`(obligation)
- Guards:
  - `cleanup_pending`
- Emits: `PlacedCarrierCleanupAuthorized`
- To: `Stopped`

### `AuthorizePlacedCarrierCleanupActiveCompleted`
- From: `Completed`
- On: `AuthorizePlacedCarrierCleanup`(obligation)
- Guards:
  - `cleanup_pending`
- Emits: `PlacedCarrierCleanupAuthorized`
- To: `Completed`

### `ResolvePlacedCarrierCleanupActiveRunning`
- From: `Running`
- On: `ResolvePlacedCarrierCleanup`(obligation)
- Guards:
  - `cleanup_pending`
- Emits: `PlacedCarrierCleanupResolved`
- To: `Running`

### `ResolvePlacedCarrierCleanupActiveStopped`
- From: `Stopped`
- On: `ResolvePlacedCarrierCleanup`(obligation)
- Guards:
  - `cleanup_pending`
- Emits: `PlacedCarrierCleanupResolved`
- To: `Stopped`

### `ResolvePlacedCarrierCleanupActiveCompleted`
- From: `Completed`
- On: `ResolvePlacedCarrierCleanup`(obligation)
- Guards:
  - `cleanup_pending`
- Emits: `PlacedCarrierCleanupResolved`
- To: `Completed`

### `ResolvePlacedCarrierCleanupLateArrivalRunning`
- From: `Running`
- On: `ResolvePlacedCarrierCleanup`(obligation)
- Guards:
  - `cleanup_absent`
- To: `Running`

### `ResolvePlacedCarrierCleanupLateArrivalStopped`
- From: `Stopped`
- On: `ResolvePlacedCarrierCleanup`(obligation)
- Guards:
  - `cleanup_absent`
- To: `Stopped`

### `ResolvePlacedCarrierCleanupLateArrivalCompleted`
- From: `Completed`
- On: `ResolvePlacedCarrierCleanup`(obligation)
- Guards:
  - `cleanup_absent`
- To: `Completed`

### `AuthorizePlacedCarrierCleanupDestroyed`
- From: `Destroyed`
- On: `AuthorizePlacedCarrierCleanup`(obligation)
- To: `Destroyed`

### `ResolvePlacedCarrierCleanupDestroyed`
- From: `Destroyed`
- On: `ResolvePlacedCarrierCleanup`(obligation)
- To: `Destroyed`

### `AuthorizeSpawnProfileRunning`
- From: `Running`
- On: `AuthorizeSpawnProfile`(agent_identity, profile_name, model, profile_material_digest, tool_config_digest, skills_digest, provider_params_digest, output_schema_digest, external_addressable, resolved_spec_digest)
- Guards:
  - `lifecycle_origin_open`
  - `coordinator_bound`
  - `grant_for_a_spawn_seat_or_rotation`
- Emits: `SpawnProfileAuthorized`
- To: `Running`

### `EnsureMemberRunningExisting`
- From: `Running`
- On: `EnsureMember`(agent_identity)
- Guards:
  - `lifecycle_origin_open`
  - `coordinator_bound`
  - `identity_present`
- Emits: `MemberRetainRequired`
- To: `Running`

### `EnsureMemberRunningMissing`
- From: `Running`
- On: `EnsureMember`(agent_identity)
- Guards:
  - `lifecycle_origin_open`
  - `coordinator_bound`
  - `identity_absent`
  - `not_an_identity_entry`
  - `name_not_reserved`
- Emits: `MemberSpawnRequired`
- To: `Running`

### `RecoverPendingPlacedSpawnRunning`
- From: `Running`
- On: `RecoverPendingPlacedSpawn`(spawn_id, agent_identity, generation, fence_token, host_id, host_binding_generation, spec_digest, runtime_mode, provision_operation_id, operation_owner_session_id)
- Guards:
  - `owner_bridge_present`
  - `host_binding_generation_positive`
  - `host_binding_generation_observed`
  - `identity_not_live`
  - `pending_attempt_absent`
  - `committed_attempt_absent`
  - `cleanup_absent`
- Emits: `PlacedCarrierCleanupRequested`
- To: `Running`

### `RecoverCommittedPlacedSpawnRunning`
- From: `Running`
- On: `RecoverCommittedPlacedSpawn`(spawn_id, agent_identity, agent_runtime_id, generation, fence_token, host_id, host_binding_generation, member_session_id, member_peer_endpoint, profile_name, runtime_mode, external_addressable, provision_operation_id, operation_owner_session_id, member_work_orders)
- Guards:
  - `owner_bridge_present`
  - `operation_owner_is_owner_bridge`
  - `host_binding_generation_positive`
  - `host_binding_generation_observed`
  - `identity_not_recovered`
  - `name_not_tombstoned`
  - `entry_not_archived`
  - `runtime_not_recovered`
  - `generation_ascends`
  - `pending_attempt_absent`
  - `committed_attempt_absent`
  - `cleanup_absent`
  - `member_peer_id_unowned`
  - `member_peer_id_is_not_host`
- To: `Running`

### `PromoteCommittedPlacedSpawnCarrierBindingRunning`
- From: `Running`
- On: `PromoteCommittedPlacedSpawnCarrierBinding`(spawn_id, agent_identity, generation, fence_token, host_id, expected_host_binding_generation, host_binding_generation)
- Guards:
  - `committed_spawn_exact`
  - `identity_generation_exact`
  - `identity_fence_exact`
  - `placement_host_exact`
  - `expected_carrier_binding_generation_exact`
  - `replacement_binding_generation_advances`
  - `replacement_host_bound`
  - `replacement_binding_generation_exact`
  - `pending_attempt_absent`
  - `cleanup_absent`
  - `placed_kickoff_custody_absent`
- Emits: `PromoteCommittedPlacedSpawnCarrierBinding`
- To: `Running`

### `RecoverPlacedCarrierCleanupRunning`
- From: `Running`
- On: `RecoverPlacedCarrierCleanup`(obligation)
- Guards:
  - `operation_owner_is_owner_bridge`
  - `cleanup_exact_absent`
  - `cleanup_identity_absent`
- Emits: `PlacedCarrierCleanupRequested`
- To: `Running`

### `RecoverPlacedCarrierCleanupAlreadyRunning`
- From: `Running`
- On: `RecoverPlacedCarrierCleanup`(obligation)
- Guards:
  - `operation_owner_is_owner_bridge`
  - `cleanup_exact_present`
- To: `Running`

### `RecoverRosterMemberRunning`
- From: `Running`
- On: `RecoverRosterMember`(agent_identity, agent_runtime_id, fence_token, generation, profile_name, runtime_mode, external_addressable)
- Guards:
  - `identity_not_recovered`
  - `name_not_tombstoned`
  - `entry_not_archived`
  - `runtime_not_recovered`
  - `generation_ascends`
- To: `Running`

### `RecoverRosterMemberAddressabilityRunning`
- From: `Running`
- On: `RecoverRosterMember`(agent_identity, agent_runtime_id, fence_token, generation, profile_name, runtime_mode, external_addressable)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `fence_token_matches`
  - `generation_matches`
- To: `Running`

### `RecoverMemberSessionBindingFreshRunning`
- From: `Running`
- On: `RecoverMemberSessionBinding`(agent_identity, agent_runtime_id, bridge_session_id, replacing)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `no_prior_session_binding`
  - `replacing_absent`
  - `operation_owner_not_ended`
  - `endpoint_present_after_seal`
- Emits: `MemberSessionBindingChanged`, `SessionProvisionOperationOwnerAuthorized`, `PublishWakeRoute`
- To: `Running`

### `RecoverMemberSessionBindingReplacingRunning`
- From: `Running`
- On: `RecoverMemberSessionBinding`(agent_identity, agent_runtime_id, bridge_session_id, replacing)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `prior_session_binding_present`
  - `replacing_present`
  - `replacing_matches_current`
  - `replacement_changes_binding`
  - `operation_owner_not_ended`
- Emits: `MemberSessionBindingChanged`, `SessionProvisionOperationOwnerAuthorized`, `PublishWakeRoute`
- To: `Running`

### `RecoverMemberSessionBindingAlreadyCurrentRunning`
- From: `Running`
- On: `RecoverMemberSessionBinding`(agent_identity, agent_runtime_id, bridge_session_id, replacing)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `prior_session_binding_present`
  - `binding_already_current`
  - `replacing_absent_or_current`
  - `operation_owner_not_ended`
- Emits: `SessionProvisionOperationOwnerAuthorized`
- To: `Running`

### `RecoverSpawnedMemberPeerEndpointFreshRunning`
- From: `Running`
- On: `RecoverSpawnedMemberPeerEndpoint`(agent_identity, agent_runtime_id, fence_token, generation, peer_endpoint)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `identity_fence_token_matches`
  - `runtime_fence_token_matches`
  - `generation_matches`
  - `member_peer_not_registered`
  - `member_endpoint_not_registered`
  - `prior_endpoint_history_absent`
  - `peer_id_available_for_identity`
- Emits: `MemberPeerRegistered`, `PublishWakeRoute`
- To: `Running`

### `RecoverSpawnedMemberPeerEndpointAlreadyCurrentRunning`
- From: `Running`
- On: `RecoverSpawnedMemberPeerEndpoint`(agent_identity, agent_runtime_id, fence_token, generation, peer_endpoint)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `identity_fence_token_matches`
  - `runtime_fence_token_matches`
  - `generation_matches`
  - `member_peer_registered`
  - `member_endpoint_registered`
  - `current_endpoint_matches`
  - `current_peer_id_matches`
- Emits: `MemberPeerRegistered`
- To: `Running`

### `RecoverMemberPeerEndpointFreshRunning`
- From: `Running`
- On: `RecoverMemberPeerEndpoint`(agent_identity, agent_runtime_id, bridge_session_id, peer_endpoint)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `member_not_retiring`
  - `session_binding_matches`
  - `member_peer_not_registered`
  - `member_endpoint_not_registered`
  - `prior_endpoint_history_absent`
  - `no_member_wiring_edges`
  - `no_external_peer_edges`
  - `peer_id_available_for_identity`
- Emits: `MemberPeerRegistered`, `PublishWakeRoute`
- To: `Running`

### `RecoverMemberPeerEndpointAlreadyCurrentRunning`
- From: `Running`
- On: `RecoverMemberPeerEndpoint`(agent_identity, agent_runtime_id, bridge_session_id, peer_endpoint)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `member_not_retiring`
  - `session_binding_matches`
  - `member_peer_registered`
  - `member_endpoint_registered`
  - `current_endpoint_matches_recovered`
  - `current_peer_id_matches_recovered`
- Emits: `MemberPeerRegistered`
- To: `Running`

### `RecoverMemberPeerEndpointChangedRunning`
- From: `Running`
- On: `RecoverMemberPeerEndpoint`(agent_identity, agent_runtime_id, bridge_session_id, peer_endpoint)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `member_not_retiring`
  - `session_binding_matches`
  - `member_peer_registered`
  - `member_endpoint_registered`
  - `current_peer_id_matches_endpoint`
  - `recovered_endpoint_changed`
  - `recovered_peer_id_changed`
  - `recovered_peer_id_available_for_identity`
  - `no_external_peer_edges`
- Emits: `MemberPeerRegistered`, `PublishWakeRoute`
- To: `Running`

### `RecoverRosterMemberResetRunning`
- From: `Running`
- On: `RecoverRosterMemberReset`(agent_identity, previous_agent_runtime_id, previous_generation, agent_runtime_id, fence_token, generation)
- Guards:
  - `previous_runtime_recovered`
  - `name_not_tombstoned`
  - `identity_recovered`
  - `previous_generation_matches_history`
  - `generation_ascends`
  - `fence_token_changes`
  - `replacement_runtime_not_recovered`
  - `previous_runtime_session_ingress_detach_closed`
  - `previous_runtime_not_retiring`
  - `previous_runtime_retirement_closed`
  - `previous_runtime_retire_refusal_closed`
  - `placed_kickoff_custody_absent`
  - `replay_not_sealed`
  - `member_not_materialized`
- To: `Running`

### `RecoverRosterMemberRetirementStartedReleasing`
- From: `Running`
- On: `RecoverRosterMemberRetirementStarted`(agent_identity, agent_runtime_id, generation, releasing, session_id, retiring_peer_endpoint, preserve_machine_topology)
- Guards:
  - `placement_absent`
  - `runtime_recovered`
  - `identity_binding_matches`
  - `generation_matches`
  - `releasing_present`
  - `session_matches_releasing`
  - `binding_matches_releasing`
  - `same_session_rotation_absent`
  - `retiring_peer_endpoint_consistent`
- To: `Running`

### `RecoverRosterMemberRetirementStartedReleasingAlreadyApplied`
- From: `Running`
- On: `RecoverRosterMemberRetirementStarted`(agent_identity, agent_runtime_id, generation, releasing, session_id, retiring_peer_endpoint, preserve_machine_topology)
- Guards:
  - `placement_absent`
  - `runtime_recovered`
  - `identity_binding_matches`
  - `generation_matches_retired_runtime`
  - `generation_matches`
  - `releasing_present`
  - `session_matches_releasing`
  - `binding_already_released`
  - `member_already_retiring`
  - `retirement_session_already_pending`
  - `ingress_detach_still_pending`
  - `retiring_peer_endpoint_consistent`
- To: `Running`

### `RecoverRosterMemberRetirementStartedPreservingBinding`
- From: `Running`
- On: `RecoverRosterMemberRetirementStarted`(agent_identity, agent_runtime_id, generation, releasing, session_id, retiring_peer_endpoint, preserve_machine_topology)
- Guards:
  - `placement_absent`
  - `runtime_recovered`
  - `identity_binding_matches`
  - `generation_matches`
  - `releasing_absent`
  - `session_present`
  - `binding_matches_session`
  - `retiring_peer_endpoint_consistent`
- To: `Running`

### `RecoverRosterMemberRetirementStartedPlaced`
- From: `Running`
- On: `RecoverRosterMemberRetirementStarted`(agent_identity, agent_runtime_id, generation, releasing, session_id, retiring_peer_endpoint, preserve_machine_topology)
- Guards:
  - `placement_present`
  - `runtime_recovered`
  - `identity_binding_matches`
  - `generation_matches`
  - `releasing_absent`
  - `session_present`
  - `binding_matches_session`
  - `retiring_peer_endpoint_consistent`
- To: `Running`

### `RecoverRosterMemberRetirementStartedPeerOnly`
- From: `Running`
- On: `RecoverRosterMemberRetirementStarted`(agent_identity, agent_runtime_id, generation, releasing, session_id, retiring_peer_endpoint, preserve_machine_topology)
- Guards:
  - `placement_absent`
  - `runtime_recovered`
  - `identity_binding_matches`
  - `generation_matches`
  - `releasing_absent`
  - `session_absent`
  - `binding_absent`
  - `retirement_session_absent`
  - `retiring_peer_endpoint_consistent`
- To: `Running`

### `ObserveRespawnTopologyPreservationStartedFresh`
- From: `Running`
- On: `ObserveRespawnTopologyPreservationStarted`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `preservation_not_recorded`
  - `abandonment_not_recorded`
- Emits: `WiringGraphChanged`
- To: `Running`

### `ObserveRespawnTopologyPreservationStartedAlreadyRecorded`
- From: `Running`
- On: `ObserveRespawnTopologyPreservationStarted`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `preservation_recorded`
- To: `Running`

### `ObserveRespawnTopologyPreservationStartedAbandoned`
- From: `Running`
- On: `ObserveRespawnTopologyPreservationStarted`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `preservation_not_recorded`
  - `abandonment_recorded`
- To: `Running`

### `ObserveRespawnTopologyAbandonedRetiringFresh`
- From: `Running`
- On: `ObserveRespawnTopologyAbandoned`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `abandonment_not_recorded`
- Emits: `AppendLifecycleJournal`
- To: `Running`

### `ObserveRespawnTopologyAbandonedRetiringAlreadyRecorded`
- From: `Running`
- On: `ObserveRespawnTopologyAbandoned`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `preservation_not_pending`
  - `abandonment_recorded`
- To: `Running`

### `ObserveRespawnTopologyAbandonedTerminalFresh`
- From: `Running`
- On: `ObserveRespawnTopologyAbandoned`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_absent`
  - `generation_matches_terminal_history`
  - `fence_token_matches_terminal_history`
  - `preservation_pending`
  - `abandonment_not_recorded`
- Emits: `WiringGraphChanged`, `AppendLifecycleJournal`, `IdentityEnded`
- To: `Running`

### `ObserveRespawnTopologyAbandonedTerminalAlreadyRecorded`
- From: `Running`
- On: `ObserveRespawnTopologyAbandoned`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_absent`
  - `generation_matches_terminal_history`
  - `fence_token_matches_terminal_history`
  - `preservation_not_pending`
  - `abandonment_recorded`
- To: `Running`

### `ObserveRespawnTopologyAbandonedTerminalRecoveredFresh`
- From: `Running`
- On: `ObserveRespawnTopologyAbandoned`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_absent`
  - `generation_matches_terminal_history`
  - `fence_token_matches_terminal_history`
  - `preservation_not_pending`
  - `abandonment_not_recorded`
- Emits: `IdentityEnded`
- To: `Running`

### `ObserveRespawnTopologyAbandonedStaleSuccessor`
- From: `Running`
- On: `ObserveRespawnTopologyAbandoned`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_rebound`
  - `different_runtime`
  - `successor_generation_differs`
- To: `Running`

### `ObserveRespawnTopologyAbandonedStaleEndedSuccessor`
- From: `Running`
- On: `ObserveRespawnTopologyAbandoned`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_absent`
  - `generation_not_terminal_history`
  - `later_generation_recorded`
- To: `Running`

### `ObserveRespawnTopologyAbandonedDestroyed`
- From: `Destroyed`
- On: `ObserveRespawnTopologyAbandoned`(agent_identity, agent_runtime_id, fence_token, generation)
- To: `Destroyed`

### `RecoverRemoteMemberRuntimeRetiredFreshRunning`
- From: `Running`
- On: `RecoverRemoteMemberRuntimeRetired`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_not_recorded`
- To: `Running`

### `RecoverRemoteMemberRuntimeRetiredFreshStopped`
- From: `Stopped`
- On: `RecoverRemoteMemberRuntimeRetired`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_not_recorded`
- To: `Stopped`

### `RecoverRemoteMemberRuntimeRetiredAlreadyRecordedRunning`
- From: `Running`
- On: `RecoverRemoteMemberRuntimeRetired`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
- To: `Running`

### `RecoverRemoteMemberRuntimeRetiredAlreadyRecordedStopped`
- From: `Stopped`
- On: `RecoverRemoteMemberRuntimeRetired`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
- To: `Stopped`

### `RecoverRemoteMemberSupervisorRevokedFreshRunning`
- From: `Running`
- On: `RecoverRemoteMemberSupervisorRevoked`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
  - `remote_supervisor_not_recorded`
- To: `Running`

### `RecoverRemoteMemberSupervisorRevokedFreshStopped`
- From: `Stopped`
- On: `RecoverRemoteMemberSupervisorRevoked`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
  - `remote_supervisor_not_recorded`
- To: `Stopped`

### `RecoverRemoteMemberSupervisorRevokedAlreadyRecordedRunning`
- From: `Running`
- On: `RecoverRemoteMemberSupervisorRevoked`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
  - `remote_supervisor_recorded`
- To: `Running`

### `RecoverRemoteMemberSupervisorRevokedAlreadyRecordedStopped`
- From: `Stopped`
- On: `RecoverRemoteMemberSupervisorRevoked`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
  - `remote_supervisor_recorded`
- To: `Stopped`

### `RecoverRosterMemberRetiredRunning`
- From: `Running`
- On: `RecoverRosterMemberRetired`(agent_identity, agent_runtime_id, generation, preserve_machine_topology, preservation_started, session_archived, hosted_incarnation)
- Guards:
  - `runtime_recovered`
  - `identity_binding_matches`
- To: `Running`

### `RecoverRosterMemberRetiringRunning`
- From: `Running`
- On: `RecoverRosterMemberRetiring`(agent_identity, agent_runtime_id, fence_token, generation, session_id, host_id)
- Guards:
  - `not_already_retiring`
  - `runtime_recovered`
  - `identity_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `session_binding_matches`
  - `placement_matches`
- To: `Running`

### `RecoverRosterMemberRetiringReplay`
- From: `Running`
- On: `RecoverRosterMemberRetiring`(agent_identity, agent_runtime_id, fence_token, generation, session_id, host_id)
- Guards:
  - `already_retiring`
  - `identity_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `session_binding_matches`
  - `placement_matches`
- To: `Running`

### `RecoverRosterMemberRetiredCurrentAlreadyAbsent`
- From: `Running`
- On: `RecoverRosterMemberRetired`(agent_identity, agent_runtime_id, generation, preserve_machine_topology, preservation_started, session_archived, hosted_incarnation)
- Guards:
  - `runtime_not_recovered`
  - `generation_matches_retired_runtime`
  - `current_binding_absent_or_matches`
- To: `Running`

### `RecoverRosterMemberRetiredStaleGeneration`
- From: `Running`
- On: `RecoverRosterMemberRetired`(agent_identity, agent_runtime_id)
- Guards:
  - `identity_remapped`
- To: `Running`

### `RecoverRosterMemberRetiredStaleIncarnation`
- From: `Running`
- On: `RecoverRosterMemberRetired`(agent_identity, agent_runtime_id, generation)
- Guards:
  - `identity_unmapped`
  - `generation_advanced`
- To: `Running`

### `RecoverMemberKickoffPending`
- From: `Running`
- On: `RecoverMemberKickoff`(member_id, phase, error)
- Guards:
  - `placed_kickoff_custody_absent`
  - `placed_kickoff_tombstone_absent`
  - `recover_pending_phase`
  - `recover_pending_without_error`
- To: `Running`

### `RecoverMemberKickoffStarting`
- From: `Running`
- On: `RecoverMemberKickoff`(member_id, phase, error)
- Guards:
  - `placed_kickoff_custody_absent`
  - `placed_kickoff_tombstone_absent`
  - `recover_starting_phase`
  - `recover_starting_without_error`
- To: `Running`

### `RecoverMemberKickoffCallbackPending`
- From: `Running`
- On: `RecoverMemberKickoff`(member_id, phase, error)
- Guards:
  - `placed_kickoff_custody_absent`
  - `placed_kickoff_tombstone_absent`
  - `recover_callback_pending_phase`
  - `recover_callback_pending_without_error`
- To: `Running`

### `RecoverMemberKickoffStarted`
- From: `Running`
- On: `RecoverMemberKickoff`(member_id, phase, error)
- Guards:
  - `placed_kickoff_custody_absent`
  - `placed_kickoff_tombstone_absent`
  - `recover_started_phase`
  - `recover_started_without_error`
- To: `Running`

### `RecoverMemberKickoffFailed`
- From: `Running`
- On: `RecoverMemberKickoff`(member_id, phase, error)
- Guards:
  - `placed_kickoff_custody_absent`
  - `placed_kickoff_tombstone_absent`
  - `recover_failed_phase`
  - `recover_failed_has_error`
- To: `Running`

### `RecoverMemberKickoffCancelled`
- From: `Running`
- On: `RecoverMemberKickoff`(member_id, phase, error)
- Guards:
  - `placed_kickoff_custody_absent`
  - `placed_kickoff_tombstone_absent`
  - `recover_cancelled_phase`
  - `recover_cancelled_without_error`
- To: `Running`

### `RecoverObjectiveBinding`
- From: `Running`
- On: `RecoverObjectiveBinding`(member_id, objective_id)
- Guards:
  - `placed_kickoff_custody_absent_or_exact`
- To: `Running`

### `RecoverFinalizedPlacedKickoffRunning`
- From: `Running`
- On: `RecoverFinalizedPlacedKickoff`(obligation, outcome_kind, outcome_error, closure_kind)
- Guards:
  - `obligation_well_formed`
  - `current_committed_carrier_present`
  - `carrier_host_exact`
  - `carrier_binding_generation_exact`
  - `member_session_exact`
  - `member_generation_exact`
  - `member_fence_exact`
  - `member_autonomous`
  - `objective_exact`
  - `custody_absent`
  - `retained_obligation_absent`
  - `input_unbound`
  - `finalized_chain_matches_public_terminal`
- To: `Running`

### `BindObjectiveOwnerRunning`
- From: `Running`
- On: `BindObjectiveOwner`(owner_id, objective_id)
- Guards:
  - `lifecycle_origin_open`
  - `objective_owner_unbound`
- Emits: `PersistObjectiveOwnerBinding`
- To: `Running`

### `BindObjectiveOwnerIdempotentRunning`
- From: `Running`
- On: `BindObjectiveOwner`(owner_id, objective_id)
- Guards:
  - `objective_owner_matches`
- To: `Running`

### `RecoverObjectiveConclusion`
- From: `Running`
- On: `RecoverObjectiveConclusion`(member_id, objective_id, outcome)
- Guards:
  - `objective_belongs_to_lead`
- To: `Running`

### `ReconcileRunning`
- From: `Running`
- On: `Reconcile`(desired, retire_stale)
- Guards:
  - `lifecycle_origin_open`
- To: `Running`

### `ObserveRuntimeReady`
- From: `Running`
- On: `ObserveRuntimeReady`(agent_runtime_id, fence_token, runtime_epoch_id)
- Guards:
  - `current_binding_matches`
  - `fence_token_matches`
- To: `Running`

### `StartupMarkReadyRunning`
- From: `Running`
- On: `StartupMarkReady`(agent_runtime_id, fence_token)
- Guards:
  - `current_binding_matches`
  - `fence_token_matches`
- To: `Running`

### `StartupMarkReadyStopped`
- From: `Stopped`
- On: `StartupMarkReady`(agent_runtime_id, fence_token)
- Guards:
  - `current_binding_matches`
  - `fence_token_matches`
- To: `Stopped`

### `StartupMarkReadyCompleted`
- From: `Completed`
- On: `StartupMarkReady`(agent_runtime_id, fence_token)
- Guards:
  - `current_binding_matches`
  - `fence_token_matches`
- To: `Completed`

### `KickoffMarkPending`
- From: `Running`
- On: `KickoffMarkPending`(member_id, objective_id)
- Guards:
  - `lifecycle_origin_open`
  - `placed_kickoff_custody_absent`
  - `kickoff_not_started`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `KickoffMarkPendingReplayRunning`
- From: `Running`
- On: `KickoffMarkPending`(member_id, objective_id)
- Guards:
  - `already_pending`
  - `objective_exact`
- To: `Running`

### `KickoffMarkPendingReplayStopped`
- From: `Stopped`
- On: `KickoffMarkPending`(member_id, objective_id)
- Guards:
  - `already_pending`
  - `objective_exact`
- To: `Stopped`

### `KickoffMarkPendingReplayCompleted`
- From: `Completed`
- On: `KickoffMarkPending`(member_id, objective_id)
- Guards:
  - `already_pending`
  - `objective_exact`
- To: `Completed`

### `ConcludeObjectiveRunning`
- From: `Running`
- On: `ConcludeObjective`(member_id, objective_id, outcome)
- Guards:
  - `objective_belongs_to_lead`
  - `objective_not_concluded`
- Emits: `PersistObjectiveConclusion`
- To: `Running`

### `ConcludeObjectiveIdempotentRunning`
- From: `Running`
- On: `ConcludeObjective`(member_id, objective_id, outcome)
- Guards:
  - `objective_belongs_to_lead`
  - `objective_already_concluded`
  - `objective_outcome_matches`
- To: `Running`

### `KickoffMarkStarting`
- From: `Running`
- On: `KickoffMarkStarting`(member_id)
- Guards:
  - `lifecycle_origin_open`
  - `kickoff_pending`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `KickoffMarkStartingReplayRunning`
- From: `Running`
- On: `KickoffMarkStarting`(member_id)
- Guards:
  - `already_starting`
- To: `Running`

### `KickoffMarkStartingReplayStopped`
- From: `Stopped`
- On: `KickoffMarkStarting`(member_id)
- Guards:
  - `already_starting`
- To: `Stopped`

### `KickoffMarkStartingReplayCompleted`
- From: `Completed`
- On: `KickoffMarkStarting`(member_id)
- Guards:
  - `already_starting`
- To: `Completed`

### `StartPlacedKickoffFresh`
- From: `Running`
- On: `StartPlacedKickoff`(obligation)
- Guards:
  - `lifecycle_origin_open`
  - `obligation_well_formed`
  - `target_placed`
  - `target_host_bound`
  - `target_carrier_binding_active`
  - `target_host_binding_generation_exact`
  - `target_host_supports_tracked_turns`
  - `target_session_exact`
  - `target_runtime_present`
  - `target_runtime_live`
  - `target_not_retiring`
  - `target_autonomous`
  - `target_spawn_settled`
  - `target_not_reviving`
  - `target_materialization_healthy`
  - `target_carrier_cleanup_absent`
  - `current_generation`
  - `current_fence`
  - `kickoff_pending`
  - `objective_exact`
  - `input_unbound`
  - `correlation_available`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `StartPlacedKickoffPendingReplayRunning`
- From: `Running`
- On: `StartPlacedKickoff`(obligation)
- Guards:
  - `already_pending`
  - `retained_obligation_exact`
  - `input_exact`
  - `kickoff_active_or_cancelled`
- To: `Running`

### `StartPlacedKickoffPendingReplayStopped`
- From: `Stopped`
- On: `StartPlacedKickoff`(obligation)
- Guards:
  - `already_pending`
  - `retained_obligation_exact`
  - `input_exact`
  - `kickoff_active_or_cancelled`
- To: `Stopped`

### `StartPlacedKickoffPendingReplayCompleted`
- From: `Completed`
- On: `StartPlacedKickoff`(obligation)
- Guards:
  - `already_pending`
  - `retained_obligation_exact`
  - `input_exact`
  - `kickoff_active_or_cancelled`
- To: `Completed`

### `StartPlacedKickoffResolvedReplayRunning`
- From: `Running`
- On: `StartPlacedKickoff`(obligation)
- Guards:
  - `already_resolved`
  - `retained_obligation_exact`
  - `input_exact`
- To: `Running`

### `StartPlacedKickoffResolvedReplayStopped`
- From: `Stopped`
- On: `StartPlacedKickoff`(obligation)
- Guards:
  - `already_resolved`
  - `retained_obligation_exact`
  - `input_exact`
- To: `Stopped`

### `StartPlacedKickoffResolvedReplayCompleted`
- From: `Completed`
- On: `StartPlacedKickoff`(obligation)
- Guards:
  - `already_resolved`
  - `retained_obligation_exact`
  - `input_exact`
- To: `Completed`

### `StartPlacedKickoffFinalReplayRunning`
- From: `Running`
- On: `StartPlacedKickoff`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `retained_terminal_closure`
  - `kickoff_terminal`
- To: `Running`

### `StartPlacedKickoffFinalReplayStopped`
- From: `Stopped`
- On: `StartPlacedKickoff`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `retained_terminal_closure`
  - `kickoff_terminal`
- To: `Stopped`

### `StartPlacedKickoffFinalReplayCompleted`
- From: `Completed`
- On: `StartPlacedKickoff`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `retained_terminal_closure`
  - `kickoff_terminal`
- To: `Completed`

### `ResolvePlacedKickoffStartedFreshRunning`
- From: `Running`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `pending`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `ResolvePlacedKickoffStartedFreshStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `pending`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `ResolvePlacedKickoffStartedFreshCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `pending`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Completed`

### `ResolvePlacedKickoffStartedAfterCancellationRunning`
- From: `Running`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `pending`
  - `kickoff_cancelled`
- To: `Running`

### `ResolvePlacedKickoffStartedAfterCancellationStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `pending`
  - `kickoff_cancelled`
- To: `Stopped`

### `ResolvePlacedKickoffStartedAfterCancellationCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `pending`
  - `kickoff_cancelled`
- To: `Completed`

### `ResolvePlacedKickoffStartedReplayRunning`
- From: `Running`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Running`

### `ResolvePlacedKickoffStartedReplayStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Stopped`

### `ResolvePlacedKickoffStartedReplayCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Completed`

### `ResolvePlacedKickoffStartedFinalReplayRunning`
- From: `Running`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Running`

### `ResolvePlacedKickoffStartedFinalReplayStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Stopped`

### `ResolvePlacedKickoffStartedFinalReplayCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Completed`

### `ResolvePlacedKickoffStartedFinalReplayDestroyed`
- From: `Destroyed`
- On: `ResolvePlacedKickoffStarted`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Destroyed`

### `ResolvePlacedKickoffCallbackPendingFreshRunning`
- From: `Running`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `pending`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `ResolvePlacedKickoffCallbackPendingFreshStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `pending`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `ResolvePlacedKickoffCallbackPendingFreshCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `pending`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Completed`

### `ResolvePlacedKickoffCallbackPendingAfterCancellationRunning`
- From: `Running`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `pending`
  - `kickoff_cancelled`
- To: `Running`

### `ResolvePlacedKickoffCallbackPendingAfterCancellationStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `pending`
  - `kickoff_cancelled`
- To: `Stopped`

### `ResolvePlacedKickoffCallbackPendingAfterCancellationCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `pending`
  - `kickoff_cancelled`
- To: `Completed`

### `ResolvePlacedKickoffCallbackPendingReplayRunning`
- From: `Running`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Running`

### `ResolvePlacedKickoffCallbackPendingReplayStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Stopped`

### `ResolvePlacedKickoffCallbackPendingReplayCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Completed`

### `ResolvePlacedKickoffCallbackPendingFinalReplayRunning`
- From: `Running`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Running`

### `ResolvePlacedKickoffCallbackPendingFinalReplayStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Stopped`

### `ResolvePlacedKickoffCallbackPendingFinalReplayCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Completed`

### `ResolvePlacedKickoffCallbackPendingFinalReplayDestroyed`
- From: `Destroyed`
- On: `ResolvePlacedKickoffCallbackPending`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Destroyed`

### `ResolvePlacedKickoffFailedFreshRunning`
- From: `Running`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_starting`
- Emits: `PersistKickoffFailureUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `ResolvePlacedKickoffFailedFreshStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_starting`
- Emits: `PersistKickoffFailureUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `ResolvePlacedKickoffFailedFreshCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_starting`
- Emits: `PersistKickoffFailureUpdate`, `EmitKickoffLifecycleNotice`
- To: `Completed`

### `ResolvePlacedKickoffFailedAfterCancellationRunning`
- From: `Running`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_cancelled`
- To: `Running`

### `ResolvePlacedKickoffFailedAfterCancellationStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_cancelled`
- To: `Stopped`

### `ResolvePlacedKickoffFailedAfterCancellationCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_cancelled`
- To: `Completed`

### `ResolvePlacedKickoffFailedReplayRunning`
- From: `Running`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Running`

### `ResolvePlacedKickoffFailedReplayStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Stopped`

### `ResolvePlacedKickoffFailedReplayCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Completed`

### `ResolvePlacedKickoffFailedFinalReplayRunning`
- From: `Running`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Running`

### `ResolvePlacedKickoffFailedFinalReplayStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Stopped`

### `ResolvePlacedKickoffFailedFinalReplayCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Completed`

### `ResolvePlacedKickoffFailedFinalReplayDestroyed`
- From: `Destroyed`
- On: `ResolvePlacedKickoffFailed`(obligation, error)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Destroyed`

### `ResolvePlacedKickoffCancelledFreshRunning`
- From: `Running`
- On: `ResolvePlacedKickoffCancelled`(obligation)
- Guards:
  - `pending`
  - `kickoff_starting_or_cancelled`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `ResolvePlacedKickoffCancelledFreshStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffCancelled`(obligation)
- Guards:
  - `pending`
  - `kickoff_starting_or_cancelled`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `ResolvePlacedKickoffCancelledFreshCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffCancelled`(obligation)
- Guards:
  - `pending`
  - `kickoff_starting_or_cancelled`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Completed`

### `ResolvePlacedKickoffCancelledReplayRunning`
- From: `Running`
- On: `ResolvePlacedKickoffCancelled`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Running`

### `ResolvePlacedKickoffCancelledReplayStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffCancelled`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Stopped`

### `ResolvePlacedKickoffCancelledReplayCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffCancelled`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Completed`

### `ResolvePlacedKickoffCancelledFinalReplayRunning`
- From: `Running`
- On: `ResolvePlacedKickoffCancelled`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Running`

### `ResolvePlacedKickoffCancelledFinalReplayStopped`
- From: `Stopped`
- On: `ResolvePlacedKickoffCancelled`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Stopped`

### `ResolvePlacedKickoffCancelledFinalReplayCompleted`
- From: `Completed`
- On: `ResolvePlacedKickoffCancelled`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Completed`

### `ResolvePlacedKickoffCancelledFinalReplayDestroyed`
- From: `Destroyed`
- On: `ResolvePlacedKickoffCancelled`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `host_outcome_exact`
- To: `Destroyed`

### `RejectPlacedKickoffBeforeAdmissionFreshRunning`
- From: `Running`
- On: `RejectPlacedKickoffBeforeAdmission`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_starting`
  - `error_nonempty`
- Emits: `PersistKickoffFailureUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `RejectPlacedKickoffBeforeAdmissionFreshStopped`
- From: `Stopped`
- On: `RejectPlacedKickoffBeforeAdmission`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_starting`
  - `error_nonempty`
- Emits: `PersistKickoffFailureUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `RejectPlacedKickoffBeforeAdmissionFreshCompleted`
- From: `Completed`
- On: `RejectPlacedKickoffBeforeAdmission`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_starting`
  - `error_nonempty`
- Emits: `PersistKickoffFailureUpdate`, `EmitKickoffLifecycleNotice`
- To: `Completed`

### `RejectPlacedKickoffBeforeAdmissionAfterCancellationRunning`
- From: `Running`
- On: `RejectPlacedKickoffBeforeAdmission`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_cancelled`
  - `error_nonempty`
- To: `Running`

### `RejectPlacedKickoffBeforeAdmissionAfterCancellationStopped`
- From: `Stopped`
- On: `RejectPlacedKickoffBeforeAdmission`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_cancelled`
  - `error_nonempty`
- To: `Stopped`

### `RejectPlacedKickoffBeforeAdmissionAfterCancellationCompleted`
- From: `Completed`
- On: `RejectPlacedKickoffBeforeAdmission`(obligation, error)
- Guards:
  - `pending`
  - `kickoff_cancelled`
  - `error_nonempty`
- To: `Completed`

### `RejectPlacedKickoffBeforeAdmissionReplayRunning`
- From: `Running`
- On: `RejectPlacedKickoffBeforeAdmission`(obligation, error)
- Guards:
  - `error_nonempty`
  - `custody_absent`
  - `retained_obligation_exact`
  - `no_effect_outcome_exact`
  - `closure_exact`
  - `terminal_matches`
- To: `Running`

### `RejectPlacedKickoffBeforeAdmissionReplayStopped`
- From: `Stopped`
- On: `RejectPlacedKickoffBeforeAdmission`(obligation, error)
- Guards:
  - `error_nonempty`
  - `custody_absent`
  - `retained_obligation_exact`
  - `no_effect_outcome_exact`
  - `closure_exact`
  - `terminal_matches`
- To: `Stopped`

### `RejectPlacedKickoffBeforeAdmissionReplayCompleted`
- From: `Completed`
- On: `RejectPlacedKickoffBeforeAdmission`(obligation, error)
- Guards:
  - `error_nonempty`
  - `custody_absent`
  - `retained_obligation_exact`
  - `no_effect_outcome_exact`
  - `closure_exact`
  - `terminal_matches`
- To: `Completed`

### `AcknowledgePlacedKickoffOutcomePresentRunning`
- From: `Running`
- On: `AcknowledgePlacedKickoffOutcome`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
- To: `Running`

### `AcknowledgePlacedKickoffOutcomePresentStopped`
- From: `Stopped`
- On: `AcknowledgePlacedKickoffOutcome`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
- To: `Stopped`

### `AcknowledgePlacedKickoffOutcomePresentCompleted`
- From: `Completed`
- On: `AcknowledgePlacedKickoffOutcome`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
- To: `Completed`

### `AcknowledgePlacedKickoffOutcomePresentDestroyed`
- From: `Destroyed`
- On: `AcknowledgePlacedKickoffOutcome`(obligation)
- Guards:
  - `resolved`
  - `retained_obligation_exact`
- To: `Destroyed`

### `AcknowledgePlacedKickoffOutcomeReplayRunning`
- From: `Running`
- On: `AcknowledgePlacedKickoffOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `closure_exact`
- To: `Running`

### `AcknowledgePlacedKickoffOutcomeReplayStopped`
- From: `Stopped`
- On: `AcknowledgePlacedKickoffOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `closure_exact`
- To: `Stopped`

### `AcknowledgePlacedKickoffOutcomeReplayCompleted`
- From: `Completed`
- On: `AcknowledgePlacedKickoffOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `closure_exact`
- To: `Completed`

### `AcknowledgePlacedKickoffOutcomeReplayDestroyed`
- From: `Destroyed`
- On: `AcknowledgePlacedKickoffOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `closure_exact`
- To: `Destroyed`

### `DisposePlacedKickoffObligationActiveRunning`
- From: `Running`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_present`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `DisposePlacedKickoffObligationActiveStopped`
- From: `Stopped`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_present`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `DisposePlacedKickoffObligationActiveCompleted`
- From: `Completed`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_present`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Completed`

### `DisposePlacedKickoffObligationActiveDestroyed`
- From: `Destroyed`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_present`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Destroyed`

### `DisposePlacedKickoffObligationTerminalRunning`
- From: `Running`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_present`
  - `kickoff_not_starting`
- To: `Running`

### `DisposePlacedKickoffObligationTerminalStopped`
- From: `Stopped`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_present`
  - `kickoff_not_starting`
- To: `Stopped`

### `DisposePlacedKickoffObligationTerminalCompleted`
- From: `Completed`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_present`
  - `kickoff_not_starting`
- To: `Completed`

### `DisposePlacedKickoffObligationTerminalDestroyed`
- From: `Destroyed`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_present`
  - `kickoff_not_starting`
- To: `Destroyed`

### `DisposePlacedKickoffObligationReplayRunning`
- From: `Running`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `closure_exact`
- To: `Running`

### `DisposePlacedKickoffObligationReplayStopped`
- From: `Stopped`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `closure_exact`
- To: `Stopped`

### `DisposePlacedKickoffObligationReplayCompleted`
- From: `Completed`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `closure_exact`
- To: `Completed`

### `DisposePlacedKickoffObligationReplayDestroyed`
- From: `Destroyed`
- On: `DisposePlacedKickoffObligation`(obligation)
- Guards:
  - `custody_absent`
  - `retained_obligation_exact`
  - `closure_exact`
- To: `Destroyed`

### `KickoffResolveStartedRunning`
- From: `Running`
- On: `KickoffResolveStarted`(member_id)
- Guards:
  - `placed_kickoff_custody_absent`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `KickoffResolveStartedStopped`
- From: `Stopped`
- On: `KickoffResolveStarted`(member_id)
- Guards:
  - `placed_kickoff_custody_absent`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `KickoffResolveStartedCompleted`
- From: `Completed`
- On: `KickoffResolveStarted`(member_id)
- Guards:
  - `placed_kickoff_custody_absent`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Completed`

### `KickoffResolveCallbackPendingRunning`
- From: `Running`
- On: `KickoffResolveCallbackPending`(member_id)
- Guards:
  - `placed_kickoff_custody_absent`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `KickoffResolveCallbackPendingStopped`
- From: `Stopped`
- On: `KickoffResolveCallbackPending`(member_id)
- Guards:
  - `placed_kickoff_custody_absent`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `KickoffResolveCallbackPendingCompleted`
- From: `Completed`
- On: `KickoffResolveCallbackPending`(member_id)
- Guards:
  - `placed_kickoff_custody_absent`
  - `kickoff_starting`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Completed`

### `KickoffResolveFailedFromStartingRunning`
- From: `Running`
- On: `KickoffResolveFailed`(member_id, error)
- Guards:
  - `placed_kickoff_custody_absent`
  - `kickoff_active_failed`
- Emits: `PersistKickoffFailureUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `KickoffResolveFailedFromStartingStopped`
- From: `Stopped`
- On: `KickoffResolveFailed`(member_id, error)
- Guards:
  - `placed_kickoff_custody_absent`
  - `kickoff_active_failed`
- Emits: `PersistKickoffFailureUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `KickoffResolveFailedFromStartingCompleted`
- From: `Completed`
- On: `KickoffResolveFailed`(member_id, error)
- Guards:
  - `placed_kickoff_custody_absent`
  - `kickoff_active_failed`
- Emits: `PersistKickoffFailureUpdate`, `EmitKickoffLifecycleNotice`
- To: `Completed`

### `KickoffCancelRequestedRunning`
- From: `Running`
- On: `KickoffCancelRequested`(member_id)
- Guards:
  - `kickoff_cancellable`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `KickoffCancelRequestedStopped`
- From: `Stopped`
- On: `KickoffCancelRequested`(member_id)
- Guards:
  - `kickoff_cancellable`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `KickoffCancelRequestedCompleted`
- From: `Completed`
- On: `KickoffCancelRequested`(member_id)
- Guards:
  - `kickoff_cancellable`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Completed`

### `KickoffClearRunning`
- From: `Running`
- On: `KickoffClear`(member_id)
- Guards:
  - `placed_kickoff_custody_absent`
- To: `Running`

### `KickoffClearStopped`
- From: `Stopped`
- On: `KickoffClear`(member_id)
- Guards:
  - `placed_kickoff_custody_absent`
- To: `Stopped`

### `KickoffClearCompleted`
- From: `Completed`
- On: `KickoffClear`(member_id)
- Guards:
  - `placed_kickoff_custody_absent`
- To: `Completed`

### `KickoffQuiescedInFlightRunning`
- From: `Running`
- On: `KickoffQuiesced`(member_id)
- Guards:
  - `kickoff_in_flight`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `KickoffQuiescedInFlightStopped`
- From: `Stopped`
- On: `KickoffQuiesced`(member_id)
- Guards:
  - `kickoff_in_flight`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `KickoffQuiescedInFlightCompleted`
- From: `Completed`
- On: `KickoffQuiesced`(member_id)
- Guards:
  - `kickoff_in_flight`
- Emits: `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Completed`

### `KickoffQuiescedIdleRunning`
- From: `Running`
- On: `KickoffQuiesced`(member_id)
- Guards:
  - `kickoff_not_in_flight`
- To: `Running`

### `KickoffQuiescedIdleStopped`
- From: `Stopped`
- On: `KickoffQuiesced`(member_id)
- Guards:
  - `kickoff_not_in_flight`
- To: `Stopped`

### `KickoffQuiescedIdleCompleted`
- From: `Completed`
- On: `KickoffQuiesced`(member_id)
- Guards:
  - `kickoff_not_in_flight`
- To: `Completed`

### `KickoffQuiescedDestroyed`
- From: `Destroyed`
- On: `KickoffQuiesced`(member_id)
- To: `Destroyed`

### `KickoffResolveStartedLateArrivalRunning`
- From: `Running`
- On: `KickoffResolveStarted`(member_id)
- Guards:
  - `kickoff_not_starting`
- To: `Running`

### `KickoffResolveStartedLateArrivalStopped`
- From: `Stopped`
- On: `KickoffResolveStarted`(member_id)
- Guards:
  - `kickoff_not_starting`
- To: `Stopped`

### `KickoffResolveStartedLateArrivalCompleted`
- From: `Completed`
- On: `KickoffResolveStarted`(member_id)
- Guards:
  - `kickoff_not_starting`
- To: `Completed`

### `KickoffResolveStartedDestroyed`
- From: `Destroyed`
- On: `KickoffResolveStarted`(member_id)
- To: `Destroyed`

### `KickoffResolveCallbackPendingLateArrivalRunning`
- From: `Running`
- On: `KickoffResolveCallbackPending`(member_id)
- Guards:
  - `kickoff_not_starting`
- To: `Running`

### `KickoffResolveCallbackPendingLateArrivalStopped`
- From: `Stopped`
- On: `KickoffResolveCallbackPending`(member_id)
- Guards:
  - `kickoff_not_starting`
- To: `Stopped`

### `KickoffResolveCallbackPendingLateArrivalCompleted`
- From: `Completed`
- On: `KickoffResolveCallbackPending`(member_id)
- Guards:
  - `kickoff_not_starting`
- To: `Completed`

### `KickoffResolveCallbackPendingDestroyed`
- From: `Destroyed`
- On: `KickoffResolveCallbackPending`(member_id)
- To: `Destroyed`

### `KickoffResolveFailedLateArrivalRunning`
- From: `Running`
- On: `KickoffResolveFailed`(member_id, error)
- Guards:
  - `kickoff_not_active`
- To: `Running`

### `KickoffResolveFailedLateArrivalStopped`
- From: `Stopped`
- On: `KickoffResolveFailed`(member_id, error)
- Guards:
  - `kickoff_not_active`
- To: `Stopped`

### `KickoffResolveFailedLateArrivalCompleted`
- From: `Completed`
- On: `KickoffResolveFailed`(member_id, error)
- Guards:
  - `kickoff_not_active`
- To: `Completed`

### `KickoffResolveFailedDestroyed`
- From: `Destroyed`
- On: `KickoffResolveFailed`(member_id, error)
- To: `Destroyed`

### `KickoffCancelRequestedLateArrivalRunning`
- From: `Running`
- On: `KickoffCancelRequested`(member_id)
- Guards:
  - `kickoff_not_active`
- To: `Running`

### `KickoffCancelRequestedLateArrivalStopped`
- From: `Stopped`
- On: `KickoffCancelRequested`(member_id)
- Guards:
  - `kickoff_not_active`
- To: `Stopped`

### `KickoffCancelRequestedLateArrivalCompleted`
- From: `Completed`
- On: `KickoffCancelRequested`(member_id)
- Guards:
  - `kickoff_not_active`
- To: `Completed`

### `KickoffCancelRequestedDestroyed`
- From: `Destroyed`
- On: `KickoffCancelRequested`(member_id)
- To: `Destroyed`

### `ProbeMemberAdmissionDuplicateRunning`
- From: `Running`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `identity_already_bound_or_pending`
  - `custody_matches_name`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Running`

### `ProbeMemberAdmissionDuplicateStopped`
- From: `Stopped`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `identity_already_bound_or_pending`
  - `custody_matches_name`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Stopped`

### `ProbeMemberAdmissionDuplicateCompleted`
- From: `Completed`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `identity_already_bound_or_pending`
  - `custody_matches_name`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Completed`

### `ProbeMemberAdmissionDuplicateDestroyed`
- From: `Destroyed`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `identity_already_bound_or_pending`
  - `custody_matches_name`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Destroyed`

### `ProbeMemberAdmissionAdmittedRunning`
- From: `Running`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `identity_not_bound_and_not_pending`
  - `custody_matches_name`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Running`

### `ProbeMemberAdmissionAdmittedStopped`
- From: `Stopped`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `identity_not_bound_and_not_pending`
  - `custody_matches_name`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Stopped`

### `ProbeMemberAdmissionAdmittedCompleted`
- From: `Completed`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `identity_not_bound_and_not_pending`
  - `custody_matches_name`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Completed`

### `ProbeMemberAdmissionAdmittedDestroyed`
- From: `Destroyed`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `identity_not_bound_and_not_pending`
  - `custody_matches_name`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Destroyed`

### `ProbeMemberAdmissionIdentityMemberRunning`
- From: `Running`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `entry_without_custody`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Running`

### `ProbeMemberAdmissionIdentityMemberStopped`
- From: `Stopped`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `entry_without_custody`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Stopped`

### `ProbeMemberAdmissionIdentityMemberCompleted`
- From: `Completed`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `entry_without_custody`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Completed`

### `ProbeMemberAdmissionIdentityMemberDestroyed`
- From: `Destroyed`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `entry_without_custody`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Destroyed`

### `ProbeMemberAdmissionIdentityMemberOfAnotherOriginRunning`
- From: `Running`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `custody_of_another_origin`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Running`

### `ProbeMemberAdmissionIdentityMemberOfAnotherOriginStopped`
- From: `Stopped`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `custody_of_another_origin`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Stopped`

### `ProbeMemberAdmissionIdentityMemberOfAnotherOriginCompleted`
- From: `Completed`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `custody_of_another_origin`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Completed`

### `ProbeMemberAdmissionIdentityMemberOfAnotherOriginDestroyed`
- From: `Destroyed`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `custody_of_another_origin`
  - `name_not_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Destroyed`

### `ProbeMemberAdmissionIdentityNameReservedRunning`
- From: `Running`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `name_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Running`

### `ProbeMemberAdmissionIdentityNameReservedStopped`
- From: `Stopped`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `name_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Stopped`

### `ProbeMemberAdmissionIdentityNameReservedCompleted`
- From: `Completed`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `name_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Completed`

### `ProbeMemberAdmissionIdentityNameReservedDestroyed`
- From: `Destroyed`
- On: `ProbeMemberAdmission`(agent_identity, entry_custody, created_custody)
- Guards:
  - `name_reserved`
- Emits: `MemberAdmissionProbed`
- To: `Destroyed`

### `ComputeRespawnGenerationRunning`
- From: `Running`
- On: `ComputeRespawnGeneration`(agent_identity)
- Guards:
  - `generation_space_available`
- Emits: `RespawnGenerationComputed`
- To: `Running`

### `ComputeRespawnGenerationStopped`
- From: `Stopped`
- On: `ComputeRespawnGeneration`(agent_identity)
- Guards:
  - `generation_space_available`
- Emits: `RespawnGenerationComputed`
- To: `Stopped`

### `ComputeRespawnGenerationCompleted`
- From: `Completed`
- On: `ComputeRespawnGeneration`(agent_identity)
- Guards:
  - `generation_space_available`
- Emits: `RespawnGenerationComputed`
- To: `Completed`

### `ComputeRespawnGenerationDestroyed`
- From: `Destroyed`
- On: `ComputeRespawnGeneration`(agent_identity)
- Guards:
  - `generation_space_available`
- Emits: `RespawnGenerationComputed`
- To: `Destroyed`

### `CheckFlowStepAdmissionAdmitRunning`
- From: `Running`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `not_canceled`
  - `within_flow_budget`
- Emits: `FlowStepAdmissionClassified`
- To: `Running`

### `CheckFlowStepAdmissionAdmitStopped`
- From: `Stopped`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `not_canceled`
  - `within_flow_budget`
- Emits: `FlowStepAdmissionClassified`
- To: `Stopped`

### `CheckFlowStepAdmissionAdmitCompleted`
- From: `Completed`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `not_canceled`
  - `within_flow_budget`
- Emits: `FlowStepAdmissionClassified`
- To: `Completed`

### `CheckFlowStepAdmissionAdmitDestroyed`
- From: `Destroyed`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `not_canceled`
  - `within_flow_budget`
- Emits: `FlowStepAdmissionClassified`
- To: `Destroyed`

### `CheckFlowStepAdmissionDeadlineElapsedRunning`
- From: `Running`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `not_canceled`
  - `flow_deadline_elapsed`
- Emits: `FlowStepAdmissionClassified`
- To: `Running`

### `CheckFlowStepAdmissionDeadlineElapsedStopped`
- From: `Stopped`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `not_canceled`
  - `flow_deadline_elapsed`
- Emits: `FlowStepAdmissionClassified`
- To: `Stopped`

### `CheckFlowStepAdmissionDeadlineElapsedCompleted`
- From: `Completed`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `not_canceled`
  - `flow_deadline_elapsed`
- Emits: `FlowStepAdmissionClassified`
- To: `Completed`

### `CheckFlowStepAdmissionDeadlineElapsedDestroyed`
- From: `Destroyed`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `not_canceled`
  - `flow_deadline_elapsed`
- Emits: `FlowStepAdmissionClassified`
- To: `Destroyed`

### `CheckFlowStepAdmissionCanceledRunning`
- From: `Running`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `cancel_requested`
- Emits: `FlowStepAdmissionClassified`
- To: `Running`

### `CheckFlowStepAdmissionCanceledStopped`
- From: `Stopped`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `cancel_requested`
- Emits: `FlowStepAdmissionClassified`
- To: `Stopped`

### `CheckFlowStepAdmissionCanceledCompleted`
- From: `Completed`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `cancel_requested`
- Emits: `FlowStepAdmissionClassified`
- To: `Completed`

### `CheckFlowStepAdmissionCanceledDestroyed`
- From: `Destroyed`
- On: `ClassifyFlowStepAdmission`(run_id, step_id, target, deadline_elapsed, cancel_requested)
- Guards:
  - `cancel_requested`
- Emits: `FlowStepAdmissionClassified`
- To: `Destroyed`

### `ClassifyStepOutputFaultRetryRunning`
- From: `Running`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `not_canceled`
  - `within_flow_budget`
- Emits: `StepOutputFaultClassified`
- To: `Running`

### `ClassifyStepOutputFaultRetryStopped`
- From: `Stopped`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `not_canceled`
  - `within_flow_budget`
- Emits: `StepOutputFaultClassified`
- To: `Stopped`

### `ClassifyStepOutputFaultRetryCompleted`
- From: `Completed`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `not_canceled`
  - `within_flow_budget`
- Emits: `StepOutputFaultClassified`
- To: `Completed`

### `ClassifyStepOutputFaultRetryDestroyed`
- From: `Destroyed`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `not_canceled`
  - `within_flow_budget`
- Emits: `StepOutputFaultClassified`
- To: `Destroyed`

### `ClassifyStepOutputFaultTerminalRunning`
- From: `Running`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_exhausted`
- Emits: `StepOutputFaultClassified`
- To: `Running`

### `ClassifyStepOutputFaultTerminalStopped`
- From: `Stopped`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_exhausted`
- Emits: `StepOutputFaultClassified`
- To: `Stopped`

### `ClassifyStepOutputFaultTerminalCompleted`
- From: `Completed`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_exhausted`
- Emits: `StepOutputFaultClassified`
- To: `Completed`

### `ClassifyStepOutputFaultTerminalDestroyed`
- From: `Destroyed`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_exhausted`
- Emits: `StepOutputFaultClassified`
- To: `Destroyed`

### `ClassifyStepOutputFaultDeadlineElapsedRunning`
- From: `Running`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `not_canceled`
  - `flow_deadline_elapsed`
- Emits: `StepOutputFaultClassified`
- To: `Running`

### `ClassifyStepOutputFaultDeadlineElapsedStopped`
- From: `Stopped`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `not_canceled`
  - `flow_deadline_elapsed`
- Emits: `StepOutputFaultClassified`
- To: `Stopped`

### `ClassifyStepOutputFaultDeadlineElapsedCompleted`
- From: `Completed`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `not_canceled`
  - `flow_deadline_elapsed`
- Emits: `StepOutputFaultClassified`
- To: `Completed`

### `ClassifyStepOutputFaultDeadlineElapsedDestroyed`
- From: `Destroyed`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `not_canceled`
  - `flow_deadline_elapsed`
- Emits: `StepOutputFaultClassified`
- To: `Destroyed`

### `ClassifyStepOutputFaultCanceledRunning`
- From: `Running`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `cancel_requested`
- Emits: `StepOutputFaultClassified`
- To: `Running`

### `ClassifyStepOutputFaultCanceledStopped`
- From: `Stopped`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `cancel_requested`
- Emits: `StepOutputFaultClassified`
- To: `Stopped`

### `ClassifyStepOutputFaultCanceledCompleted`
- From: `Completed`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `cancel_requested`
- Emits: `StepOutputFaultClassified`
- To: `Completed`

### `ClassifyStepOutputFaultCanceledDestroyed`
- From: `Destroyed`
- On: `ClassifyStepOutputFault`(run_id, step_id, target_retry_key, fault, attempt, max_retries, deadline_elapsed, cancel_requested)
- Guards:
  - `attempts_remaining`
  - `cancel_requested`
- Emits: `StepOutputFaultClassified`
- To: `Destroyed`

### `EscalateToSupervisorTargetFoundRunning`
- From: `Running`
- On: `EscalateToSupervisor`(run_id, step_id, supervisor_identity, turn_timeout_ms)
- Guards:
  - `lifecycle_origin_open`
- Emits: `SupervisorEscalationRequested`
- To: `Running`

### `EscalateToSupervisorTargetFoundStopped`
- From: `Stopped`
- On: `EscalateToSupervisor`(run_id, step_id, supervisor_identity, turn_timeout_ms)
- Guards:
  - `lifecycle_origin_open`
- Emits: `SupervisorEscalationRequested`
- To: `Stopped`

### `EscalateToSupervisorTargetFoundCompleted`
- From: `Completed`
- On: `EscalateToSupervisor`(run_id, step_id, supervisor_identity, turn_timeout_ms)
- Guards:
  - `lifecycle_origin_open`
- Emits: `SupervisorEscalationRequested`
- To: `Completed`

### `EscalateToSupervisorTargetFoundDestroyed`
- From: `Destroyed`
- On: `EscalateToSupervisor`(run_id, step_id, supervisor_identity, turn_timeout_ms)
- Guards:
  - `lifecycle_origin_open`
- Emits: `SupervisorEscalationRequested`
- To: `Destroyed`

### `EscalateToSupervisorTargetMissingRunning`
- From: `Running`
- On: `EscalateToSupervisorNoEligibleTarget`(run_id, step_id)
- Emits: `SupervisorEscalationFailed`
- To: `Running`

### `EscalateToSupervisorTargetMissingStopped`
- From: `Stopped`
- On: `EscalateToSupervisorNoEligibleTarget`(run_id, step_id)
- Emits: `SupervisorEscalationFailed`
- To: `Stopped`

### `EscalateToSupervisorTargetMissingCompleted`
- From: `Completed`
- On: `EscalateToSupervisorNoEligibleTarget`(run_id, step_id)
- Emits: `SupervisorEscalationFailed`
- To: `Completed`

### `EscalateToSupervisorTargetMissingDestroyed`
- From: `Destroyed`
- On: `EscalateToSupervisorNoEligibleTarget`(run_id, step_id)
- Emits: `SupervisorEscalationFailed`
- To: `Destroyed`

### `EvaluateTopologyEdgeRuleAllowRunning`
- From: `Running`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `rule_allows_edge`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Running`

### `EvaluateTopologyEdgeRuleAllowStopped`
- From: `Stopped`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `rule_allows_edge`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Stopped`

### `EvaluateTopologyEdgeRuleAllowCompleted`
- From: `Completed`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `rule_allows_edge`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Completed`

### `EvaluateTopologyEdgeRuleAllowDestroyed`
- From: `Destroyed`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `rule_allows_edge`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Destroyed`

### `EvaluateTopologyEdgeRuleDenyRunning`
- From: `Running`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `rule_denies_edge`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Running`

### `EvaluateTopologyEdgeRuleDenyStopped`
- From: `Stopped`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `rule_denies_edge`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Stopped`

### `EvaluateTopologyEdgeRuleDenyCompleted`
- From: `Completed`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `rule_denies_edge`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Completed`

### `EvaluateTopologyEdgeRuleDenyDestroyed`
- From: `Destroyed`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `rule_denies_edge`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Destroyed`

### `EvaluateTopologyEdgeDefaultAllowRunning`
- From: `Running`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `no_rule_and_default_allow`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Running`

### `EvaluateTopologyEdgeDefaultAllowStopped`
- From: `Stopped`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `no_rule_and_default_allow`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Stopped`

### `EvaluateTopologyEdgeDefaultAllowCompleted`
- From: `Completed`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `no_rule_and_default_allow`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Completed`

### `EvaluateTopologyEdgeDefaultAllowDestroyed`
- From: `Destroyed`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `no_rule_and_default_allow`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Destroyed`

### `EvaluateTopologyEdgeDefaultDenyRunning`
- From: `Running`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `no_rule_and_default_deny`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Running`

### `EvaluateTopologyEdgeDefaultDenyStopped`
- From: `Stopped`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `no_rule_and_default_deny`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Stopped`

### `EvaluateTopologyEdgeDefaultDenyCompleted`
- From: `Completed`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `no_rule_and_default_deny`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Completed`

### `EvaluateTopologyEdgeDefaultDenyDestroyed`
- From: `Destroyed`
- On: `EvaluateTopologyEdge`(from_role, to_role, rule_match)
- Guards:
  - `no_rule_and_default_deny`
- Emits: `TopologyEdgeVerdictResolved`
- To: `Destroyed`

### `SetExternalMemberRebindCapabilityRunning`
- From: `Running`
- On: `SetExternalMemberRebindCapability`(agent_identity, capability)
- To: `Running`

### `SetExternalMemberRebindCapabilityStopped`
- From: `Stopped`
- On: `SetExternalMemberRebindCapability`(agent_identity, capability)
- To: `Stopped`

### `SetExternalMemberRebindCapabilityCompleted`
- From: `Completed`
- On: `SetExternalMemberRebindCapability`(agent_identity, capability)
- To: `Completed`

### `SetExternalMemberRebindCapabilityDestroyed`
- From: `Destroyed`
- On: `SetExternalMemberRebindCapability`(agent_identity, capability)
- To: `Destroyed`

### `SeedOrphanBudgetRunning`
- From: `Running`
- On: `SeedOrphanBudget`(budget)
- To: `Running`

### `SeedOrphanBudgetStopped`
- From: `Stopped`
- On: `SeedOrphanBudget`(budget)
- To: `Stopped`

### `SeedOrphanBudgetCompleted`
- From: `Completed`
- On: `SeedOrphanBudget`(budget)
- To: `Completed`

### `SeedOrphanBudgetDestroyed`
- From: `Destroyed`
- On: `SeedOrphanBudget`(budget)
- To: `Destroyed`

### `ClassifyTurnTimeoutDispositionRetryableRunning`
- From: `Running`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `timeout_is_retryable`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Running`

### `ClassifyTurnTimeoutDispositionRetryableStopped`
- From: `Stopped`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `timeout_is_retryable`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Stopped`

### `ClassifyTurnTimeoutDispositionRetryableCompleted`
- From: `Completed`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `timeout_is_retryable`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Completed`

### `ClassifyTurnTimeoutDispositionRetryableDestroyed`
- From: `Destroyed`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `timeout_is_retryable`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Destroyed`

### `ClassifyTurnTimeoutDispositionDetachedRunning`
- From: `Running`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `non_retryable_with_budget`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Running`

### `ClassifyTurnTimeoutDispositionDetachedStopped`
- From: `Stopped`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `non_retryable_with_budget`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Stopped`

### `ClassifyTurnTimeoutDispositionDetachedCompleted`
- From: `Completed`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `non_retryable_with_budget`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Completed`

### `ClassifyTurnTimeoutDispositionDetachedDestroyed`
- From: `Destroyed`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `non_retryable_with_budget`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Destroyed`

### `ClassifyTurnTimeoutDispositionCanceledRunning`
- From: `Running`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `non_retryable_without_budget`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Running`

### `ClassifyTurnTimeoutDispositionCanceledStopped`
- From: `Stopped`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `non_retryable_without_budget`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Stopped`

### `ClassifyTurnTimeoutDispositionCanceledCompleted`
- From: `Completed`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `non_retryable_without_budget`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Completed`

### `ClassifyTurnTimeoutDispositionCanceledDestroyed`
- From: `Destroyed`
- On: `ClassifyTurnTimeoutDisposition`(timed_out_run_id, retryable)
- Guards:
  - `non_retryable_without_budget`
- Emits: `TurnTimeoutDispositionClassified`
- To: `Destroyed`

### `SubmitWorkRunningExternal`
- From: `Running`
- On: `SubmitWork`(agent_identity, agent_runtime_id, fence_token, expected_session_id, work_id, origin, content_attribution)
- Guards:
  - `placed_completion_origin_open`
  - `active_members_present`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_binding_present`
  - `session_binding_present`
  - `expected_session_matches`
  - `placed_carrier_binding_active_or_local`
  - `member_not_retiring`
  - `external_origin`
  - `runtime_externally_addressable`
  - `not_an_identity_entry`
  - `name_readable`
- Emits: `RequestRuntimeIngress`
- To: `Running`

### `SubmitWorkRunningExternalPeerOnly`
- From: `Running`
- On: `SubmitWork`(agent_identity, agent_runtime_id, fence_token, expected_session_id, work_id, origin, content_attribution)
- Guards:
  - `placed_completion_origin_open`
  - `active_members_present`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_binding_present`
  - `session_binding_absent`
  - `no_expected_session`
  - `member_not_retiring`
  - `external_origin`
  - `runtime_externally_addressable`
  - `member_peer_registered`
  - `not_an_identity_entry`
  - `name_readable`
- Emits: `RequestPeerRuntimeIngress`
- To: `Running`

### `SubmitWorkRunningInternal`
- From: `Running`
- On: `SubmitWork`(agent_identity, agent_runtime_id, fence_token, expected_session_id, work_id, origin, content_attribution)
- Guards:
  - `placed_completion_origin_open`
  - `active_members_present`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_binding_present`
  - `session_binding_present`
  - `expected_session_matches`
  - `placed_carrier_binding_active_or_local`
  - `member_not_retiring`
  - `internal_origin`
- Emits: `RequestRuntimeIngress`
- To: `Running`

### `SubmitWorkRunningInternalPeerOnly`
- From: `Running`
- On: `SubmitWork`(agent_identity, agent_runtime_id, fence_token, expected_session_id, work_id, origin, content_attribution)
- Guards:
  - `placed_completion_origin_open`
  - `active_members_present`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_binding_present`
  - `session_binding_absent`
  - `no_expected_session`
  - `member_not_retiring`
  - `internal_origin`
  - `member_peer_registered`
- Emits: `RequestPeerRuntimeIngress`
- To: `Running`

### `ResolveSubmitWorkRejectionStopped`
- From: `Stopped`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Emits: `SubmitWorkRejected`
- To: `Stopped`

### `ResolveSubmitWorkRejectionCompleted`
- From: `Completed`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Emits: `SubmitWorkRejected`
- To: `Completed`

### `ResolveSubmitWorkRejectionDestroyed`
- From: `Destroyed`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Emits: `SubmitWorkRejected`
- To: `Destroyed`

### `ResolveSubmitWorkRejectionMemberNotFound`
- From: `Running`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Guards:
  - `identity_absent`
- Emits: `SubmitWorkRejected`
- To: `Running`

### `ResolveSubmitWorkRejectionCurrentRuntimeNotLive`
- From: `Running`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Guards:
  - `identity_present`
  - `current_runtime_not_live`
- Emits: `SubmitWorkRejected`
- To: `Running`

### `ResolveSubmitWorkRejectionStaleFenceToken`
- From: `Running`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Guards:
  - `identity_present`
  - `current_runtime_live`
  - `runtime_or_fence_stale`
- Emits: `SubmitWorkRejected`
- To: `Running`

### `ResolveSubmitWorkRejectionRetiringAsMemberNotFound`
- From: `Running`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Guards:
  - `identity_binding_matches`
  - `runtime_live`
  - `fence_token_matches`
  - `member_retiring`
- Emits: `SubmitWorkRejected`
- To: `Running`

### `ResolveSubmitWorkRejectionIdentityMember`
- From: `Running`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Guards:
  - `identity_binding_matches`
  - `runtime_live`
  - `fence_token_matches`
  - `member_not_retiring`
  - `external_origin`
  - `identity_entry`
- Emits: `SubmitWorkRejected`
- To: `Running`

### `ResolveSubmitWorkRejectionIdentityMemberUnreadableName`
- From: `Running`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Guards:
  - `identity_binding_matches`
  - `runtime_live`
  - `fence_token_matches`
  - `member_not_retiring`
  - `external_origin`
  - `not_an_identity_entry`
  - `name_unreadable`
- Emits: `SubmitWorkRejected`
- To: `Running`

### `ResolveSubmitWorkRejectionNotExternallyAddressable`
- From: `Running`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Guards:
  - `identity_binding_matches`
  - `runtime_live`
  - `fence_token_matches`
  - `member_not_retiring`
  - `external_origin`
  - `runtime_not_externally_addressable`
  - `not_an_identity_entry`
  - `name_readable`
- Emits: `SubmitWorkRejected`
- To: `Running`

### `ResolveSubmitWorkRejectionPeerOnlyNotExternallyAddressable`
- From: `Running`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Guards:
  - `identity_binding_matches`
  - `runtime_live`
  - `fence_token_matches`
  - `member_not_retiring`
  - `internal_origin`
  - `session_binding_absent`
  - `member_peer_absent`
- Emits: `SubmitWorkRejected`
- To: `Running`

### `ResolveSubmitWorkRejectionStaleSessionBinding`
- From: `Running`
- On: `ResolveSubmitWorkRejection`(agent_identity, agent_runtime_id, fence_token, expected_session_id, origin)
- Guards:
  - `identity_binding_matches`
  - `runtime_live`
  - `fence_token_matches`
  - `expected_session_named`
  - `session_binding_differs`
  - `not_external_work_to_an_identity_member`
  - `member_not_retiring`
  - `external_addressability_not_rejected`
  - `internal_route_not_rejected`
- Emits: `SubmitWorkRejected`
- To: `Running`

### `RetireMember`
- From: `Running`
- On: `RetireMember`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `placement_absent`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `member_not_retiring`
  - `retirement_session_absent`
  - `retire_refusal_absent`
  - `session_present`
  - `session_binding_matches`
  - `member_not_dormant`
  - `member_not_waking`
  - `member_release_not_closing`
- Emits: `AppendLifecycleJournal`, `RequestRuntimeRetire`, `RequestKickoffQuiesce`
- To: `Running`

### `RetireMemberArchiveOnly`
- From: `Running`
- On: `RetireMember`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `placement_absent`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `member_not_retiring`
  - `retirement_session_absent`
  - `retire_refusal_absent`
  - `session_present`
  - `session_binding_matches`
  - `member_dormant_or_waking`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Running`

### `RetireMemberRemote`
- From: `Running`
- On: `RetireMember`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `placement_present`
  - `placed_carrier_binding_active`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `member_not_retiring`
  - `session_present`
  - `session_binding_matches`
- Emits: `AppendLifecycleJournal`, `RequestMemberRelease`, `RequestKickoffQuiesce`
- To: `Running`

### `RetireMemberRemoteConfirmedRevoked`
- From: `Running`
- On: `RetireMember`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `placement_present`
  - `placed_carrier_binding_confirmed_revoked`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `member_not_retiring`
  - `session_present`
  - `session_binding_matches`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Running`

### `RetireMemberPeerOnly`
- From: `Running`
- On: `RetireMember`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `placement_absent`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `member_not_retiring`
  - `session_absent`
  - `session_binding_absent`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Running`

### `ResolveRuntimeBindingRefusalRunning`
- From: `Running`
- On: `ResolveRuntimeBindingRefusal`(agent_identity, agent_runtime_id, session_id, refusal_code, reason, attempt)
- Guards:
  - `refusal_attempt_current`
  - `placement_absent`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `session_binding_matches`
- Emits: `RuntimeBindingRefusalClassified`
- To: `Running`

### `ResolveRuntimeIngressRefusalRunning`
- From: `Running`
- On: `ResolveRuntimeIngressRefusal`(agent_runtime_id, fence_token, session_id, work_id, origin, refusal_code, reason)
- Guards:
  - `runtime_live`
  - `fence_token_matches`
- Emits: `RuntimeIngressRefusalClassified`
- To: `Running`

### `ResolveRuntimeRetireRefusalRunning`
- From: `Running`
- On: `ResolveRuntimeRetireRefusal`(agent_identity, agent_runtime_id, session_id, refusal_code, reason)
- Guards:
  - `identity_binding_matches`
  - `member_retiring`
- Emits: `RuntimeRetireRefusalClassified`
- To: `Running`

### `ResolveRuntimeRetireRefusalStopped`
- From: `Stopped`
- On: `ResolveRuntimeRetireRefusal`(agent_identity, agent_runtime_id, session_id, refusal_code, reason)
- Guards:
  - `identity_binding_matches`
  - `member_retiring`
- Emits: `RuntimeRetireRefusalClassified`
- To: `Stopped`

### `RetryRuntimeRetireRunning`
- From: `Running`
- On: `RetryRuntimeRetire`(agent_identity, agent_runtime_id)
- Guards:
  - `identity_binding_matches`
  - `member_retiring`
  - `retirement_pending`
  - `runtime_retire_routable`
- Emits: `RequestRuntimeRetire`
- To: `Running`

### `RetryRuntimeRetireStopped`
- From: `Stopped`
- On: `RetryRuntimeRetire`(agent_identity, agent_runtime_id)
- Guards:
  - `identity_binding_matches`
  - `member_retiring`
  - `retirement_pending`
  - `runtime_retire_routable`
- Emits: `RequestRuntimeRetire`
- To: `Stopped`

### `RecordRemoteMemberRuntimeRetiredFreshRunning`
- From: `Running`
- On: `RecordRemoteMemberRuntimeRetired`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_not_recorded`
- Emits: `AppendLifecycleJournal`
- To: `Running`

### `RecordRemoteMemberRuntimeRetiredFreshStopped`
- From: `Stopped`
- On: `RecordRemoteMemberRuntimeRetired`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_not_recorded`
- Emits: `AppendLifecycleJournal`
- To: `Stopped`

### `RecordRemoteMemberRuntimeRetiredAlreadyRecordedRunning`
- From: `Running`
- On: `RecordRemoteMemberRuntimeRetired`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
- Emits: `AppendLifecycleJournal`
- To: `Running`

### `RecordRemoteMemberRuntimeRetiredAlreadyRecordedStopped`
- From: `Stopped`
- On: `RecordRemoteMemberRuntimeRetired`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
- Emits: `AppendLifecycleJournal`
- To: `Stopped`

### `RecordRemoteMemberSupervisorRevokedFreshRunning`
- From: `Running`
- On: `RecordRemoteMemberSupervisorRevoked`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
  - `remote_supervisor_not_recorded`
- Emits: `AppendLifecycleJournal`
- To: `Running`

### `RecordRemoteMemberSupervisorRevokedFreshStopped`
- From: `Stopped`
- On: `RecordRemoteMemberSupervisorRevoked`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
  - `remote_supervisor_not_recorded`
- Emits: `AppendLifecycleJournal`
- To: `Stopped`

### `RecordRemoteMemberSupervisorRevokedAlreadyRecordedRunning`
- From: `Running`
- On: `RecordRemoteMemberSupervisorRevoked`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
  - `remote_supervisor_recorded`
- Emits: `AppendLifecycleJournal`
- To: `Running`

### `RecordRemoteMemberSupervisorRevokedAlreadyRecordedStopped`
- From: `Stopped`
- On: `RecordRemoteMemberSupervisorRevoked`(agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `remote_member_session_absent`
  - `remote_runtime_recorded`
  - `remote_supervisor_recorded`
- Emits: `AppendLifecycleJournal`
- To: `Stopped`

### `AdmitDestroyMemberRetireLiveRunning`
- From: `Running`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `member_not_retiring`
  - `session_ingress_detach_absent`
  - `retirement_session_absent`
  - `retire_refusal_absent`
  - `session_present`
  - `session_binding_matches`
  - `member_not_dormant`
  - `member_not_waking`
  - `member_release_not_closing`
- Emits: `AppendLifecycleJournal`, `RequestRuntimeRetire`, `RequestSessionIngressDetachForMobDestroy`, `RequestKickoffQuiesce`
- To: `Running`

### `AdmitDestroyMemberRetireArchiveOnlyRunning`
- From: `Running`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `member_not_retiring`
  - `session_ingress_detach_absent`
  - `retirement_session_absent`
  - `retire_refusal_absent`
  - `session_present`
  - `session_binding_matches`
  - `member_dormant_or_waking`
- Emits: `AppendLifecycleJournal`, `RequestSessionIngressDetachForMobDestroy`, `RequestKickoffQuiesce`
- To: `Running`

### `AdmitDestroyMemberRetireLiveStopped`
- From: `Stopped`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `member_not_retiring`
  - `session_ingress_detach_absent`
  - `retirement_session_absent`
  - `retire_refusal_absent`
  - `session_present`
  - `session_binding_matches`
  - `member_not_dormant`
  - `member_not_waking`
  - `member_release_not_closing`
- Emits: `AppendLifecycleJournal`, `RequestRuntimeRetire`, `RequestSessionIngressDetachForMobDestroy`, `RequestKickoffQuiesce`
- To: `Stopped`

### `AdmitDestroyMemberRetireArchiveOnlyStopped`
- From: `Stopped`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `member_not_retiring`
  - `session_ingress_detach_absent`
  - `retirement_session_absent`
  - `retire_refusal_absent`
  - `session_present`
  - `session_binding_matches`
  - `member_dormant_or_waking`
- Emits: `AppendLifecycleJournal`, `RequestSessionIngressDetachForMobDestroy`, `RequestKickoffQuiesce`
- To: `Stopped`

### `AdmitDestroyMemberRetireRemoteRunning`
- From: `Running`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_present`
  - `placed_carrier_binding_active`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `session_present`
  - `session_binding_matches`
- Emits: `AppendLifecycleJournal`, `RequestMemberRelease`, `RequestKickoffQuiesce`
- To: `Running`

### `AdmitDestroyMemberRetireRemoteStopped`
- From: `Stopped`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_present`
  - `placed_carrier_binding_active`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `session_present`
  - `session_binding_matches`
- Emits: `AppendLifecycleJournal`, `RequestMemberRelease`, `RequestKickoffQuiesce`
- To: `Stopped`

### `AdmitDestroyMemberRetireConfirmedRevokedRunning`
- From: `Running`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_present`
  - `placed_carrier_binding_confirmed_revoked`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `session_present`
  - `session_binding_matches`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Running`

### `AdmitDestroyMemberRetireConfirmedRevokedStopped`
- From: `Stopped`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_present`
  - `placed_carrier_binding_confirmed_revoked`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `session_present`
  - `session_binding_matches`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Stopped`

### `AdmitDestroyMemberRetirePeerOnlyRunning`
- From: `Running`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `member_not_retiring`
  - `session_ingress_detach_absent`
  - `retirement_session_absent`
  - `retire_refusal_absent`
  - `session_absent`
  - `session_binding_absent`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Running`

### `AdmitDestroyMemberRetirePeerOnlyStopped`
- From: `Stopped`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `member_not_retiring`
  - `session_ingress_detach_absent`
  - `retirement_session_absent`
  - `retire_refusal_absent`
  - `session_absent`
  - `session_binding_absent`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Stopped`

### `AdmitDestroyMemberRetireAlreadyRetiringSessionRunning`
- From: `Running`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `member_retiring`
  - `fence_token_matches`
  - `generation_matches`
  - `session_present`
  - `session_binding_matches`
  - `retirement_session_matches`
- Emits: `RequestSessionIngressDetachForMobDestroy`, `RequestKickoffQuiesce`
- To: `Running`

### `AdmitDestroyMemberRetireAlreadyRetiringSessionStopped`
- From: `Stopped`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `member_retiring`
  - `fence_token_matches`
  - `generation_matches`
  - `session_present`
  - `session_binding_matches`
  - `retirement_session_matches`
- Emits: `RequestSessionIngressDetachForMobDestroy`, `RequestKickoffQuiesce`
- To: `Stopped`

### `AdmitDestroyMemberRetireAlreadyRetiringReleasedSessionRunning`
- From: `Running`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `member_retiring`
  - `fence_token_matches`
  - `generation_matches`
  - `session_present`
  - `session_binding_released`
  - `retirement_session_matches`
- Emits: `RequestSessionIngressDetachForMobDestroy`, `RequestKickoffQuiesce`
- To: `Running`

### `AdmitDestroyMemberRetireAlreadyRetiringReleasedSessionStopped`
- From: `Stopped`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `member_retiring`
  - `fence_token_matches`
  - `generation_matches`
  - `session_present`
  - `session_binding_released`
  - `retirement_session_matches`
- Emits: `RequestSessionIngressDetachForMobDestroy`, `RequestKickoffQuiesce`
- To: `Stopped`

### `AdmitDestroyMemberRetireAlreadyRetiringPeerOnlyRunning`
- From: `Running`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `member_retiring`
  - `fence_token_matches`
  - `generation_matches`
  - `session_absent`
  - `session_binding_absent`
  - `session_ingress_detach_absent`
  - `retirement_session_absent`
  - `retire_refusal_absent`
- Emits: `RequestKickoffQuiesce`
- To: `Running`

### `AdmitDestroyMemberRetireAlreadyRetiringPeerOnlyStopped`
- From: `Stopped`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `member_retiring`
  - `fence_token_matches`
  - `generation_matches`
  - `session_absent`
  - `session_binding_absent`
  - `session_ingress_detach_absent`
  - `retirement_session_absent`
  - `retire_refusal_absent`
- Emits: `RequestKickoffQuiesce`
- To: `Stopped`

### `AdmitDestroyMemberRetireAlreadyArchivedRunning`
- From: `Running`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `identity_binding_cleared`
  - `generation_matches`
  - `fence_token_matches`
  - `runtime_not_live`
  - `member_not_retiring`
  - `session_binding_cleared`
  - `retry_observes_cleared_session`
  - `session_ingress_detach_closed`
  - `runtime_retirement_closed`
  - `runtime_retire_refusal_closed`
- To: `Running`

### `AdmitDestroyMemberRetireAlreadyArchivedStopped`
- From: `Stopped`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `identity_binding_cleared`
  - `generation_matches`
  - `fence_token_matches`
  - `runtime_not_live`
  - `member_not_retiring`
  - `session_binding_cleared`
  - `retry_observes_cleared_session`
  - `session_ingress_detach_closed`
  - `runtime_retirement_closed`
  - `runtime_retire_refusal_closed`
- To: `Stopped`

### `ObserveRuntimeRetired`
- From: `Running`
- On: `ObserveRuntimeRetired`(agent_runtime_id, fence_token)
- Guards:
  - `current_binding_matches`
  - `fence_token_matches`
- Emits: `EmitMemberLifecycleNotice`
- To: `Running`

### `ObserveRuntimeRetiredStopped`
- From: `Stopped`
- On: `ObserveRuntimeRetired`(agent_runtime_id, fence_token)
- Guards:
  - `current_binding_matches`
  - `fence_token_matches`
- Emits: `EmitMemberLifecycleNotice`
- To: `Stopped`

### `ObserveRemoteMemberRetirementArchivedAndSupervisorRevokedRunning`
- From: `Running`
- On: `ObserveRemoteMemberRetirementArchivedAndSupervisorRevoked`(agent_identity, agent_runtime_id, fence_token, generation, preserve_machine_topology)
- Guards:
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `remote_runtime_retired`
  - `remote_supervisor_revoked`
  - `remote_member_session_absent`
  - `remote_retirement_session_absent`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `EmitMemberLifecycleNotice`, `RetractWakeRoute`
- To: `Running`

### `ObserveRemoteMemberRetirementArchivedAndSupervisorRevokedStopped`
- From: `Stopped`
- On: `ObserveRemoteMemberRetirementArchivedAndSupervisorRevoked`(agent_identity, agent_runtime_id, fence_token, generation, preserve_machine_topology)
- Guards:
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `remote_runtime_retired`
  - `remote_supervisor_revoked`
  - `remote_member_session_absent`
  - `remote_retirement_session_absent`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `EmitMemberLifecycleNotice`, `RetractWakeRoute`
- To: `Stopped`

### `ObserveMemberRetirementArchivedLive`
- From: `Running`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `rotation_settled_or_destroying`
  - `host_preparation_settled_or_destroying`
  - `topology_not_preserved`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `WiringGraphChanged`, `EmitMemberLifecycleNotice`, `RetractWakeRoute`
- To: `Running`

### `ObserveMemberRetirementArchivedLivePreservingTopology`
- From: `Running`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `rotation_settled_or_destroying`
  - `host_preparation_settled_or_destroying`
  - `topology_preserved`
  - `not_an_identity_entry`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `EmitMemberLifecycleNotice`, `RetractWakeRoute`
- To: `Running`

### `ObserveMemberRetirementArchivedLiveStopped`
- From: `Stopped`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `rotation_settled_or_destroying`
  - `host_preparation_settled_or_destroying`
  - `topology_not_preserved`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `WiringGraphChanged`, `EmitMemberLifecycleNotice`, `RetractWakeRoute`
- To: `Stopped`

### `ObserveMemberRetirementArchivedRetired`
- From: `Running`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `rotation_settled_or_destroying`
  - `host_preparation_settled_or_destroying`
  - `topology_not_preserved`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `runtime_not_live`
  - `member_retiring`
  - `generation_matches`
  - `fence_token_matches_history`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `WiringGraphChanged`, `RetractWakeRoute`
- To: `Running`

### `ObserveMemberRetirementArchivedRetiredPreservingTopology`
- From: `Running`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `rotation_settled_or_destroying`
  - `host_preparation_settled_or_destroying`
  - `topology_preserved`
  - `not_an_identity_entry`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `runtime_not_live`
  - `member_retiring`
  - `generation_matches`
  - `fence_token_matches_history`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `RetractWakeRoute`
- To: `Running`

### `ObserveMemberRetirementArchivedRetiredStopped`
- From: `Stopped`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `rotation_settled_or_destroying`
  - `host_preparation_settled_or_destroying`
  - `topology_not_preserved`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `runtime_not_live`
  - `member_retiring`
  - `generation_matches`
  - `fence_token_matches_history`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `WiringGraphChanged`, `RetractWakeRoute`
- To: `Stopped`

### `ObserveMemberRetirementArchivedPlacedLiveRunning`
- From: `Running`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_present`
  - `cleanup_absent`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `remote_retirement_session_absent`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `PlacedCarrierCleanupRequested`, `AppendLifecycleJournal`, `WiringGraphChanged`, `EmitMemberLifecycleNotice`, `RetractWakeRoute`
- To: `Running`

### `ObserveMemberRetirementArchivedPlacedLiveStopped`
- From: `Stopped`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_present`
  - `cleanup_absent`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `remote_retirement_session_absent`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `PlacedCarrierCleanupRequested`, `AppendLifecycleJournal`, `WiringGraphChanged`, `EmitMemberLifecycleNotice`, `RetractWakeRoute`
- To: `Stopped`

### `ObserveMemberRetirementArchivedPlacedRetiredRunning`
- From: `Running`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_present`
  - `cleanup_absent`
  - `runtime_not_live`
  - `member_retiring`
  - `generation_matches`
  - `fence_token_matches_history`
  - `remote_retirement_session_absent`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `PlacedCarrierCleanupRequested`, `AppendLifecycleJournal`, `WiringGraphChanged`, `RetractWakeRoute`
- To: `Running`

### `ObserveMemberRetirementArchivedPlacedRetiredStopped`
- From: `Stopped`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_present`
  - `cleanup_absent`
  - `runtime_not_live`
  - `member_retiring`
  - `generation_matches`
  - `fence_token_matches_history`
  - `remote_retirement_session_absent`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `PlacedCarrierCleanupRequested`, `AppendLifecycleJournal`, `WiringGraphChanged`, `RetractWakeRoute`
- To: `Stopped`

### `ObserveMemberRetirementArchivedStaleRuntime`
- From: `Running`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_ingress_detach_closed`
  - `identity_remapped`
  - `runtime_not_live`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
- Emits: `AppendLifecycleJournal`
- To: `Running`

### `ObserveMemberRetirementArchivedStaleRuntimeStopped`
- From: `Stopped`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_ingress_detach_closed`
  - `identity_remapped`
  - `runtime_not_live`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
- Emits: `AppendLifecycleJournal`
- To: `Stopped`

### `ObserveMemberRetirementArchivedAlreadyCleared`
- From: `Running`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `runtime_not_live`
  - `member_not_retiring`
- Emits: `AppendLifecycleJournal`
- To: `Running`

### `ObserveMemberRetirementArchivedAlreadyClearedStopped`
- From: `Stopped`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `runtime_not_live`
  - `member_not_retiring`
- Emits: `AppendLifecycleJournal`
- To: `Stopped`

### `ObserveMemberRetirementArchivedStaleRuntimeAlreadyCleared`
- From: `Running`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_ingress_detach_closed`
  - `identity_remapped`
  - `runtime_not_live`
  - `member_not_retiring`
- Emits: `AppendLifecycleJournal`
- To: `Running`

### `ObserveMemberRetirementArchivedStaleRuntimeAlreadyClearedStopped`
- From: `Stopped`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_ingress_detach_closed`
  - `identity_remapped`
  - `runtime_not_live`
  - `member_not_retiring`
- Emits: `AppendLifecycleJournal`
- To: `Stopped`

### `ObserveDestroyMemberRetirementArchivedLiveRunning`
- From: `Running`
- On: `ObserveDestroyMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_disposed`
  - `session_ingress_detach_closed`
  - `destroy_admitted`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `generation_matches`
  - `session_binding_matches`
  - `session_present`
  - `runtime_live`
  - `fence_token_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `EmitMemberLifecycleNotice`, `MemberSessionBindingChanged`, `RetractWakeRoute`
- To: `Running`

### `ObserveDestroyMemberRetirementArchivedLiveStopped`
- From: `Stopped`
- On: `ObserveDestroyMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_disposed`
  - `session_ingress_detach_closed`
  - `destroy_admitted`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `generation_matches`
  - `session_binding_matches`
  - `session_present`
  - `runtime_live`
  - `fence_token_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `EmitMemberLifecycleNotice`, `MemberSessionBindingChanged`, `RetractWakeRoute`
- To: `Stopped`

### `ObserveDestroyMemberRetirementArchivedRetiredRunning`
- From: `Running`
- On: `ObserveDestroyMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_disposed`
  - `session_ingress_detach_closed`
  - `destroy_admitted`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `generation_matches`
  - `fence_token_matches_history`
  - `session_binding_matches`
  - `session_present`
  - `runtime_not_live`
  - `member_retiring`
  - `retirement_session_matches`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `MemberSessionBindingChanged`, `RetractWakeRoute`
- To: `Running`

### `ObserveDestroyMemberRetirementArchivedRetiredStopped`
- From: `Stopped`
- On: `ObserveDestroyMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_disposed`
  - `session_ingress_detach_closed`
  - `destroy_admitted`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `generation_matches`
  - `fence_token_matches_history`
  - `session_binding_matches`
  - `session_present`
  - `runtime_not_live`
  - `member_retiring`
  - `retirement_session_matches`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `MemberSessionBindingChanged`, `RetractWakeRoute`
- To: `Stopped`

### `ObserveDestroyMemberRetirementArchivedPlacedLiveRunning`
- From: `Running`
- On: `ObserveDestroyMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_disposed`
  - `destroy_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_present`
  - `cleanup_absent`
  - `generation_matches`
  - `session_present`
  - `session_binding_matches`
  - `remote_retirement_session_absent`
  - `runtime_live`
  - `fence_token_matches`
  - `member_retiring`
  - `kickoff_quiesced`
- Emits: `PlacedCarrierCleanupRequested`, `AppendLifecycleJournal`, `EmitMemberLifecycleNotice`, `MemberSessionBindingChanged`, `RetractWakeRoute`
- To: `Running`

### `ObserveDestroyMemberRetirementArchivedPlacedLiveStopped`
- From: `Stopped`
- On: `ObserveDestroyMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_disposed`
  - `destroy_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_present`
  - `cleanup_absent`
  - `generation_matches`
  - `session_present`
  - `session_binding_matches`
  - `remote_retirement_session_absent`
  - `runtime_live`
  - `fence_token_matches`
  - `member_retiring`
  - `kickoff_quiesced`
- Emits: `PlacedCarrierCleanupRequested`, `AppendLifecycleJournal`, `EmitMemberLifecycleNotice`, `MemberSessionBindingChanged`, `RetractWakeRoute`
- To: `Stopped`

### `ObserveDestroyMemberRetirementArchivedPlacedRetiredRunning`
- From: `Running`
- On: `ObserveDestroyMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_disposed`
  - `destroy_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_present`
  - `cleanup_absent`
  - `generation_matches`
  - `fence_token_matches_history`
  - `session_present`
  - `session_binding_matches`
  - `remote_retirement_session_absent`
  - `runtime_not_live`
  - `member_retiring`
  - `kickoff_quiesced`
- Emits: `PlacedCarrierCleanupRequested`, `AppendLifecycleJournal`, `MemberSessionBindingChanged`, `RetractWakeRoute`
- To: `Running`

### `ObserveDestroyMemberRetirementArchivedPlacedRetiredStopped`
- From: `Stopped`
- On: `ObserveDestroyMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `session_disposed`
  - `destroy_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_present`
  - `cleanup_absent`
  - `generation_matches`
  - `fence_token_matches_history`
  - `session_present`
  - `session_binding_matches`
  - `remote_retirement_session_absent`
  - `runtime_not_live`
  - `member_retiring`
  - `kickoff_quiesced`
- Emits: `PlacedCarrierCleanupRequested`, `AppendLifecycleJournal`, `MemberSessionBindingChanged`, `RetractWakeRoute`
- To: `Stopped`

### `ObserveDestroyMemberRetirementArchivedAlreadyClearedRunning`
- From: `Running`
- On: `ObserveDestroyMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `destroy_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_cleared`
  - `generation_matches`
  - `fence_token_matches`
  - `runtime_not_live`
  - `member_not_retiring`
  - `session_binding_cleared`
  - `retry_observes_cleared_session`
- Emits: `AppendLifecycleJournal`
- To: `Running`

### `ObserveDestroyMemberRetirementArchivedAlreadyClearedStopped`
- From: `Stopped`
- On: `ObserveDestroyMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal)
- Guards:
  - `destroy_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_cleared`
  - `generation_matches`
  - `fence_token_matches`
  - `runtime_not_live`
  - `member_not_retiring`
  - `session_binding_cleared`
  - `retry_observes_cleared_session`
- Emits: `AppendLifecycleJournal`
- To: `Stopped`

### `ResolveRespawnTopologyRestoreCompleted`
- From: `Running`
- On: `ResolveRespawnTopologyRestore`(agent_identity, failed_peer_ids)
- Guards:
  - `identity_present`
  - `no_failed_peers`
- Emits: `RespawnTopologyRestoreResolved`
- To: `Running`

### `ResolveRespawnTopologyRestoreFailed`
- From: `Running`
- On: `ResolveRespawnTopologyRestore`(agent_identity, failed_peer_ids)
- Guards:
  - `identity_present`
  - `failed_peers_present`
- Emits: `RespawnTopologyRestoreResolved`
- To: `Running`

### `RecoverMemberRestoreFailureRunning`
- From: `Running`
- On: `RecoverMemberRestoreFailure`(agent_identity, reason)
- To: `Running`

### `ClassifyMemberLiveMaterializationRevivable`
- From: `Running`
- On: `ClassifyMemberLiveMaterialization`(agent_identity, observation, reason)
- Guards:
  - `lifecycle_origin_open`
  - `identity_present`
  - `session_binding_present`
  - `member_live`
  - `no_explicit_resume_work`
  - `composition_authoritative`
  - `endpoint_present_after_seal`
  - `durable_snapshot_present`
  - `operation_owner_not_ended`
- Emits: `MemberLiveMaterializationClassified`
- To: `Running`

### `ClassifyMemberLiveMaterializationTerminal`
- From: `Running`
- On: `ClassifyMemberLiveMaterialization`(agent_identity, observation, reason)
- Guards:
  - `identity_present`
  - `session_binding_present`
  - `member_live`
  - `no_explicit_resume_work`
  - `durable_snapshot_missing`
- Emits: `MemberLiveMaterializationClassified`
- To: `Running`

### `ResolveMemberRevivalSucceededRunningLocal`
- From: `Running`
- On: `ResolveMemberRevivalSucceeded`(agent_identity, attempt)
- Guards:
  - `attempt_open`
  - `member_is_local`
  - `binding_requested`
  - `owed_endpoint_registered`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveRecreatedMemberSessionSucceededRunningLocal`
- From: `Running`
- On: `ResolveRecreatedMemberSessionSucceeded`(agent_identity, agent_runtime_id, fence_token, generation, bridge_session_id, attempt)
- Guards:
  - `lifecycle_origin_open`
  - `attempt_open`
  - `member_is_local`
  - `seat_session_born`
  - `identity_runtime_matches`
  - `runtime_live`
  - `member_not_retiring`
  - `retirement_not_pending`
  - `identity_fence_matches`
  - `runtime_fence_matches`
  - `generation_matches`
  - `session_binding_matches`
- Emits: `RequestRuntimeBinding`, `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveMemberRevivalSucceededRunningPlaced`
- From: `Running`
- On: `ResolveMemberRevivalSucceeded`(agent_identity, attempt)
- Guards:
  - `attempt_open`
  - `member_is_placed`
  - `placed_carrier_binding_active`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveMemberRevivalFailedRunning`
- From: `Running`
- On: `ResolveMemberRevivalFailed`(agent_identity, reason, attempt)
- Guards:
  - `attempt_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `AdmitDestroyCleanup`
- From: `Running`
- On: `AdmitDestroyCleanup`()
- Guards:
  - `adaptive_lifecycle_drained`
  - `placed_completion_quiesce_started`
  - `placed_completion_destroy_intent`
- Emits: `AppendLifecycleJournal`, `RequestPendingSpawnQuiesceForDestroy`, `RotationSessionsAbandoned`, `MemberWakesAbandoned`
- To: `Running`

### `AdmitDestroyStorageFinalizing`
- From: `Destroyed`
- On: `AdmitDestroyStorageFinalizing`()
- Guards:
  - `destroy_admitted`
- Emits: `AppendLifecycleJournal`
- To: `Destroyed`

### `MarkCompleted`
- From: `Running`, `Stopped`
- On: `MarkCompleted`()
- Guards:
  - `no_active_runs`
  - `placed_completion_quiesce_started`
  - `placed_completion_complete_intent`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
- Emits: `EmitMemberLifecycleNotice`, `MemberWakesAbandoned`, `CloseMemberPeerIngress`
- To: `Completed`

### `DestroyMob`
- From: `Running`, `Stopped`, `Completed`
- On: `DestroyMob`(session_id)
- Guards:
  - `session_ingress_detaches_closed`
  - `placed_completion_quiesce_started`
  - `placed_completion_destroy_intent`
  - `remote_turn_pending_drained`
  - `remote_turn_committed_drained`
  - `remote_turn_resolved_drained`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
  - `placed_kickoff_pending_drained`
  - `placed_kickoff_resolved_drained`
  - `host_bind_phases_drained`
  - `replacement_host_bind_requests_drained`
  - `bound_hosts_drained`
  - `host_authority_epochs_drained`
  - `host_public_keys_drained`
  - `host_endpoints_drained`
  - `host_live_endpoints_drained`
  - `placed_carrier_cleanup_drained`
  - `pending_placed_spawns_drained`
  - `committed_placed_spawns_drained`
  - `kickoff_waiters_quiesced`
  - `pending_spawns_drained`
- Emits: `RequestRuntimeDestroy`, `RebuildWakeRoutes`
- To: `Destroyed`

### `ObserveRuntimeDestroyed`
- From: `Running`
- On: `ObserveRuntimeDestroyed`(agent_runtime_id, fence_token)
- Guards:
  - `current_binding_matches`
  - `fence_token_matches`
  - `session_ingress_detach_closed`
- Emits: `EmitMemberLifecycleNotice`
- To: `Running`

### `RecordOperatorActionProvenanceRunning`
- From: `Running`
- On: `RecordOperatorActionProvenance`(tool_name, principal_token, caller_provenance, audit_invocation_id)
- Emits: `AppendOperatorActionProvenance`
- To: `Running`

### `RecordOperatorActionProvenanceStopped`
- From: `Stopped`
- On: `RecordOperatorActionProvenance`(tool_name, principal_token, caller_provenance, audit_invocation_id)
- Emits: `AppendOperatorActionProvenance`
- To: `Stopped`

### `RecordOperatorActionProvenanceCompleted`
- From: `Completed`
- On: `RecordOperatorActionProvenance`(tool_name, principal_token, caller_provenance, audit_invocation_id)
- Emits: `AppendOperatorActionProvenance`
- To: `Completed`

### `RecordOperatorActionProvenanceDestroyed`
- From: `Destroyed`
- On: `RecordOperatorActionProvenance`(tool_name, principal_token, caller_provenance, audit_invocation_id)
- Emits: `AppendOperatorActionProvenance`
- To: `Destroyed`

### `SetSpawnPolicyRunning`
- From: `Running`
- On: `SetSpawnPolicy`(enabled)
- To: `Running`

### `SetSpawnPolicyStopped`
- From: `Stopped`
- On: `SetSpawnPolicy`(enabled)
- To: `Stopped`

### `SetSpawnPolicyCompleted`
- From: `Completed`
- On: `SetSpawnPolicy`(enabled)
- To: `Completed`

### `SetSpawnPolicyDestroyed`
- From: `Destroyed`
- On: `SetSpawnPolicy`(enabled)
- To: `Destroyed`

### `ResolveSpawnPolicyAdmitted`
- From: `Running`
- On: `ResolveSpawnPolicy`(agent_identity, revision, profile_name, runtime_mode)
- Guards:
  - `policy_enabled`
  - `revision_matches`
  - `identity_absent`
  - `profile_present`
- Emits: `SpawnPolicyResolutionRecorded`
- To: `Running`

### `ResolveSpawnPolicyNoMatch`
- From: `Running`
- On: `ResolveSpawnPolicy`(agent_identity, revision, profile_name, runtime_mode)
- Guards:
  - `policy_enabled`
  - `revision_matches`
  - `identity_absent`
  - `profile_absent`
  - `runtime_mode_absent`
- Emits: `SpawnPolicyResolutionRecorded`
- To: `Running`

### `BindOwnerBridgeSessionRunning`
- From: `Running`
- On: `BindOwnerBridgeSession`(bridge_session_id, destroy_on_owner_archive, implicit_delegation_mob)
- Guards:
  - `lifecycle_origin_open`
  - `owner_bridge_session_absent`
  - `implicit_delegation_requires_cleanup`
- Emits: `OwnerBridgeSessionBound`
- To: `Running`

### `RecoverOwnerBridgeSessionRunning`
- From: `Running`
- On: `RecoverOwnerBridgeSession`(bridge_session_id, destroy_on_owner_archive, implicit_delegation_mob)
- Guards:
  - `owner_bridge_session_absent`
  - `implicit_delegation_requires_cleanup`
- To: `Running`

### `RecoverOwnerBridgeSessionAlreadyCurrent`
- From: `Running`
- On: `RecoverOwnerBridgeSession`(bridge_session_id, destroy_on_owner_archive, implicit_delegation_mob)
- Guards:
  - `owner_bridge_session_current`
  - `cleanup_policy_current`
  - `implicit_classification_current`
  - `implicit_delegation_requires_cleanup`
- To: `Running`

### `AdvanceDefinitionEpochRunning`
- From: `Running`
- On: `AdvanceDefinitionEpoch`(expected_epoch, next_epoch)
- Guards:
  - `lifecycle_origin_open`
  - `no_active_runs`
  - `no_pending_spawns`
  - `definition_epoch_cas`
  - `definition_epoch_successor`
- Emits: `DefinitionEpochAdvanced`
- To: `Running`

### `StopRunning`
- From: `Running`
- On: `Stop`()
- Guards:
  - `explicit_resume_settled`
  - `adaptive_lifecycle_drained`
  - `no_active_runs`
  - `placed_completion_quiesce_started`
  - `placed_completion_stop_intent`
  - `member_run_starts_held`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
- Emits: `AppendLifecycleJournal`, `EmitRunLifecycleNotice`, `MemberWakesAbandoned`, `CloseMemberPeerIngress`
- To: `Stopped`

### `ResumeStopped`
- From: `Stopped`
- On: `Resume`()
- Guards:
  - `explicit_resume_preparation_settled`
  - `explicit_resume_not_cancelled`
  - `placed_completion_stop_intent`
- Emits: `PersistPlacedCompletionLifecycleIntent`, `AppendLifecycleJournal`, `EmitRunLifecycleNotice`, `ReleaseMemberRunStarts`, `ReopenMemberPeerIngress`
- To: `Running`

### `CompleteRunning`
- From: `Running`
- On: `Complete`()
- Guards:
  - `explicit_resume_settled`
  - `adaptive_lifecycle_drained`
  - `placed_completion_quiesce_started`
  - `placed_completion_complete_intent`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
- Emits: `AppendLifecycleJournal`, `EmitRunLifecycleNotice`, `MemberWakesAbandoned`, `CloseMemberPeerIngress`
- To: `Completed`

### `ResetToRunning`
- From: `Running`, `Stopped`, `Completed`
- On: `Reset`()
- Guards:
  - `explicit_resume_settled`
  - `adaptive_lifecycle_drained`
  - `roster_empty`
  - `remote_turn_pending_drained`
  - `remote_turn_committed_drained`
  - `remote_turn_resolved_drained`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
  - `placed_completion_reset_intent`
  - `placed_kickoff_pending_drained`
  - `placed_kickoff_resolved_drained`
- Emits: `AppendLifecycleJournal`, `EmitRunLifecycleNotice`, `WiringGraphChanged`, `ReleaseMemberRunStarts`
- To: `Running`

### `WireMembersRunning`
- From: `Running`
- On: `WireMembers`(edge)
- Guards:
  - `lifecycle_origin_open`
  - `edge_not_already_wired`
  - `edge_endpoints_seated_or_held`
  - `first_end_owes_no_placed_peer_wake`
  - `second_end_owes_no_placed_peer_wake`
- Emits: `WiringGraphChanged`, `EmitWiringLifecycleNotice`
- To: `Running`

### `WireMembersWithTrustRunning`
- From: `Running`
- On: `WireMembersWithTrust`(edge, a_identity, b_identity)
- Guards:
  - `lifecycle_origin_open`
  - `edge_not_already_wired`
  - `edge_matches_members`
  - `edge_endpoints_seated_or_held`
  - `a_member_peer_registered`
  - `b_member_peer_registered`
  - `a_member_endpoint_registered`
  - `b_member_endpoint_registered`
  - `first_end_owes_no_placed_peer_wake`
  - `second_end_owes_no_placed_peer_wake`
- Emits: `WiringGraphChanged`, `MemberTrustWiringRequested`, `EmitWiringLifecycleNotice`
- To: `Running`

### `WireMembersWithTrustAlreadyWired`
- From: `Running`
- On: `WireMembersWithTrust`(edge, a_identity, b_identity)
- Guards:
  - `edge_already_wired`
  - `edge_matches_members`
- Emits: `WiringTrustRepairRequested`
- To: `Running`

### `WireMembersAlreadyWired`
- From: `Running`
- On: `WireMembers`(edge)
- Guards:
  - `edge_already_wired`
- Emits: `WiringTrustRepairRequested`
- To: `Running`

### `RecoverRosterWiringRunning`
- From: `Running`
- On: `RecoverRosterWiring`(edge)
- Guards:
  - `edge_not_already_recovered`
  - `edge_endpoints_seated_or_held_after_seal`
- To: `Running`

### `RecoverRosterWiringAlreadyRecovered`
- From: `Running`
- On: `RecoverRosterWiring`(edge)
- Guards:
  - `edge_already_recovered`
- To: `Running`

### `RecoverRosterUnwireRunning`
- From: `Running`
- On: `RecoverRosterUnwire`(edge)
- Guards:
  - `edge_recovered`
- To: `Running`

### `RecoverRosterUnwireAlreadyAbsent`
- From: `Running`
- On: `RecoverRosterUnwire`(edge)
- Guards:
  - `edge_not_recovered`
- To: `Running`

### `ConvergeRecoveredRosterTopologyPrune`
- From: `Running`
- On: `ConvergeRecoveredRosterTopology`(edge, a_identity, b_identity)
- Guards:
  - `edge_recovered`
  - `edge_matches_members`
  - `edge_has_absent_endpoint`
- To: `Running`

### `ConvergeRecoveredRosterTopologyRetain`
- From: `Running`
- On: `ConvergeRecoveredRosterTopology`(edge, a_identity, b_identity)
- Guards:
  - `edge_recovered`
  - `edge_matches_members`
  - `edge_endpoints_present`
- To: `Running`

### `ConvergeRecoveredRosterTopologyDestroyed`
- From: `Destroyed`
- On: `ConvergeRecoveredRosterTopology`(edge, a_identity, b_identity)
- To: `Destroyed`

### `ConvergeRecoveredRespawnTopologyAbandoned`
- From: `Running`
- On: `ConvergeRecoveredRespawnTopology`(agent_identity)
- Guards:
  - `respawn_topology_pending`
  - `successor_absent`
- To: `Running`

### `ConvergeRecoveredRespawnTopologyDestroyed`
- From: `Destroyed`
- On: `ConvergeRecoveredRespawnTopology`(agent_identity)
- To: `Destroyed`

### `UnwireMembersRunning`
- From: `Running`
- On: `UnwireMembers`(edge)
- Guards:
  - `edge_currently_wired`
  - `retiring_placed_endpoint_quiesce_resolved`
- Emits: `WiringGraphChanged`, `EmitWiringLifecycleNotice`
- To: `Running`

### `UnwireMembersAlreadyAbsent`
- From: `Running`
- On: `UnwireMembers`(edge)
- Guards:
  - `edge_already_absent`
- To: `Running`

### `CleanupRetiringMemberWiringRunning`
- From: `Running`
- On: `CleanupRetiringMemberWiring`(edge, a_identity, b_identity, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `edge_currently_wired`
  - `edge_matches_members`
  - `retiring_identity_is_endpoint`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `placed_retirement_quiesce_resolved`
- Emits: `WiringGraphChanged`
- To: `Running`

### `CleanupRetiringMemberWiringStopped`
- From: `Stopped`
- On: `CleanupRetiringMemberWiring`(edge, a_identity, b_identity, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `edge_currently_wired`
  - `edge_matches_members`
  - `retiring_identity_is_endpoint`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `placed_retirement_quiesce_resolved`
- Emits: `WiringGraphChanged`
- To: `Stopped`

### `CleanupRetiringMemberWiringAlreadyAbsentRunning`
- From: `Running`
- On: `CleanupRetiringMemberWiring`(edge, a_identity, b_identity, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `edge_absent`
  - `edge_matches_members`
  - `retiring_identity_is_endpoint`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `placed_retirement_quiesce_resolved`
- To: `Running`

### `CleanupRetiringMemberWiringAlreadyAbsentStopped`
- From: `Stopped`
- On: `CleanupRetiringMemberWiring`(edge, a_identity, b_identity, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `edge_absent`
  - `edge_matches_members`
  - `retiring_identity_is_endpoint`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `placed_retirement_quiesce_resolved`
- To: `Stopped`

### `RestoreRetiringMemberWiringRunning`
- From: `Running`
- On: `RestoreRetiringMemberWiring`(edge, a_identity, b_identity, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `edge_absent`
  - `edge_matches_members`
  - `retiring_identity_is_endpoint`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `edge_endpoints_seated_or_held`
- Emits: `WiringGraphChanged`, `OwedMemberWakesRecorded`
- To: `Running`

### `RestoreRetiringMemberWiringStopped`
- From: `Stopped`
- On: `RestoreRetiringMemberWiring`(edge, a_identity, b_identity, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `edge_absent`
  - `edge_matches_members`
  - `retiring_identity_is_endpoint`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `edge_endpoints_seated_or_held`
- Emits: `WiringGraphChanged`, `OwedMemberWakesRecorded`
- To: `Stopped`

### `WireExternalPeerRunning`
- From: `Running`
- On: `WireExternalPeer`(key, edge)
- Guards:
  - `lifecycle_origin_open`
  - `external_peer_key_matches_edge`
  - `external_peer_key_not_already_wired`
  - `external_peer_edge_not_already_wired`
  - `local_member_peer_registered`
  - `local_member_not_dormant`
- Emits: `WiringGraphChanged`, `ExternalPeerTrustWiringRequested`, `EmitExternalPeerWiringLifecycleNotice`
- To: `Running`

### `WireExternalPeerDormantRunning`
- From: `Running`
- On: `WireExternalPeer`(key, edge)
- Guards:
  - `lifecycle_origin_open`
  - `external_peer_key_matches_edge`
  - `external_peer_key_not_already_wired`
  - `external_peer_edge_not_already_wired`
  - `local_member_peer_registered`
  - `local_member_dormant`
- Emits: `WiringGraphChanged`, `EmitExternalPeerWiringLifecycleNotice`
- To: `Running`

### `WireExternalPeerAlreadyWired`
- From: `Running`
- On: `WireExternalPeer`(key, edge)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_already_wired`
  - `external_peer_edge_already_wired`
  - `local_member_peer_registered`
  - `local_member_not_dormant`
- Emits: `ExternalPeerTrustRepairRequested`
- To: `Running`

### `WireExternalPeerAlreadyWiredDormant`
- From: `Running`
- On: `WireExternalPeer`(key, edge)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_already_wired`
  - `external_peer_edge_already_wired`
  - `local_member_peer_registered`
  - `local_member_dormant`
- To: `Running`

### `RegisterMemberPeerRunning`
- From: `Running`
- On: `RegisterMemberPeer`(agent_identity, agent_runtime_id, generation, fence_token, peer_endpoint)
- Guards:
  - `identity_present`
  - `identity_runtime_matches`
  - `runtime_live`
  - `generation_matches`
  - `identity_fence_matches`
  - `runtime_fence_matches`
  - `member_not_retiring`
  - `member_peer_not_registered`
  - `member_endpoint_not_registered`
  - `fresh_spawn_or_no_retained_topology`
  - `peer_id_available_for_identity`
  - `member_peer_id_is_not_host`
- Emits: `MemberPeerRegistered`, `PublishWakeRoute`
- To: `Running`

### `RegisterMemberPeerAlreadyCurrentRunning`
- From: `Running`
- On: `RegisterMemberPeer`(agent_identity, agent_runtime_id, generation, fence_token, peer_endpoint)
- Guards:
  - `identity_present`
  - `identity_runtime_matches`
  - `runtime_live`
  - `generation_matches`
  - `identity_fence_matches`
  - `runtime_fence_matches`
  - `member_peer_registered`
  - `member_endpoint_registered`
  - `current_endpoint_matches`
  - `current_peer_id_matches`
- Emits: `MemberPeerRegistered`
- To: `Running`

### `AuthorizeMemberEndpointMigrationTrustCleanupRunningRunning`
- From: `Running`
- On: `AuthorizeMemberEndpointMigrationTrustCleanup`(edge, agent_identity, agent_runtime_id, retained_peer_endpoint)
- Guards:
  - `identity_runtime_matches`
  - `runtime_live_or_retiring`
  - `edge_currently_wired`
  - `edge_contains_migrated_member`
  - `retained_endpoint_history_present`
  - `migrated_current_endpoint_registered`
  - `migrated_current_peer_registered`
  - `migrated_current_endpoint_changed`
  - `migrated_current_peer_id_changed`
  - `migrated_current_peer_id_matches_endpoint`
  - `edge_a_current_peer_registered`
  - `edge_b_current_peer_registered`
  - `edge_a_current_endpoint_registered`
  - `edge_b_current_endpoint_registered`
  - `edge_a_current_peer_id_matches_endpoint`
  - `edge_b_current_peer_id_matches_endpoint`
  - `retiring_placed_endpoint_quiesce_resolved`
- Emits: `MemberTrustUnwiringRequested`
- To: `Running`

### `AuthorizeMemberEndpointMigrationTrustCleanupRunningStopped`
- From: `Stopped`
- On: `AuthorizeMemberEndpointMigrationTrustCleanup`(edge, agent_identity, agent_runtime_id, retained_peer_endpoint)
- Guards:
  - `identity_runtime_matches`
  - `runtime_live_or_retiring`
  - `edge_currently_wired`
  - `edge_contains_migrated_member`
  - `retained_endpoint_history_present`
  - `migrated_current_endpoint_registered`
  - `migrated_current_peer_registered`
  - `migrated_current_endpoint_changed`
  - `migrated_current_peer_id_changed`
  - `migrated_current_peer_id_matches_endpoint`
  - `edge_a_current_peer_registered`
  - `edge_b_current_peer_registered`
  - `edge_a_current_endpoint_registered`
  - `edge_b_current_endpoint_registered`
  - `edge_a_current_peer_id_matches_endpoint`
  - `edge_b_current_peer_id_matches_endpoint`
  - `retiring_placed_endpoint_quiesce_resolved`
- Emits: `MemberTrustUnwiringRequested`
- To: `Stopped`

### `AuthorizeMemberPeerRebindRunning`
- From: `Running`
- On: `AuthorizeMemberPeerRebind`(agent_identity, expected_peer_endpoint)
- Guards:
  - `identity_present`
  - `member_peer_registered`
  - `member_endpoint_registered`
  - `current_endpoint_matches_expected`
  - `current_peer_id_matches_expected`
- Emits: `MemberPeerRebindAuthorized`
- To: `Running`

### `AuthorizeMemberPeerOverlayRunning`
- From: `Running`
- On: `AuthorizeMemberPeerOverlay`(agent_identity, expected_peer_endpoint)
- Guards:
  - `identity_present`
  - `member_peer_registered`
  - `member_endpoint_registered`
  - `current_endpoint_matches_expected`
  - `current_peer_id_matches_expected`
  - `overlay_member_endpoints_complete`
  - `overlay_peer_ids_unique`
  - `overlay_member_not_retiring`
  - `overlay_member_not_broken`
- Emits: `MemberPeerOverlayAuthorized`
- To: `Running`

### `AuthorizeRetiringMemberPeerOverlayCleanupRunning`
- From: `Running`
- On: `AuthorizeRetiringMemberPeerOverlayCleanup`(recipient_identity, expected_recipient_endpoint, retiring_identity, retiring_runtime_id, fence_token, generation)
- Guards:
  - `recipient_present`
  - `recipient_endpoint_registered`
  - `recipient_endpoint_matches`
  - `recipient_peer_id_matches`
  - `retiring_binding_matches`
  - `retiring_generation_matches`
  - `retiring_fence_matches`
  - `retiring_member_marked`
  - `placed_retirement_quiesce_resolved`
  - `retiring_recipient_or_preserved_respawn_topology`
  - `retiring_recipient_or_wired_survivor`
  - `filtered_overlay_member_endpoints_complete`
  - `filtered_overlay_peer_ids_unique`
- Emits: `MemberPeerOverlayAuthorized`
- To: `Running`

### `AuthorizeMemberTrustWiringRunning`
- From: `Running`
- On: `AuthorizeMemberTrustWiring`(edge, a_identity, b_identity)
- Guards:
  - `edge_currently_wired`
  - `edge_matches_members`
  - `a_member_peer_registered`
  - `b_member_peer_registered`
  - `a_member_endpoint_registered`
  - `b_member_endpoint_registered`
  - `a_member_not_retiring`
  - `b_member_not_retiring`
  - `a_member_not_broken`
  - `b_member_not_broken`
- Emits: `MemberTrustWiringRequested`
- To: `Running`

### `AuthorizeMemberTrustUnwiringRunning`
- From: `Running`
- On: `AuthorizeMemberTrustUnwiring`(edge, a_identity, b_identity)
- Guards:
  - `edge_currently_wired`
  - `edge_matches_members`
  - `a_member_peer_registered`
  - `b_member_peer_registered`
  - `retiring_placed_endpoint_quiesce_resolved`
- Emits: `MemberTrustUnwiringRequested`
- To: `Running`

### `AuthorizeMemberTrustUnwiringStopped`
- From: `Stopped`
- On: `AuthorizeMemberTrustUnwiring`(edge, a_identity, b_identity)
- Guards:
  - `edge_currently_wired`
  - `edge_matches_members`
  - `a_member_peer_registered`
  - `b_member_peer_registered`
  - `retiring_placed_endpoint_quiesce_resolved`
- Emits: `MemberTrustUnwiringRequested`
- To: `Stopped`

### `AuthorizeMemberTrustCleanupRunning`
- From: `Running`
- On: `AuthorizeMemberTrustCleanup`(edge, a_identity, b_identity)
- Guards:
  - `edge_matches_members`
  - `a_member_peer_registered`
  - `b_member_peer_registered`
  - `retiring_placed_endpoint_quiesce_resolved`
- Emits: `MemberTrustUnwiringRequested`
- To: `Running`

### `AuthorizeMemberTrustCleanupStopped`
- From: `Stopped`
- On: `AuthorizeMemberTrustCleanup`(edge, a_identity, b_identity)
- Guards:
  - `edge_matches_members`
  - `a_member_peer_registered`
  - `b_member_peer_registered`
  - `retiring_placed_endpoint_quiesce_resolved`
- Emits: `MemberTrustUnwiringRequested`
- To: `Stopped`

### `AuthorizeMemberTrustCleanupObservedRunning`
- From: `Running`
- On: `AuthorizeMemberTrustCleanupObserved`(edge, a_identity, a_peer_id, b_identity, b_peer_id)
- Guards:
  - `edge_matches_members`
  - `edge_currently_wired`
  - `cleanup_has_restore_failure`
- Emits: `MemberTrustUnwiringRequested`
- To: `Running`

### `AuthorizeMemberTrustCleanupObservedStopped`
- From: `Stopped`
- On: `AuthorizeMemberTrustCleanupObserved`(edge, a_identity, a_peer_id, b_identity, b_peer_id)
- Guards:
  - `edge_matches_members`
  - `edge_currently_wired`
  - `cleanup_has_restore_failure`
- Emits: `MemberTrustUnwiringRequested`
- To: `Stopped`

### `AuthorizeRetiringMemberTrustCleanupObservedRunning`
- From: `Running`
- On: `AuthorizeRetiringMemberTrustCleanupObserved`(edge, a_identity, a_peer_id, b_identity, b_peer_id, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `edge_matches_members`
  - `edge_currently_wired`
  - `retiring_identity_is_endpoint`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `placed_retirement_quiesce_resolved`
- Emits: `MemberTrustUnwiringRequested`
- To: `Running`

### `AuthorizeRetiringMemberTrustCleanupObservedStopped`
- From: `Stopped`
- On: `AuthorizeRetiringMemberTrustCleanupObserved`(edge, a_identity, a_peer_id, b_identity, b_peer_id, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `edge_matches_members`
  - `edge_currently_wired`
  - `retiring_identity_is_endpoint`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `placed_retirement_quiesce_resolved`
- Emits: `MemberTrustUnwiringRequested`
- To: `Stopped`

### `AuthorizeExternalPeerReciprocalTrustRunning`
- From: `Running`
- On: `AuthorizeExternalPeerReciprocalTrust`(key, agent_identity)
- Guards:
  - `external_peer_key_already_wired`
  - `external_peer_key_matches_member`
  - `member_peer_registered`
  - `member_endpoint_registered`
- Emits: `ExternalPeerReciprocalTrustRequested`
- To: `Running`

### `AuthorizeExternalPeerReciprocalTrustRemovalRunning`
- From: `Running`
- On: `AuthorizeExternalPeerReciprocalTrustRemoval`(key, agent_identity)
- Guards:
  - `external_peer_key_currently_wired`
  - `external_peer_key_matches_member`
  - `member_peer_registered`
- Emits: `ExternalPeerReciprocalTrustRemovalRequested`
- To: `Running`

### `AuthorizeExternalPeerReciprocalTrustRemovalStopped`
- From: `Stopped`
- On: `AuthorizeExternalPeerReciprocalTrustRemoval`(key, agent_identity)
- Guards:
  - `external_peer_key_currently_wired`
  - `external_peer_key_matches_member`
  - `member_peer_registered`
- Emits: `ExternalPeerReciprocalTrustRemovalRequested`
- To: `Stopped`

### `RecoverExternalPeerWiringRunning`
- From: `Running`
- On: `RecoverExternalPeerWiring`(key, edge)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_not_already_recovered`
  - `external_peer_edge_not_already_recovered`
- To: `Running`

### `RecoverExternalPeerWiringAlreadyRecovered`
- From: `Running`
- On: `RecoverExternalPeerWiring`(key, edge)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_already_recovered`
  - `external_peer_edge_already_recovered`
- To: `Running`

### `RecoverExternalPeerUnwireRunning`
- From: `Running`
- On: `RecoverExternalPeerUnwire`(key)
- Guards:
  - `external_peer_recovered`
- To: `Running`

### `RecoverExternalPeerUnwireAlreadyAbsent`
- From: `Running`
- On: `RecoverExternalPeerUnwire`(key)
- Guards:
  - `external_peer_not_recovered`
- To: `Running`

### `UnwireExternalPeerRunning`
- From: `Running`
- On: `UnwireExternalPeer`(key, edge)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_currently_wired`
  - `external_peer_edge_currently_wired`
  - `local_member_peer_registered`
  - `local_member_not_dormant`
- Emits: `WiringGraphChanged`, `ExternalPeerTrustUnwiringRequested`, `ExternalPeerReciprocalTrustRemovalRequested`, `EmitExternalPeerWiringLifecycleNotice`
- To: `Running`

### `UnwireExternalPeerDormantRunning`
- From: `Running`
- On: `UnwireExternalPeer`(key, edge)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_currently_wired`
  - `external_peer_edge_currently_wired`
  - `local_member_peer_registered`
  - `local_member_dormant`
- Emits: `WiringGraphChanged`, `ExternalPeerReciprocalTrustRemovalRequested`, `EmitExternalPeerWiringLifecycleNotice`
- To: `Running`

### `UnwireExternalPeerAlreadyAbsent`
- From: `Running`
- On: `UnwireExternalPeer`(key, edge)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_already_absent`
  - `external_peer_edge_already_absent`
- To: `Running`

### `CleanupRetiringExternalPeerRunning`
- From: `Running`
- On: `CleanupRetiringExternalPeer`(key, edge, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_matches_member`
  - `external_peer_key_currently_wired`
  - `external_peer_edge_currently_wired`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `placed_retirement_quiesce_resolved`
  - `local_member_peer_registered`
  - `retiring_runtime_registered`
- Emits: `WiringGraphChanged`, `ExternalPeerTrustUnwiringRequested`
- To: `Running`

### `CleanupRetiringExternalPeerStopped`
- From: `Stopped`
- On: `CleanupRetiringExternalPeer`(key, edge, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_matches_member`
  - `external_peer_key_currently_wired`
  - `external_peer_edge_currently_wired`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `placed_retirement_quiesce_resolved`
  - `local_member_peer_registered`
  - `retiring_runtime_registered`
- Emits: `WiringGraphChanged`, `ExternalPeerTrustUnwiringRequested`
- To: `Stopped`

### `RestoreRetiringExternalPeerRunning`
- From: `Running`
- On: `RestoreRetiringExternalPeer`(key, edge, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_matches_member`
  - `external_peer_key_absent`
  - `external_peer_edge_absent`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `local_member_peer_registered`
  - `retiring_runtime_registered`
- Emits: `WiringGraphChanged`, `ExternalPeerTrustWiringRequested`
- To: `Running`

### `RestoreRetiringExternalPeerStopped`
- From: `Stopped`
- On: `RestoreRetiringExternalPeer`(key, edge, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_matches_member`
  - `external_peer_key_absent`
  - `external_peer_edge_absent`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `local_member_peer_registered`
  - `retiring_runtime_registered`
- Emits: `WiringGraphChanged`, `ExternalPeerTrustWiringRequested`
- To: `Stopped`

### `CleanupRetiringExternalPeerObservedAbsentRunning`
- From: `Running`
- On: `CleanupRetiringExternalPeerObservedAbsent`(key, edge, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_matches_member`
  - `external_peer_key_currently_wired`
  - `external_peer_edge_currently_wired`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `placed_retirement_quiesce_resolved`
  - `retiring_peer_endpoint_retained`
  - `retiring_peer_id_retained`
- Emits: `WiringGraphChanged`
- To: `Running`

### `CleanupRetiringExternalPeerObservedAbsentStopped`
- From: `Stopped`
- On: `CleanupRetiringExternalPeerObservedAbsent`(key, edge, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_matches_member`
  - `external_peer_key_currently_wired`
  - `external_peer_edge_currently_wired`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `placed_retirement_quiesce_resolved`
  - `retiring_peer_endpoint_retained`
  - `retiring_peer_id_retained`
- Emits: `WiringGraphChanged`
- To: `Stopped`

### `RestoreRetiringExternalPeerObservedAbsentRunning`
- From: `Running`
- On: `RestoreRetiringExternalPeerObservedAbsent`(key, edge, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_matches_member`
  - `external_peer_key_absent`
  - `external_peer_edge_absent`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `retiring_peer_endpoint_retained`
  - `retiring_peer_id_retained`
- Emits: `WiringGraphChanged`
- To: `Running`

### `RestoreRetiringExternalPeerObservedAbsentStopped`
- From: `Stopped`
- On: `RestoreRetiringExternalPeerObservedAbsent`(key, edge, agent_identity, agent_runtime_id, fence_token, generation)
- Guards:
  - `external_peer_key_matches_edge`
  - `external_peer_key_matches_member`
  - `external_peer_key_absent`
  - `external_peer_edge_absent`
  - `identity_binding_matches`
  - `generation_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `retiring_peer_endpoint_retained`
  - `retiring_peer_id_retained`
- Emits: `WiringGraphChanged`
- To: `Stopped`

### `AdmitSupervisorRotationRunning`
- From: `Running`
- On: `AdmitSupervisorRotation`()
- Guards:
  - `lifecycle_origin_open`
  - `destroy_not_admitted`
  - `no_member_retiring`
- To: `Running`

### `AdmitSupervisorRotationStopped`
- From: `Stopped`
- On: `AdmitSupervisorRotation`()
- Guards:
  - `lifecycle_origin_open`
  - `destroy_not_admitted`
  - `no_member_retiring`
- To: `Stopped`

### `ProvisionSupervisorAuthorityRunning`
- From: `Running`
- On: `ProvisionSupervisorAuthority`(peer_id, signing_key, epoch, protocol_version)
- Guards:
  - `supervisor_authority_absent`
  - `initial_epoch`
- Emits: `PersistSupervisorAuthority`
- To: `Running`

### `ProvisionSupervisorAuthorityStopped`
- From: `Stopped`
- On: `ProvisionSupervisorAuthority`(peer_id, signing_key, epoch, protocol_version)
- Guards:
  - `supervisor_authority_absent`
  - `initial_epoch`
- Emits: `PersistSupervisorAuthority`
- To: `Stopped`

### `ProvisionSupervisorAuthorityCompleted`
- From: `Completed`
- On: `ProvisionSupervisorAuthority`(peer_id, signing_key, epoch, protocol_version)
- Guards:
  - `supervisor_authority_absent`
  - `initial_epoch`
- Emits: `PersistSupervisorAuthority`
- To: `Completed`

### `ProvisionSupervisorAuthorityDestroyed`
- From: `Destroyed`
- On: `ProvisionSupervisorAuthority`(peer_id, signing_key, epoch, protocol_version)
- Guards:
  - `supervisor_authority_absent`
  - `initial_epoch`
- Emits: `PersistSupervisorAuthority`
- To: `Destroyed`

### `RecoverSupervisorAuthorityRunning`
- From: `Running`
- On: `RecoverSupervisorAuthority`(peer_id, signing_key, epoch, protocol_version, pending_operation_id, pending_peer_id, pending_signing_key, pending_epoch, pending_protocol_version, pending_accepted_peer_ids, pending_member_target_names, pending_member_target_addresses)
- Guards:
  - `supervisor_authority_absent`
  - `pending_shape_consistent`
  - `pending_member_targets_aligned`
- To: `Running`

### `RecoverSupervisorAuthorityStopped`
- From: `Stopped`
- On: `RecoverSupervisorAuthority`(peer_id, signing_key, epoch, protocol_version, pending_operation_id, pending_peer_id, pending_signing_key, pending_epoch, pending_protocol_version, pending_accepted_peer_ids, pending_member_target_names, pending_member_target_addresses)
- Guards:
  - `supervisor_authority_absent`
  - `pending_shape_consistent`
  - `pending_member_targets_aligned`
- To: `Stopped`

### `RecoverSupervisorAuthorityCompleted`
- From: `Completed`
- On: `RecoverSupervisorAuthority`(peer_id, signing_key, epoch, protocol_version, pending_operation_id, pending_peer_id, pending_signing_key, pending_epoch, pending_protocol_version, pending_accepted_peer_ids, pending_member_target_names, pending_member_target_addresses)
- Guards:
  - `supervisor_authority_absent`
  - `pending_shape_consistent`
  - `pending_member_targets_aligned`
- To: `Completed`

### `RecoverSupervisorAuthorityDestroyed`
- From: `Destroyed`
- On: `RecoverSupervisorAuthority`(peer_id, signing_key, epoch, protocol_version, pending_operation_id, pending_peer_id, pending_signing_key, pending_epoch, pending_protocol_version, pending_accepted_peer_ids, pending_member_target_names, pending_member_target_addresses)
- Guards:
  - `supervisor_authority_absent`
  - `pending_shape_consistent`
  - `pending_member_targets_aligned`
- To: `Destroyed`

### `RecordSupervisorPendingRotationRunning`
- From: `Running`
- On: `RecordSupervisorPendingRotation`(current_peer_id, current_epoch, current_protocol_version, operation_id, pending_peer_id, pending_signing_key, pending_epoch, pending_protocol_version, accepted_peer_ids, active_peer_ids, member_target_names, member_target_addresses)
- Guards:
  - `current_supervisor_matches`
  - `pending_authority_changes_peer`
  - `pending_epoch_is_successor`
  - `operation_id_not_empty`
  - `member_targets_aligned`
  - `accepted_peers_have_targets`
  - `pending_slot_empty_legacy_reconciled_or_exact_retry`
- Emits: `PersistSupervisorAuthority`
- To: `Running`

### `RecordSupervisorPendingRotationStopped`
- From: `Stopped`
- On: `RecordSupervisorPendingRotation`(current_peer_id, current_epoch, current_protocol_version, operation_id, pending_peer_id, pending_signing_key, pending_epoch, pending_protocol_version, accepted_peer_ids, active_peer_ids, member_target_names, member_target_addresses)
- Guards:
  - `current_supervisor_matches`
  - `pending_authority_changes_peer`
  - `pending_epoch_is_successor`
  - `operation_id_not_empty`
  - `member_targets_aligned`
  - `accepted_peers_have_targets`
  - `pending_slot_empty_legacy_reconciled_or_exact_retry`
- Emits: `PersistSupervisorAuthority`
- To: `Stopped`

### `RecordSupervisorPendingRotationCompleted`
- From: `Completed`
- On: `RecordSupervisorPendingRotation`(current_peer_id, current_epoch, current_protocol_version, operation_id, pending_peer_id, pending_signing_key, pending_epoch, pending_protocol_version, accepted_peer_ids, active_peer_ids, member_target_names, member_target_addresses)
- Guards:
  - `current_supervisor_matches`
  - `pending_authority_changes_peer`
  - `pending_epoch_is_successor`
  - `operation_id_not_empty`
  - `member_targets_aligned`
  - `accepted_peers_have_targets`
  - `pending_slot_empty_legacy_reconciled_or_exact_retry`
- Emits: `PersistSupervisorAuthority`
- To: `Completed`

### `RecordPendingRecipientTrustRunning`
- From: `Running`
- On: `RecordPendingRecipientTrust`(peer_id)
- To: `Running`

### `RecordPendingRecipientTrustStopped`
- From: `Stopped`
- On: `RecordPendingRecipientTrust`(peer_id)
- To: `Stopped`

### `RecordPendingRecipientTrustCompleted`
- From: `Completed`
- On: `RecordPendingRecipientTrust`(peer_id)
- To: `Completed`

### `RecordPendingRecipientTrustDestroyed`
- From: `Destroyed`
- On: `RecordPendingRecipientTrust`(peer_id)
- To: `Destroyed`

### `ResolvePendingRecipientTrustRunning`
- From: `Running`
- On: `ResolvePendingRecipientTrust`(peer_id)
- To: `Running`

### `ResolvePendingRecipientTrustStopped`
- From: `Stopped`
- On: `ResolvePendingRecipientTrust`(peer_id)
- To: `Stopped`

### `ResolvePendingRecipientTrustCompleted`
- From: `Completed`
- On: `ResolvePendingRecipientTrust`(peer_id)
- To: `Completed`

### `ResolvePendingRecipientTrustDestroyed`
- From: `Destroyed`
- On: `ResolvePendingRecipientTrust`(peer_id)
- To: `Destroyed`

### `RollbackPendingRecipientTrustRunning`
- From: `Running`
- On: `RollbackPendingRecipientTrust`(peer_id)
- To: `Running`

### `RollbackPendingRecipientTrustStopped`
- From: `Stopped`
- On: `RollbackPendingRecipientTrust`(peer_id)
- To: `Stopped`

### `RollbackPendingRecipientTrustCompleted`
- From: `Completed`
- On: `RollbackPendingRecipientTrust`(peer_id)
- To: `Completed`

### `RollbackPendingRecipientTrustDestroyed`
- From: `Destroyed`
- On: `RollbackPendingRecipientTrust`(peer_id)
- To: `Destroyed`

### `BeginHostBindFreshUnplaced`
- From: `Running`
- On: `BeginHostBind`(host_id, expected_endpoint, binding_generation)
- Guards:
  - `lifecycle_origin_open`
  - `host_untracked`
  - `no_replacement_request`
  - `no_retained_placement`
  - `binding_generation_positive`
  - `binding_generation_advances`
- Emits: `RequestHostBind`
- To: `Running`

### `BeginHostBindFreshReplacement`
- From: `Running`
- On: `BeginHostBind`(host_id, expected_endpoint, binding_generation)
- Guards:
  - `lifecycle_origin_open`
  - `host_untracked`
  - `no_replacement_request`
  - `retained_placement_present`
  - `binding_generation_positive`
  - `binding_generation_advances`
- Emits: `RequestHostBind`
- To: `Running`

### `BeginHostBindRequested`
- From: `Running`
- On: `BeginHostBind`(host_id, expected_endpoint, binding_generation)
- Guards:
  - `lifecycle_origin_open`
  - `host_requested`
  - `binding_generation_exact`
- Emits: `RequestHostBind`
- To: `Running`

### `BeginHostBindReplacementRequested`
- From: `Running`
- On: `BeginHostBind`(host_id, expected_endpoint, binding_generation)
- Guards:
  - `lifecycle_origin_open`
  - `host_phase_absent`
  - `replacement_endpoint_exact`
  - `binding_generation_exact`
- Emits: `RequestHostBind`
- To: `Running`

### `CommitHostBind`
- From: `Running`
- On: `CommitHostBind`(host_id, pubkey, endpoint, epoch, binding_generation, protocol_min, protocol_max, engine_version, durable_sessions, autonomous_members, hard_cancel_member, tracked_input_cancel, memory_store, mcp, resolvable_providers, approval_forwarding, live_endpoint, member_work_orders)
- Guards:
  - `bind_requested`
  - `binding_generation_exact`
  - `replacement_endpoint_exact`
  - `active_capability_contract_preserved`
  - `member_work_orders_contract_preserved`
- Emits: `HostRegistered`
- To: `Running`

### `HostRebound`
- From: `Running`
- On: `HostRebound`(host_id, epoch, binding_generation, protocol_min, protocol_max, engine_version, durable_sessions, autonomous_members, hard_cancel_member, tracked_input_cancel, memory_store, mcp, resolvable_providers, approval_forwarding, live_endpoint, member_work_orders)
- Guards:
  - `host_bound`
  - `binding_generation_exact`
  - `epoch_advances`
  - `active_capability_contract_preserved`
  - `member_work_orders_contract_preserved`
- Emits: `HostReboundRecorded`
- To: `Running`

### `RefreshHostCapabilities`
- From: `Running`
- On: `RefreshHostCapabilities`(host_id, epoch, binding_generation, protocol_min, protocol_max, engine_version, durable_sessions, autonomous_members, hard_cancel_member, tracked_input_cancel, memory_store, mcp, resolvable_providers, approval_forwarding, live_endpoint, member_work_orders)
- Guards:
  - `host_bound`
  - `host_epoch_exact`
  - `binding_generation_exact`
  - `active_capability_contract_preserved`
  - `member_work_orders_contract_preserved`
- Emits: `HostCapabilitiesRefreshed`
- To: `Running`

### `RevokeHost`
- From: `Running`
- On: `RevokeHost`(host_id, binding_generation)
- Guards:
  - `host_tracked`
  - `binding_generation_exact`
  - `placed_kickoff_custody_drained_for_host`
- Emits: `HostRevoked`
- To: `Running`

### `RevokeHostNotRunningStopped`
- From: `Stopped`
- On: `RevokeHost`(host_id, binding_generation)
- Guards:
  - `host_tracked`
  - `binding_generation_exact`
  - `placed_kickoff_custody_drained_for_host`
- Emits: `HostRevoked`
- To: `Stopped`

### `RevokeHostNotRunningCompleted`
- From: `Completed`
- On: `RevokeHost`(host_id, binding_generation)
- Guards:
  - `completed_only_under_destroy`
  - `host_tracked`
  - `binding_generation_exact`
  - `placed_kickoff_custody_drained_for_host`
- Emits: `HostRevoked`
- To: `Completed`

### `RecoverOrdinaryHostBindRequestRunning`
- From: `Running`
- On: `RecoverHostBindRequest`(host_id, expected_endpoint, binding_generation, replacement)
- Guards:
  - `ordinary_request`
  - `host_untracked`
  - `host_generation_absent`
  - `replacement_absent`
  - `binding_generation_positive`
  - `binding_generation_not_regressed`
- To: `Running`

### `RecoverOrdinaryHostBindRequestStopped`
- From: `Stopped`
- On: `RecoverHostBindRequest`(host_id, expected_endpoint, binding_generation, replacement)
- Guards:
  - `ordinary_request`
  - `host_untracked`
  - `host_generation_absent`
  - `replacement_absent`
  - `binding_generation_positive`
  - `binding_generation_not_regressed`
- To: `Stopped`

### `RecoverOrdinaryHostBindRequestCompleted`
- From: `Completed`
- On: `RecoverHostBindRequest`(host_id, expected_endpoint, binding_generation, replacement)
- Guards:
  - `ordinary_request`
  - `host_untracked`
  - `host_generation_absent`
  - `replacement_absent`
  - `binding_generation_positive`
  - `binding_generation_not_regressed`
- To: `Completed`

### `RecoverOrdinaryHostBindRequestDestroyed`
- From: `Destroyed`
- On: `RecoverHostBindRequest`(host_id, expected_endpoint, binding_generation, replacement)
- Guards:
  - `ordinary_request`
  - `host_untracked`
  - `host_generation_absent`
  - `replacement_absent`
  - `binding_generation_positive`
  - `binding_generation_not_regressed`
- To: `Destroyed`

### `RecoverReplacementHostBindRequestRunning`
- From: `Running`
- On: `RecoverHostBindRequest`(host_id, expected_endpoint, binding_generation, replacement)
- Guards:
  - `replacement_request`
  - `host_untracked`
  - `host_generation_absent`
  - `replacement_absent`
  - `binding_generation_positive`
  - `binding_generation_not_regressed`
- To: `Running`

### `RecoverReplacementHostBindRequestStopped`
- From: `Stopped`
- On: `RecoverHostBindRequest`(host_id, expected_endpoint, binding_generation, replacement)
- Guards:
  - `replacement_request`
  - `host_untracked`
  - `host_generation_absent`
  - `replacement_absent`
  - `binding_generation_positive`
  - `binding_generation_not_regressed`
- To: `Stopped`

### `RecoverReplacementHostBindRequestCompleted`
- From: `Completed`
- On: `RecoverHostBindRequest`(host_id, expected_endpoint, binding_generation, replacement)
- Guards:
  - `replacement_request`
  - `host_untracked`
  - `host_generation_absent`
  - `replacement_absent`
  - `binding_generation_positive`
  - `binding_generation_not_regressed`
- To: `Completed`

### `RecoverReplacementHostBindRequestDestroyed`
- From: `Destroyed`
- On: `RecoverHostBindRequest`(host_id, expected_endpoint, binding_generation, replacement)
- Guards:
  - `replacement_request`
  - `host_untracked`
  - `host_generation_absent`
  - `replacement_absent`
  - `binding_generation_positive`
  - `binding_generation_not_regressed`
- To: `Destroyed`

### `RecoverHostBindingRunning`
- From: `Running`
- On: `RecoverHostBinding`(host_id, pubkey, endpoint, epoch, binding_generation, protocol_min, protocol_max, engine_version, durable_sessions, autonomous_members, hard_cancel_member, tracked_input_cancel, memory_store, mcp, resolvable_providers, approval_forwarding, live_endpoint, member_work_orders)
- Guards:
  - `host_untracked`
  - `binding_generation_not_regressed`
- To: `Running`

### `RecoverHostBindingStopped`
- From: `Stopped`
- On: `RecoverHostBinding`(host_id, pubkey, endpoint, epoch, binding_generation, protocol_min, protocol_max, engine_version, durable_sessions, autonomous_members, hard_cancel_member, tracked_input_cancel, memory_store, mcp, resolvable_providers, approval_forwarding, live_endpoint, member_work_orders)
- Guards:
  - `host_untracked`
  - `binding_generation_not_regressed`
- To: `Stopped`

### `RecoverHostBindingCompleted`
- From: `Completed`
- On: `RecoverHostBinding`(host_id, pubkey, endpoint, epoch, binding_generation, protocol_min, protocol_max, engine_version, durable_sessions, autonomous_members, hard_cancel_member, tracked_input_cancel, memory_store, mcp, resolvable_providers, approval_forwarding, live_endpoint, member_work_orders)
- Guards:
  - `host_untracked`
  - `binding_generation_not_regressed`
- To: `Completed`

### `RecoverHostBindingDestroyed`
- From: `Destroyed`
- On: `RecoverHostBinding`(host_id, pubkey, endpoint, epoch, binding_generation, protocol_min, protocol_max, engine_version, durable_sessions, autonomous_members, hard_cancel_member, tracked_input_cancel, memory_store, mcp, resolvable_providers, approval_forwarding, live_endpoint, member_work_orders)
- Guards:
  - `host_untracked`
  - `binding_generation_not_regressed`
- To: `Destroyed`

### `RecoverHostBindingGenerationHighwaterRunning`
- From: `Running`
- On: `RecoverHostBindingGenerationHighwater`(host_id, binding_generation)
- Guards:
  - `binding_generation_positive`
- To: `Running`

### `RecoverHostBindingGenerationHighwaterStopped`
- From: `Stopped`
- On: `RecoverHostBindingGenerationHighwater`(host_id, binding_generation)
- Guards:
  - `binding_generation_positive`
- To: `Stopped`

### `RecoverHostBindingGenerationHighwaterCompleted`
- From: `Completed`
- On: `RecoverHostBindingGenerationHighwater`(host_id, binding_generation)
- Guards:
  - `binding_generation_positive`
- To: `Completed`

### `RecoverHostBindingGenerationHighwaterDestroyed`
- From: `Destroyed`
- On: `RecoverHostBindingGenerationHighwater`(host_id, binding_generation)
- Guards:
  - `binding_generation_positive`
- To: `Destroyed`

### `RecoverConfirmedHostBindingRevocationRunning`
- From: `Running`
- On: `RecoverConfirmedHostBindingRevocation`(host_id, binding_generation)
- Guards:
  - `binding_generation_positive`
- To: `Running`

### `RecoverConfirmedHostBindingRevocationStopped`
- From: `Stopped`
- On: `RecoverConfirmedHostBindingRevocation`(host_id, binding_generation)
- Guards:
  - `binding_generation_positive`
- To: `Stopped`

### `RecoverConfirmedHostBindingRevocationCompleted`
- From: `Completed`
- On: `RecoverConfirmedHostBindingRevocation`(host_id, binding_generation)
- Guards:
  - `binding_generation_positive`
- To: `Completed`

### `RecoverConfirmedHostBindingRevocationDestroyed`
- From: `Destroyed`
- On: `RecoverConfirmedHostBindingRevocation`(host_id, binding_generation)
- Guards:
  - `binding_generation_positive`
- To: `Destroyed`

### `RecordRouteInstallInstall`
- From: `Running`
- On: `RecordRouteInstall`(obligation)
- Guards:
  - `lifecycle_origin_open`
  - `obligation_is_install`
  - `edge_currently_wired`
  - `host_bound`
  - `placed_endpoints_binding_active`
- Emits: `RouteInstallRequested`
- To: `Running`

### `AuthorizeRouteRemovalBeforeUnwire`
- From: `Running`
- On: `AuthorizeRouteRemovalBeforeUnwire`(obligation)
- Guards:
  - `obligation_is_remove`
  - `edge_currently_wired`
  - `host_bound`
  - `placed_endpoints_binding_active`
  - `host_owns_edge_endpoint`
  - `edge_endpoints_published`
  - `retiring_placed_endpoint_quiesce_resolved`
- Emits: `RouteInstallRequested`
- To: `Running`

### `ResolveRouteInstallRunning`
- From: `Running`
- On: `ResolveRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Running`

### `ResolveRouteInstallStopped`
- From: `Stopped`
- On: `ResolveRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Stopped`

### `ResolveRouteInstallCompleted`
- From: `Completed`
- On: `ResolveRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Completed`

### `ResolveRouteInstallDestroyed`
- From: `Destroyed`
- On: `ResolveRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Destroyed`

### `RollbackRouteInstallRunning`
- From: `Running`
- On: `RollbackRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Running`

### `RollbackRouteInstallStopped`
- From: `Stopped`
- On: `RollbackRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Stopped`

### `RollbackRouteInstallCompleted`
- From: `Completed`
- On: `RollbackRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Completed`

### `RollbackRouteInstallDestroyed`
- From: `Destroyed`
- On: `RollbackRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Destroyed`

### `RecordExternalRouteInstallInstall`
- From: `Running`
- On: `RecordExternalRouteInstall`(obligation)
- Guards:
  - `lifecycle_origin_open`
  - `obligation_is_install`
  - `edge_currently_wired`
  - `host_bound`
  - `local_member_placed_on_host`
  - `placed_binding_active`
- Emits: `ExternalRouteInstallRequested`
- To: `Running`

### `AuthorizeExternalRouteRemovalBeforeUnwire`
- From: `Running`
- On: `AuthorizeExternalRouteRemovalBeforeUnwire`(obligation)
- Guards:
  - `obligation_is_remove`
  - `edge_currently_wired`
  - `host_bound`
  - `local_member_placed_on_host`
  - `placed_binding_active`
  - `local_endpoint_published`
  - `retiring_placed_endpoint_quiesce_resolved`
- Emits: `ExternalRouteInstallRequested`
- To: `Running`

### `ResolveExternalRouteInstallRunning`
- From: `Running`
- On: `ResolveExternalRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Running`

### `ResolveExternalRouteInstallStopped`
- From: `Stopped`
- On: `ResolveExternalRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Stopped`

### `ResolveExternalRouteInstallCompleted`
- From: `Completed`
- On: `ResolveExternalRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Completed`

### `ResolveExternalRouteInstallDestroyed`
- From: `Destroyed`
- On: `ResolveExternalRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Destroyed`

### `RollbackExternalRouteInstallRunning`
- From: `Running`
- On: `RollbackExternalRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Running`

### `RollbackExternalRouteInstallStopped`
- From: `Stopped`
- On: `RollbackExternalRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Stopped`

### `RollbackExternalRouteInstallCompleted`
- From: `Completed`
- On: `RollbackExternalRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Completed`

### `RollbackExternalRouteInstallDestroyed`
- From: `Destroyed`
- On: `RollbackExternalRouteInstall`(obligation)
- Guards:
  - `obligation_is_install`
- To: `Destroyed`

### `RecoverRemoteTurnDispatchSequenceAdvance`
- From: `Running`
- On: `RecoverRemoteTurnDispatchSequence`(dispatch_sequence)
- Guards:
  - `newer_dispatch_sequence`
- To: `Running`

### `RecoverRemoteTurnDispatchSequenceReplay`
- From: `Running`
- On: `RecoverRemoteTurnDispatchSequence`(dispatch_sequence)
- Guards:
  - `historical_dispatch_sequence`
- To: `Running`

### `RecordRemoteTurnObligationFresh`
- From: `Running`
- On: `RecordRemoteTurnObligation`(obligation)
- Guards:
  - `lifecycle_origin_open`
  - `target_placed`
  - `target_host_exact`
  - `target_host_bound`
  - `target_carrier_binding_active`
  - `target_host_binding_generation_exact`
  - `target_host_durable_sessions`
  - `target_host_supports_tracked_input_cancel`
  - `target_host_supports_v4`
  - `target_session_exact`
  - `target_runtime_present`
  - `target_runtime_live`
  - `target_not_retiring`
  - `target_not_reviving`
  - `target_spawn_settled`
  - `target_materialization_healthy`
  - `custody_quota_and_correlation_available`
  - `placed_kickoff_correlation_available`
  - `placed_completion_correlation_available`
  - `current_generation`
  - `current_fence`
  - `newer_dispatch_sequence`
  - `not_pending`
  - `not_committed`
  - `not_resolved`
- To: `Running`

### `RecordRemoteTurnObligationPendingReplay`
- From: `Running`
- On: `RecordRemoteTurnObligation`(obligation)
- Guards:
  - `already_pending`
- To: `Running`

### `RecordRemoteTurnObligationCommittedReplay`
- From: `Running`
- On: `RecordRemoteTurnObligation`(obligation)
- Guards:
  - `already_committed`
- To: `Running`

### `RecordRemoteTurnObligationResolvedReplay`
- From: `Running`
- On: `RecordRemoteTurnObligation`(obligation)
- Guards:
  - `already_resolved`
- To: `Running`

### `RecordRemoteTurnObligationHistoricalReplay`
- From: `Running`
- On: `RecordRemoteTurnObligation`(obligation)
- Guards:
  - `historical_sequence`
  - `placed_kickoff_correlation_available`
  - `not_pending`
  - `not_committed`
  - `not_resolved`
- To: `Running`

### `AbortRemoteTurnObligationPresentRunning`
- From: `Running`
- On: `AbortRemoteTurnObligation`(obligation)
- Guards:
  - `pending`
- To: `Running`

### `AbortRemoteTurnObligationPresentStopped`
- From: `Stopped`
- On: `AbortRemoteTurnObligation`(obligation)
- Guards:
  - `pending`
- To: `Stopped`

### `AbortRemoteTurnObligationPresentCompleted`
- From: `Completed`
- On: `AbortRemoteTurnObligation`(obligation)
- Guards:
  - `pending`
- To: `Completed`

### `AbortRemoteTurnObligationPresentDestroyed`
- From: `Destroyed`
- On: `AbortRemoteTurnObligation`(obligation)
- Guards:
  - `pending`
- To: `Destroyed`

### `AbortRemoteTurnObligationReplayRunning`
- From: `Running`
- On: `AbortRemoteTurnObligation`(obligation)
- Guards:
  - `already_absent`
- To: `Running`

### `AbortRemoteTurnObligationReplayStopped`
- From: `Stopped`
- On: `AbortRemoteTurnObligation`(obligation)
- Guards:
  - `already_absent`
- To: `Stopped`

### `AbortRemoteTurnObligationReplayCompleted`
- From: `Completed`
- On: `AbortRemoteTurnObligation`(obligation)
- Guards:
  - `already_absent`
- To: `Completed`

### `AbortRemoteTurnObligationReplayDestroyed`
- From: `Destroyed`
- On: `AbortRemoteTurnObligation`(obligation)
- Guards:
  - `already_absent`
- To: `Destroyed`

### `CommitRemoteTurnOutcomePendingRunning`
- From: `Running`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `pending`
- To: `Running`

### `CommitRemoteTurnOutcomePendingStopped`
- From: `Stopped`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `pending`
- To: `Stopped`

### `CommitRemoteTurnOutcomePendingCompleted`
- From: `Completed`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `pending`
- To: `Completed`

### `CommitRemoteTurnOutcomePendingDestroyed`
- From: `Destroyed`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `pending`
- To: `Destroyed`

### `CommitRemoteTurnOutcomeReplayRunning`
- From: `Running`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `already_committed_or_resolved`
- To: `Running`

### `CommitRemoteTurnOutcomeReplayStopped`
- From: `Stopped`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `already_committed_or_resolved`
- To: `Stopped`

### `CommitRemoteTurnOutcomeReplayCompleted`
- From: `Completed`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `already_committed_or_resolved`
- To: `Completed`

### `CommitRemoteTurnOutcomeReplayDestroyed`
- From: `Destroyed`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `already_committed_or_resolved`
- To: `Destroyed`

### `CommitRemoteTurnOutcomeDisposedReplayRunning`
- From: `Running`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `historical_sequence`
  - `already_absent`
- To: `Running`

### `CommitRemoteTurnOutcomeDisposedReplayStopped`
- From: `Stopped`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `historical_sequence`
  - `already_absent`
- To: `Stopped`

### `CommitRemoteTurnOutcomeDisposedReplayCompleted`
- From: `Completed`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `historical_sequence`
  - `already_absent`
- To: `Completed`

### `CommitRemoteTurnOutcomeDisposedReplayDestroyed`
- From: `Destroyed`
- On: `CommitRemoteTurnOutcome`(obligation)
- Guards:
  - `historical_sequence`
  - `already_absent`
- To: `Destroyed`

### `ResolveRemoteTurnObligationCommittedRunning`
- From: `Running`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `committed`
- To: `Running`

### `ResolveRemoteTurnObligationCommittedStopped`
- From: `Stopped`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `committed`
- To: `Stopped`

### `ResolveRemoteTurnObligationCommittedCompleted`
- From: `Completed`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `committed`
- To: `Completed`

### `ResolveRemoteTurnObligationCommittedDestroyed`
- From: `Destroyed`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `committed`
- To: `Destroyed`

### `ResolveRemoteTurnObligationReplayRunning`
- From: `Running`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `already_resolved`
- To: `Running`

### `ResolveRemoteTurnObligationReplayStopped`
- From: `Stopped`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `already_resolved`
- To: `Stopped`

### `ResolveRemoteTurnObligationReplayCompleted`
- From: `Completed`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `already_resolved`
- To: `Completed`

### `ResolveRemoteTurnObligationReplayDestroyed`
- From: `Destroyed`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `already_resolved`
- To: `Destroyed`

### `ResolveRemoteTurnObligationDisposedReplayRunning`
- From: `Running`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `historical_sequence`
  - `already_absent`
- To: `Running`

### `ResolveRemoteTurnObligationDisposedReplayStopped`
- From: `Stopped`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `historical_sequence`
  - `already_absent`
- To: `Stopped`

### `ResolveRemoteTurnObligationDisposedReplayCompleted`
- From: `Completed`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `historical_sequence`
  - `already_absent`
- To: `Completed`

### `ResolveRemoteTurnObligationDisposedReplayDestroyed`
- From: `Destroyed`
- On: `ResolveRemoteTurnObligation`(obligation)
- Guards:
  - `historical_sequence`
  - `already_absent`
- To: `Destroyed`

### `AcknowledgeRemoteTurnOutcomePresentRunning`
- From: `Running`
- On: `AcknowledgeRemoteTurnOutcome`(obligation)
- Guards:
  - `resolved`
- To: `Running`

### `AcknowledgeRemoteTurnOutcomePresentStopped`
- From: `Stopped`
- On: `AcknowledgeRemoteTurnOutcome`(obligation)
- Guards:
  - `resolved`
- To: `Stopped`

### `AcknowledgeRemoteTurnOutcomePresentCompleted`
- From: `Completed`
- On: `AcknowledgeRemoteTurnOutcome`(obligation)
- Guards:
  - `resolved`
- To: `Completed`

### `AcknowledgeRemoteTurnOutcomePresentDestroyed`
- From: `Destroyed`
- On: `AcknowledgeRemoteTurnOutcome`(obligation)
- Guards:
  - `resolved`
- To: `Destroyed`

### `AcknowledgeRemoteTurnOutcomeReplayRunning`
- From: `Running`
- On: `AcknowledgeRemoteTurnOutcome`(obligation)
- Guards:
  - `already_absent`
- To: `Running`

### `AcknowledgeRemoteTurnOutcomeReplayStopped`
- From: `Stopped`
- On: `AcknowledgeRemoteTurnOutcome`(obligation)
- Guards:
  - `already_absent`
- To: `Stopped`

### `AcknowledgeRemoteTurnOutcomeReplayCompleted`
- From: `Completed`
- On: `AcknowledgeRemoteTurnOutcome`(obligation)
- Guards:
  - `already_absent`
- To: `Completed`

### `AcknowledgeRemoteTurnOutcomeReplayDestroyed`
- From: `Destroyed`
- On: `AcknowledgeRemoteTurnOutcome`(obligation)
- Guards:
  - `already_absent`
- To: `Destroyed`

### `DisposeRemoteTurnObligationRunning`
- From: `Running`
- On: `DisposeRemoteTurnObligation`(obligation)
- To: `Running`

### `DisposeRemoteTurnObligationStopped`
- From: `Stopped`
- On: `DisposeRemoteTurnObligation`(obligation)
- To: `Stopped`

### `DisposeRemoteTurnObligationCompleted`
- From: `Completed`
- On: `DisposeRemoteTurnObligation`(obligation)
- To: `Completed`

### `DisposeRemoteTurnObligationDestroyed`
- From: `Destroyed`
- On: `DisposeRemoteTurnObligation`(obligation)
- To: `Destroyed`

### `BeginPlacedCompletionLifecycleQuiesceFresh`
- From: `Running`
- On: `BeginPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `adaptive_lifecycle_drained`
  - `intent_is_not_stop`
  - `lifecycle_intent_admissible`
  - `not_quiescing`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Running`

### `BeginPlacedCompletionLifecycleQuiesceFreshStop`
- From: `Running`
- On: `BeginPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `adaptive_lifecycle_drained`
  - `intent_is_stop`
  - `lifecycle_intent_admissible`
  - `not_quiescing`
- Emits: `PersistPlacedCompletionLifecycleIntent`, `HoldMemberRunStarts`
- To: `Running`

### `BeginPlacedCompletionLifecycleQuiesceReplay`
- From: `Running`
- On: `BeginPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `adaptive_lifecycle_drained`
  - `intent_is_not_stop`
  - `lifecycle_intent_admissible`
  - `already_quiescing`
  - `compatible_lifecycle_intent_takeover`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Running`

### `BeginPlacedCompletionLifecycleQuiesceReplayStop`
- From: `Running`
- On: `BeginPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `adaptive_lifecycle_drained`
  - `intent_is_stop`
  - `lifecycle_intent_admissible`
  - `already_quiescing`
  - `compatible_lifecycle_intent_takeover`
- Emits: `PersistPlacedCompletionLifecycleIntent`, `HoldMemberRunStarts`
- To: `Running`

### `BeginPlacedCompletionLifecycleQuiesceStoppedFresh`
- From: `Stopped`
- On: `BeginPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `adaptive_lifecycle_drained`
  - `lifecycle_intent_admissible`
  - `not_quiescing`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Stopped`

### `BeginPlacedCompletionLifecycleQuiesceStoppedReplay`
- From: `Stopped`
- On: `BeginPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `adaptive_lifecycle_drained`
  - `lifecycle_intent_admissible`
  - `already_quiescing`
  - `compatible_lifecycle_intent_takeover`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Stopped`

### `BeginPlacedCompletionLifecycleQuiesceCompletedFresh`
- From: `Completed`
- On: `BeginPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `adaptive_lifecycle_drained`
  - `lifecycle_intent_admissible`
  - `not_quiescing`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Completed`

### `BeginPlacedCompletionLifecycleQuiesceCompletedReplay`
- From: `Completed`
- On: `BeginPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `adaptive_lifecycle_drained`
  - `lifecycle_intent_admissible`
  - `already_quiescing`
  - `compatible_lifecycle_intent_takeover`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Completed`

### `EndPlacedCompletionLifecycleQuiesceRunningFresh`
- From: `Running`
- On: `EndPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `quiescing`
  - `same_lifecycle_intent`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Running`

### `EndPlacedCompletionLifecycleQuiesceRunningReplay`
- From: `Running`
- On: `EndPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `already_open`
  - `no_lifecycle_intent`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Running`

### `EndPlacedCompletionLifecycleQuiesceStoppedRetireAll`
- From: `Stopped`
- On: `EndPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `retire_all_intent`
  - `retire_all_active`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Stopped`

### `EndPlacedCompletionLifecycleQuiesceStoppedRetireAllReplay`
- From: `Stopped`
- On: `EndPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `retire_all_intent`
  - `stop_baseline_restored`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Stopped`

### `EndPlacedCompletionLifecycleQuiesceCompletedRetireAll`
- From: `Completed`
- On: `EndPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `retire_all_intent`
  - `retire_all_active`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Completed`

### `EndPlacedCompletionLifecycleQuiesceCompletedRetireAllReplay`
- From: `Completed`
- On: `EndPlacedCompletionLifecycleQuiesce`(intent)
- Guards:
  - `retire_all_intent`
  - `complete_baseline_restored`
- Emits: `PersistPlacedCompletionLifecycleIntent`
- To: `Completed`

### `RecoverPlacedCompletionDispatchSequenceAdvanceRunning`
- From: `Running`
- On: `RecoverPlacedCompletionDispatchSequence`(dispatch_sequence)
- Guards:
  - `newer_dispatch_sequence`
- To: `Running`

### `RecoverPlacedCompletionDispatchSequenceAdvanceStopped`
- From: `Stopped`
- On: `RecoverPlacedCompletionDispatchSequence`(dispatch_sequence)
- Guards:
  - `newer_dispatch_sequence`
- To: `Stopped`

### `RecoverPlacedCompletionDispatchSequenceAdvanceCompleted`
- From: `Completed`
- On: `RecoverPlacedCompletionDispatchSequence`(dispatch_sequence)
- Guards:
  - `newer_dispatch_sequence`
- To: `Completed`

### `RecoverPlacedCompletionDispatchSequenceAdvanceDestroyed`
- From: `Destroyed`
- On: `RecoverPlacedCompletionDispatchSequence`(dispatch_sequence)
- Guards:
  - `newer_dispatch_sequence`
- To: `Destroyed`

### `RecoverPlacedCompletionDispatchSequenceReplayRunning`
- From: `Running`
- On: `RecoverPlacedCompletionDispatchSequence`(dispatch_sequence)
- Guards:
  - `historical_dispatch_sequence`
- To: `Running`

### `RecoverPlacedCompletionDispatchSequenceReplayStopped`
- From: `Stopped`
- On: `RecoverPlacedCompletionDispatchSequence`(dispatch_sequence)
- Guards:
  - `historical_dispatch_sequence`
- To: `Stopped`

### `RecoverPlacedCompletionDispatchSequenceReplayCompleted`
- From: `Completed`
- On: `RecoverPlacedCompletionDispatchSequence`(dispatch_sequence)
- Guards:
  - `historical_dispatch_sequence`
- To: `Completed`

### `RecoverPlacedCompletionDispatchSequenceReplayDestroyed`
- From: `Destroyed`
- On: `RecoverPlacedCompletionDispatchSequence`(dispatch_sequence)
- Guards:
  - `historical_dispatch_sequence`
- To: `Destroyed`

### `RecoverPendingPlacedCompletionRunning`
- From: `Running`
- On: `RecoverPendingPlacedCompletion`(obligation, cancellation_requested)
- Guards:
  - `obligation_well_formed`
  - `target_host_exact`
  - `target_host_binding_generation_exact`
  - `target_session_exact`
  - `current_generation`
  - `current_fence`
  - `newer_dispatch_sequence`
  - `custody_available`
- To: `Running`

### `RecoverPendingPlacedCompletionStopped`
- From: `Stopped`
- On: `RecoverPendingPlacedCompletion`(obligation, cancellation_requested)
- Guards:
  - `obligation_well_formed`
  - `target_host_exact`
  - `target_host_binding_generation_exact`
  - `target_session_exact`
  - `current_generation`
  - `current_fence`
  - `newer_dispatch_sequence`
  - `custody_available`
- To: `Stopped`

### `RecoverPendingPlacedCompletionCompleted`
- From: `Completed`
- On: `RecoverPendingPlacedCompletion`(obligation, cancellation_requested)
- Guards:
  - `obligation_well_formed`
  - `target_host_exact`
  - `target_host_binding_generation_exact`
  - `target_session_exact`
  - `current_generation`
  - `current_fence`
  - `newer_dispatch_sequence`
  - `custody_available`
- To: `Completed`

### `RecoverResolvedPlacedCompletionRunning`
- From: `Running`
- On: `RecoverResolvedPlacedCompletion`(obligation)
- Guards:
  - `obligation_well_formed`
  - `target_host_exact`
  - `target_host_binding_generation_exact`
  - `target_session_exact`
  - `current_generation`
  - `current_fence`
  - `newer_dispatch_sequence`
  - `custody_available`
- To: `Running`

### `RecoverResolvedPlacedCompletionStopped`
- From: `Stopped`
- On: `RecoverResolvedPlacedCompletion`(obligation)
- Guards:
  - `obligation_well_formed`
  - `target_host_exact`
  - `target_host_binding_generation_exact`
  - `target_session_exact`
  - `current_generation`
  - `current_fence`
  - `newer_dispatch_sequence`
  - `custody_available`
- To: `Stopped`

### `RecoverResolvedPlacedCompletionCompleted`
- From: `Completed`
- On: `RecoverResolvedPlacedCompletion`(obligation)
- Guards:
  - `obligation_well_formed`
  - `target_host_exact`
  - `target_host_binding_generation_exact`
  - `target_session_exact`
  - `current_generation`
  - `current_fence`
  - `newer_dispatch_sequence`
  - `custody_available`
- To: `Completed`

### `RecoverCompletedWithCleanupCustody`
- From: `Running`
- On: `RecoverCompletedWithCleanupCustody`()
- Guards:
  - `placed_completion_quiesce_started`
  - `placed_completion_complete_intent`
  - `cleanup_custody_present`
- Emits: `MemberWakesAbandoned`
- To: `Completed`

### `RecordPlacedCompletionObligationFresh`
- From: `Running`
- On: `RecordPlacedCompletionObligation`(obligation)
- Guards:
  - `placed_completion_origin_open`
  - `obligation_well_formed`
  - `target_host_exact`
  - `target_host_bound`
  - `target_carrier_binding_active`
  - `target_host_binding_generation_exact`
  - `target_host_supports_tracked_cancel`
  - `target_session_exact`
  - `target_runtime_present`
  - `target_runtime_live`
  - `target_not_retiring`
  - `target_not_reviving`
  - `target_spawn_settled`
  - `target_materialization_healthy`
  - `current_generation`
  - `current_fence`
  - `custody_quota_and_correlation_available`
  - `flow_correlation_available`
  - `kickoff_correlation_available`
  - `newer_dispatch_sequence`
- To: `Running`

### `RecordPlacedCompletionObligationPendingReplayRunning`
- From: `Running`
- On: `RecordPlacedCompletionObligation`(obligation)
- Guards:
  - `already_pending`
- To: `Running`

### `RecordPlacedCompletionObligationPendingReplayStopped`
- From: `Stopped`
- On: `RecordPlacedCompletionObligation`(obligation)
- Guards:
  - `already_pending`
- To: `Stopped`

### `RecordPlacedCompletionObligationPendingReplayCompleted`
- From: `Completed`
- On: `RecordPlacedCompletionObligation`(obligation)
- Guards:
  - `already_pending`
- To: `Completed`

### `RecordPlacedCompletionObligationResolvedReplayRunning`
- From: `Running`
- On: `RecordPlacedCompletionObligation`(obligation)
- Guards:
  - `already_resolved`
- To: `Running`

### `RecordPlacedCompletionObligationResolvedReplayStopped`
- From: `Stopped`
- On: `RecordPlacedCompletionObligation`(obligation)
- Guards:
  - `already_resolved`
- To: `Stopped`

### `RecordPlacedCompletionObligationResolvedReplayCompleted`
- From: `Completed`
- On: `RecordPlacedCompletionObligation`(obligation)
- Guards:
  - `already_resolved`
- To: `Completed`

### `RecordPlacedCompletionObligationHistoricalReplayRunning`
- From: `Running`
- On: `RecordPlacedCompletionObligation`(obligation)
- Guards:
  - `historical_sequence`
  - `custody_absent`
- To: `Running`

### `RecordPlacedCompletionObligationHistoricalReplayStopped`
- From: `Stopped`
- On: `RecordPlacedCompletionObligation`(obligation)
- Guards:
  - `historical_sequence`
  - `custody_absent`
- To: `Stopped`

### `RecordPlacedCompletionObligationHistoricalReplayCompleted`
- From: `Completed`
- On: `RecordPlacedCompletionObligation`(obligation)
- Guards:
  - `historical_sequence`
  - `custody_absent`
- To: `Completed`

### `RecordPlacedCompletionObligationHistoricalReplayDestroyed`
- From: `Destroyed`
- On: `RecordPlacedCompletionObligation`(obligation)
- Guards:
  - `historical_sequence`
  - `custody_absent`
- To: `Destroyed`

### `RequestPlacedCompletionCancellationPendingRunning`
- From: `Running`
- On: `RequestPlacedCompletionCancellation`(obligation)
- Guards:
  - `pending`
  - `not_requested`
- To: `Running`

### `RequestPlacedCompletionCancellationPendingStopped`
- From: `Stopped`
- On: `RequestPlacedCompletionCancellation`(obligation)
- Guards:
  - `pending`
  - `not_requested`
- To: `Stopped`

### `RequestPlacedCompletionCancellationPendingCompleted`
- From: `Completed`
- On: `RequestPlacedCompletionCancellation`(obligation)
- Guards:
  - `pending`
  - `not_requested`
- To: `Completed`

### `RequestPlacedCompletionCancellationReplayRunning`
- From: `Running`
- On: `RequestPlacedCompletionCancellation`(obligation)
- Guards:
  - `already_requested`
- To: `Running`

### `RequestPlacedCompletionCancellationReplayStopped`
- From: `Stopped`
- On: `RequestPlacedCompletionCancellation`(obligation)
- Guards:
  - `already_requested`
- To: `Stopped`

### `RequestPlacedCompletionCancellationReplayCompleted`
- From: `Completed`
- On: `RequestPlacedCompletionCancellation`(obligation)
- Guards:
  - `already_requested`
- To: `Completed`

### `RequestPlacedCompletionCancellationTerminalReplayRunning`
- From: `Running`
- On: `RequestPlacedCompletionCancellation`(obligation)
- Guards:
  - `not_pending`
  - `historical_or_resolved`
- To: `Running`

### `RequestPlacedCompletionCancellationTerminalReplayStopped`
- From: `Stopped`
- On: `RequestPlacedCompletionCancellation`(obligation)
- Guards:
  - `not_pending`
  - `historical_or_resolved`
- To: `Stopped`

### `RequestPlacedCompletionCancellationTerminalReplayCompleted`
- From: `Completed`
- On: `RequestPlacedCompletionCancellation`(obligation)
- Guards:
  - `not_pending`
  - `historical_or_resolved`
- To: `Completed`

### `RequestPlacedCompletionCancellationTerminalReplayDestroyed`
- From: `Destroyed`
- On: `RequestPlacedCompletionCancellation`(obligation)
- Guards:
  - `not_pending`
  - `historical_or_resolved`
- To: `Destroyed`

### `ResolvePlacedCompletionOutcomePendingRunning`
- From: `Running`
- On: `ResolvePlacedCompletionOutcome`(obligation)
- Guards:
  - `pending`
- To: `Running`

### `ResolvePlacedCompletionOutcomePendingStopped`
- From: `Stopped`
- On: `ResolvePlacedCompletionOutcome`(obligation)
- Guards:
  - `pending`
- To: `Stopped`

### `ResolvePlacedCompletionOutcomePendingCompleted`
- From: `Completed`
- On: `ResolvePlacedCompletionOutcome`(obligation)
- Guards:
  - `pending`
- To: `Completed`

### `ResolvePlacedCompletionOutcomeReplayRunning`
- From: `Running`
- On: `ResolvePlacedCompletionOutcome`(obligation)
- Guards:
  - `already_resolved`
- To: `Running`

### `ResolvePlacedCompletionOutcomeReplayStopped`
- From: `Stopped`
- On: `ResolvePlacedCompletionOutcome`(obligation)
- Guards:
  - `already_resolved`
- To: `Stopped`

### `ResolvePlacedCompletionOutcomeReplayCompleted`
- From: `Completed`
- On: `ResolvePlacedCompletionOutcome`(obligation)
- Guards:
  - `already_resolved`
- To: `Completed`

### `ResolvePlacedCompletionOutcomeHistoricalReplayRunning`
- From: `Running`
- On: `ResolvePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Running`

### `ResolvePlacedCompletionOutcomeHistoricalReplayStopped`
- From: `Stopped`
- On: `ResolvePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Stopped`

### `ResolvePlacedCompletionOutcomeHistoricalReplayCompleted`
- From: `Completed`
- On: `ResolvePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Completed`

### `ResolvePlacedCompletionOutcomeHistoricalReplayDestroyed`
- From: `Destroyed`
- On: `ResolvePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Destroyed`

### `ClosePlacedCompletionOutcomePendingRunning`
- From: `Running`
- On: `ClosePlacedCompletionOutcome`(obligation)
- Guards:
  - `pending`
- To: `Running`

### `ClosePlacedCompletionOutcomePendingStopped`
- From: `Stopped`
- On: `ClosePlacedCompletionOutcome`(obligation)
- Guards:
  - `pending`
- To: `Stopped`

### `ClosePlacedCompletionOutcomePendingCompleted`
- From: `Completed`
- On: `ClosePlacedCompletionOutcome`(obligation)
- Guards:
  - `pending`
- To: `Completed`

### `ClosePlacedCompletionOutcomeReplayRunning`
- From: `Running`
- On: `ClosePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Running`

### `ClosePlacedCompletionOutcomeReplayStopped`
- From: `Stopped`
- On: `ClosePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Stopped`

### `ClosePlacedCompletionOutcomeReplayCompleted`
- From: `Completed`
- On: `ClosePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Completed`

### `ClosePlacedCompletionOutcomeReplayDestroyed`
- From: `Destroyed`
- On: `ClosePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Destroyed`

### `AcknowledgePlacedCompletionOutcomePresentRunning`
- From: `Running`
- On: `AcknowledgePlacedCompletionOutcome`(obligation)
- Guards:
  - `resolved`
- To: `Running`

### `AcknowledgePlacedCompletionOutcomePresentStopped`
- From: `Stopped`
- On: `AcknowledgePlacedCompletionOutcome`(obligation)
- Guards:
  - `resolved`
- To: `Stopped`

### `AcknowledgePlacedCompletionOutcomePresentCompleted`
- From: `Completed`
- On: `AcknowledgePlacedCompletionOutcome`(obligation)
- Guards:
  - `resolved`
- To: `Completed`

### `AcknowledgePlacedCompletionOutcomeReplayRunning`
- From: `Running`
- On: `AcknowledgePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Running`

### `AcknowledgePlacedCompletionOutcomeReplayStopped`
- From: `Stopped`
- On: `AcknowledgePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Stopped`

### `AcknowledgePlacedCompletionOutcomeReplayCompleted`
- From: `Completed`
- On: `AcknowledgePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Completed`

### `AcknowledgePlacedCompletionOutcomeReplayDestroyed`
- From: `Destroyed`
- On: `AcknowledgePlacedCompletionOutcome`(obligation)
- Guards:
  - `custody_absent`
  - `historical_sequence`
- To: `Destroyed`

### `DisposePlacedCompletionOutcomeRunning`
- From: `Running`
- On: `DisposePlacedCompletionOutcome`(obligation)
- To: `Running`

### `DisposePlacedCompletionOutcomeStopped`
- From: `Stopped`
- On: `DisposePlacedCompletionOutcome`(obligation)
- To: `Stopped`

### `DisposePlacedCompletionOutcomeCompleted`
- From: `Completed`
- On: `DisposePlacedCompletionOutcome`(obligation)
- To: `Completed`

### `DisposePlacedCompletionOutcomeDestroyed`
- From: `Destroyed`
- On: `DisposePlacedCompletionOutcome`(obligation)
- To: `Destroyed`

### `GrantOperatorScopes`
- From: `Running`
- On: `GrantOperatorScopes`(principal, scopes, expires_at_ms)
- Guards:
  - `scopes_nonempty`
- Emits: `GrantRecorded`
- To: `Running`

### `RevokeOperatorScopesAll`
- From: `Running`
- On: `RevokeOperatorScopes`(principal, revoked, remaining)
- Guards:
  - `grant_present`
  - `revoked_nonempty`
  - `remaining_empty`
  - `revoked_are_granted`
  - `partition_covers_grant`
- Emits: `GrantRevoked`
- To: `Running`

### `RevokeOperatorScopesPartial`
- From: `Running`
- On: `RevokeOperatorScopes`(principal, revoked, remaining)
- Guards:
  - `grant_present`
  - `revoked_nonempty`
  - `remaining_nonempty`
  - `revoked_are_granted`
  - `remaining_are_granted`
  - `revoked_disjoint_from_remaining`
  - `partition_covers_grant`
- Emits: `GrantRevoked`
- To: `Running`

### `RevokeOperatorScopesAbsent`
- From: `Running`
- On: `RevokeOperatorScopes`(principal, revoked, remaining)
- Guards:
  - `grant_absent`
  - `revoked_empty`
  - `remaining_empty`
- To: `Running`

### `ResolveMemberOperatorAdmissionAdmittedRunning`
- From: `Running`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_matches`
  - `placed_carrier_binding_active`
- Emits: `MemberOperatorAdmitted`
- To: `Running`

### `ResolveMemberOperatorAdmissionAdmittedStopped`
- From: `Stopped`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_matches`
  - `placed_carrier_binding_active`
- Emits: `MemberOperatorAdmitted`
- To: `Stopped`

### `ResolveMemberOperatorAdmissionAdmittedCompleted`
- From: `Completed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_matches`
  - `placed_carrier_binding_active`
- Emits: `MemberOperatorAdmitted`
- To: `Completed`

### `ResolveMemberOperatorAdmissionAdmittedDestroyed`
- From: `Destroyed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_matches`
  - `placed_carrier_binding_active`
- Emits: `MemberOperatorAdmitted`
- To: `Destroyed`

### `ResolveMemberOperatorAdmissionUnknownIdentityRunning`
- From: `Running`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_unknown`
- Emits: `MemberOperatorRejected`
- To: `Running`

### `ResolveMemberOperatorAdmissionUnknownIdentityStopped`
- From: `Stopped`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_unknown`
- Emits: `MemberOperatorRejected`
- To: `Stopped`

### `ResolveMemberOperatorAdmissionUnknownIdentityCompleted`
- From: `Completed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_unknown`
- Emits: `MemberOperatorRejected`
- To: `Completed`

### `ResolveMemberOperatorAdmissionUnknownIdentityDestroyed`
- From: `Destroyed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_unknown`
- Emits: `MemberOperatorRejected`
- To: `Destroyed`

### `ResolveMemberOperatorAdmissionSenderKeyMismatchRunning`
- From: `Running`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Running`

### `ResolveMemberOperatorAdmissionSenderKeyMismatchStopped`
- From: `Stopped`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Stopped`

### `ResolveMemberOperatorAdmissionSenderKeyMismatchCompleted`
- From: `Completed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Completed`

### `ResolveMemberOperatorAdmissionSenderKeyMismatchDestroyed`
- From: `Destroyed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Destroyed`

### `ResolveMemberOperatorAdmissionStaleGenerationRunning`
- From: `Running`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Running`

### `ResolveMemberOperatorAdmissionStaleGenerationStopped`
- From: `Stopped`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Stopped`

### `ResolveMemberOperatorAdmissionStaleGenerationCompleted`
- From: `Completed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Completed`

### `ResolveMemberOperatorAdmissionStaleGenerationDestroyed`
- From: `Destroyed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Destroyed`

### `ResolveMemberOperatorAdmissionStaleFenceRunning`
- From: `Running`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Running`

### `ResolveMemberOperatorAdmissionStaleFenceStopped`
- From: `Stopped`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Stopped`

### `ResolveMemberOperatorAdmissionStaleFenceCompleted`
- From: `Completed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Completed`

### `ResolveMemberOperatorAdmissionStaleFenceDestroyed`
- From: `Destroyed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Destroyed`

### `ResolveMemberOperatorAdmissionStaleSessionRunning`
- From: `Running`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Running`

### `ResolveMemberOperatorAdmissionStaleSessionStopped`
- From: `Stopped`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Stopped`

### `ResolveMemberOperatorAdmissionStaleSessionCompleted`
- From: `Completed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Completed`

### `ResolveMemberOperatorAdmissionStaleSessionDestroyed`
- From: `Destroyed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Destroyed`

### `ResolveMemberOperatorAdmissionNoPlacementRunning`
- From: `Running`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_absent`
- Emits: `MemberOperatorRejected`
- To: `Running`

### `ResolveMemberOperatorAdmissionNoPlacementStopped`
- From: `Stopped`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_absent`
- Emits: `MemberOperatorRejected`
- To: `Stopped`

### `ResolveMemberOperatorAdmissionNoPlacementCompleted`
- From: `Completed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_absent`
- Emits: `MemberOperatorRejected`
- To: `Completed`

### `ResolveMemberOperatorAdmissionNoPlacementDestroyed`
- From: `Destroyed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_absent`
- Emits: `MemberOperatorRejected`
- To: `Destroyed`

### `ResolveMemberOperatorAdmissionStaleHostRunning`
- From: `Running`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Running`

### `ResolveMemberOperatorAdmissionStaleHostStopped`
- From: `Stopped`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Stopped`

### `ResolveMemberOperatorAdmissionStaleHostCompleted`
- From: `Completed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Completed`

### `ResolveMemberOperatorAdmissionStaleHostDestroyed`
- From: `Destroyed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Destroyed`

### `ResolveMemberOperatorAdmissionStaleHostBindingGenerationRunning`
- From: `Running`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Running`

### `ResolveMemberOperatorAdmissionStaleHostBindingGenerationStopped`
- From: `Stopped`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Stopped`

### `ResolveMemberOperatorAdmissionStaleHostBindingGenerationCompleted`
- From: `Completed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Completed`

### `ResolveMemberOperatorAdmissionStaleHostBindingGenerationDestroyed`
- From: `Destroyed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_mismatch`
- Emits: `MemberOperatorRejected`
- To: `Destroyed`

### `ResolveMemberOperatorAdmissionHostRevokedRunning`
- From: `Running`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_matches`
  - `placed_carrier_binding_inactive`
- Emits: `MemberOperatorRejected`
- To: `Running`

### `ResolveMemberOperatorAdmissionHostRevokedStopped`
- From: `Stopped`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_matches`
  - `placed_carrier_binding_inactive`
- Emits: `MemberOperatorRejected`
- To: `Stopped`

### `ResolveMemberOperatorAdmissionHostRevokedCompleted`
- From: `Completed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_matches`
  - `placed_carrier_binding_inactive`
- Emits: `MemberOperatorRejected`
- To: `Completed`

### `ResolveMemberOperatorAdmissionHostRevokedDestroyed`
- From: `Destroyed`
- On: `ResolveMemberOperatorAdmission`(agent_identity, requester_generation, requester_fence_token, requester_host_id, requester_host_binding_generation, requester_member_session_id, sender_peer_id, request_id)
- Guards:
  - `identity_known`
  - `sender_key_matches`
  - `generation_matches`
  - `fence_matches`
  - `member_session_matches`
  - `placement_present`
  - `requester_host_matches`
  - `host_binding_generation_matches`
  - `placed_carrier_binding_inactive`
- Emits: `MemberOperatorRejected`
- To: `Destroyed`

### `ClassifyFlowStepDispatchLocalRunning`
- From: `Running`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `placement_absent`
  - `not_overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Running`

### `ClassifyFlowStepDispatchLocalStopped`
- From: `Stopped`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `placement_absent`
  - `not_overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Stopped`

### `ClassifyFlowStepDispatchLocalCompleted`
- From: `Completed`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `placement_absent`
  - `not_overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Completed`

### `ClassifyFlowStepDispatchRemoteTurnDirectiveRunning`
- From: `Running`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `placement_present`
  - `host_supports_tracked_turns`
  - `placed_carrier_binding_active`
  - `not_overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Running`

### `ClassifyFlowStepDispatchRemoteTurnDirectiveStopped`
- From: `Stopped`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `placement_present`
  - `host_supports_tracked_turns`
  - `placed_carrier_binding_active`
  - `not_overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Stopped`

### `ClassifyFlowStepDispatchRemoteTurnDirectiveCompleted`
- From: `Completed`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `placement_present`
  - `host_supports_tracked_turns`
  - `placed_carrier_binding_active`
  - `not_overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Completed`

### `ClassifyFlowStepDispatchRejectedOverlayAutonomousRunning`
- From: `Running`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Running`

### `ClassifyFlowStepDispatchRejectedOverlayAutonomousStopped`
- From: `Stopped`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Stopped`

### `ClassifyFlowStepDispatchRejectedOverlayAutonomousCompleted`
- From: `Completed`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Completed`

### `ClassifyFlowStepDispatchRejectedHostIncapableRunning`
- From: `Running`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `placement_present`
  - `host_lacks_tracked_turn_support`
  - `placed_carrier_binding_active`
  - `not_overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Running`

### `ClassifyFlowStepDispatchRejectedHostIncapableStopped`
- From: `Stopped`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `placement_present`
  - `host_lacks_tracked_turn_support`
  - `placed_carrier_binding_active`
  - `not_overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Stopped`

### `ClassifyFlowStepDispatchRejectedHostIncapableCompleted`
- From: `Completed`
- On: `ClassifyFlowStepDispatch`(run_id, step_id, target, overlay_present)
- Guards:
  - `placement_present`
  - `host_lacks_tracked_turn_support`
  - `placed_carrier_binding_active`
  - `not_overlay_autonomous`
- Emits: `FlowStepDispatchClassified`
- To: `Completed`

### `CommitSupervisorRotationRunning`
- From: `Running`
- On: `CommitSupervisorRotation`(current_peer_id, current_epoch, current_protocol_version, operation_id, next_peer_id, next_signing_key, next_epoch, next_protocol_version)
- Guards:
  - `current_supervisor_matches`
  - `next_epoch_is_successor`
  - `next_authority_changes_peer`
  - `pending_operation_matches`
  - `pending_authority_matches_next`
- Emits: `PersistSupervisorAuthority`
- To: `Running`

### `CommitSupervisorRotationStopped`
- From: `Stopped`
- On: `CommitSupervisorRotation`(current_peer_id, current_epoch, current_protocol_version, operation_id, next_peer_id, next_signing_key, next_epoch, next_protocol_version)
- Guards:
  - `current_supervisor_matches`
  - `next_epoch_is_successor`
  - `next_authority_changes_peer`
  - `pending_operation_matches`
  - `pending_authority_matches_next`
- Emits: `PersistSupervisorAuthority`
- To: `Stopped`

### `CommitSupervisorRotationCompleted`
- From: `Completed`
- On: `CommitSupervisorRotation`(current_peer_id, current_epoch, current_protocol_version, operation_id, next_peer_id, next_signing_key, next_epoch, next_protocol_version)
- Guards:
  - `current_supervisor_matches`
  - `next_epoch_is_successor`
  - `next_authority_changes_peer`
  - `pending_operation_matches`
  - `pending_authority_matches_next`
- Emits: `PersistSupervisorAuthority`
- To: `Completed`

### `ClearSupervisorAuthorityForDestroy`
- From: `Destroyed`
- On: `ClearSupervisorAuthorityForDestroy`(current_peer_id, current_signing_key, current_epoch, protocol_version)
- Guards:
  - `current_supervisor_matches`
- Emits: `DeleteSupervisorAuthority`
- To: `Destroyed`

### `RestoreSupervisorAuthorityAfterDestroyRollback`
- From: `Destroyed`
- On: `RestoreSupervisorAuthorityAfterDestroyRollback`(peer_id, signing_key, epoch, protocol_version, pending_operation_id, pending_peer_id, pending_signing_key, pending_epoch, pending_protocol_version, pending_accepted_peer_ids, pending_member_target_names, pending_member_target_addresses)
- Guards:
  - `supervisor_authority_absent`
  - `pending_shape_consistent`
  - `pending_member_targets_aligned`
- Emits: `PersistSupervisorAuthority`
- To: `Destroyed`

### `ForceCancelRunning`
- From: `Running`
- On: `ForceCancel`(agent_identity)
- Guards:
  - `identity_known`
  - `runtime_live`
  - `member_not_retiring`
  - `placed_carrier_binding_active_or_local`
- Emits: `FlowTerminalized`
- To: `Running`

### `ForceCancelRunningRuntimeNotLive`
- From: `Running`
- On: `ForceCancel`(agent_identity)
- Guards:
  - `identity_known`
  - `runtime_not_live`
- To: `Running`

### `ForceCancelRunningAlreadyRetiring`
- From: `Running`
- On: `ForceCancel`(agent_identity)
- Guards:
  - `identity_known`
  - `runtime_live`
  - `member_retiring`
- To: `Running`

### `SubscribeAgentEventsRunning`
- From: `Running`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_bound`
  - `placement_absent`
- Emits: `AuthorizeAgentEventSubscription`
- To: `Running`

### `SubscribeAgentEventsStopped`
- From: `Stopped`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_bound`
  - `placement_absent`
- Emits: `AuthorizeAgentEventSubscription`
- To: `Stopped`

### `SubscribeAgentEventsCompleted`
- From: `Completed`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_bound`
  - `placement_absent`
- Emits: `AuthorizeAgentEventSubscription`
- To: `Completed`

### `SubscribeAgentEventsDestroyed`
- From: `Destroyed`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_bound`
  - `placement_absent`
- Emits: `AuthorizeAgentEventSubscription`
- To: `Destroyed`

### `SubscribeAgentEventsExternalRunning`
- From: `Running`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_bound`
  - `placement_present`
  - `placed_carrier_binding_active`
- Emits: `AuthorizeExternalAgentEventSubscription`
- To: `Running`

### `SubscribeAgentEventsExternalStopped`
- From: `Stopped`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_bound`
  - `placement_present`
  - `placed_carrier_binding_active`
- Emits: `AuthorizeExternalAgentEventSubscription`
- To: `Stopped`

### `SubscribeAgentEventsExternalCompleted`
- From: `Completed`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_bound`
  - `placement_present`
  - `placed_carrier_binding_active`
- Emits: `AuthorizeExternalAgentEventSubscription`
- To: `Completed`

### `SubscribeAgentEventsExternalDestroyed`
- From: `Destroyed`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_bound`
  - `placement_present`
  - `placed_carrier_binding_active`
- Emits: `AuthorizeExternalAgentEventSubscription`
- To: `Destroyed`

### `SubscribeAgentEventsMissingMemberRunning`
- From: `Running`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_absent`
- Emits: `RejectAgentEventSubscription`
- To: `Running`

### `SubscribeAgentEventsMissingMemberStopped`
- From: `Stopped`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_absent`
- Emits: `RejectAgentEventSubscription`
- To: `Stopped`

### `SubscribeAgentEventsMissingMemberCompleted`
- From: `Completed`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_absent`
- Emits: `RejectAgentEventSubscription`
- To: `Completed`

### `SubscribeAgentEventsMissingMemberDestroyed`
- From: `Destroyed`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_absent`
- Emits: `RejectAgentEventSubscription`
- To: `Destroyed`

### `SubscribeAgentEventsMissingSessionRunning`
- From: `Running`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_unbound`
- Emits: `RejectAgentEventSubscription`
- To: `Running`

### `SubscribeAgentEventsMissingSessionStopped`
- From: `Stopped`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_unbound`
- Emits: `RejectAgentEventSubscription`
- To: `Stopped`

### `SubscribeAgentEventsMissingSessionCompleted`
- From: `Completed`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_unbound`
- Emits: `RejectAgentEventSubscription`
- To: `Completed`

### `SubscribeAgentEventsMissingSessionDestroyed`
- From: `Destroyed`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_live`
  - `session_unbound`
- Emits: `RejectAgentEventSubscription`
- To: `Destroyed`

### `SubscribeAgentEventsRuntimeNotLiveRunning`
- From: `Running`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_not_live`
- Emits: `RejectAgentEventSubscription`
- To: `Running`

### `SubscribeAgentEventsRuntimeNotLiveStopped`
- From: `Stopped`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_not_live`
- Emits: `RejectAgentEventSubscription`
- To: `Stopped`

### `SubscribeAgentEventsRuntimeNotLiveCompleted`
- From: `Completed`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_not_live`
- Emits: `RejectAgentEventSubscription`
- To: `Completed`

### `SubscribeAgentEventsRuntimeNotLiveDestroyed`
- From: `Destroyed`
- On: `SubscribeAgentEvents`(agent_identity)
- Guards:
  - `identity_present`
  - `runtime_not_live`
- Emits: `RejectAgentEventSubscription`
- To: `Destroyed`

### `SubscribeAllAgentEventsRunning`
- From: `Running`
- On: `SubscribeAllAgentEvents`(session_bound_runtimes, external_members)
- Guards:
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `external_carrier_bindings_active`
  - `session_bound_or_no_live_members`
- Emits: `AuthorizeAllAgentEventSubscription`
- To: `Running`

### `SubscribeAllAgentEventsStopped`
- From: `Stopped`
- On: `SubscribeAllAgentEvents`(session_bound_runtimes, external_members)
- Guards:
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `external_carrier_bindings_active`
  - `session_bound_or_no_live_members`
- Emits: `AuthorizeAllAgentEventSubscription`
- To: `Stopped`

### `SubscribeAllAgentEventsCompleted`
- From: `Completed`
- On: `SubscribeAllAgentEvents`(session_bound_runtimes, external_members)
- Guards:
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `external_carrier_bindings_active`
  - `session_bound_or_no_live_members`
- Emits: `AuthorizeAllAgentEventSubscription`
- To: `Completed`

### `SubscribeAllAgentEventsDestroyed`
- From: `Destroyed`
- On: `SubscribeAllAgentEvents`(session_bound_runtimes, external_members)
- Guards:
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `external_carrier_bindings_active`
  - `session_bound_or_no_live_members`
- Emits: `AuthorizeAllAgentEventSubscription`
- To: `Destroyed`

### `SubscribeAllAgentEventsNoSessionBindingsRunning`
- From: `Running`
- On: `SubscribeAllAgentEvents`(session_bound_runtimes, external_members)
- Guards:
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `no_session_bound_runtime`
  - `live_members_present`
- Emits: `RejectAllAgentEventSubscription`
- To: `Running`

### `SubscribeAllAgentEventsNoSessionBindingsStopped`
- From: `Stopped`
- On: `SubscribeAllAgentEvents`(session_bound_runtimes, external_members)
- Guards:
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `no_session_bound_runtime`
  - `live_members_present`
- Emits: `RejectAllAgentEventSubscription`
- To: `Stopped`

### `SubscribeAllAgentEventsNoSessionBindingsCompleted`
- From: `Completed`
- On: `SubscribeAllAgentEvents`(session_bound_runtimes, external_members)
- Guards:
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `no_session_bound_runtime`
  - `live_members_present`
- Emits: `RejectAllAgentEventSubscription`
- To: `Completed`

### `SubscribeAllAgentEventsNoSessionBindingsDestroyed`
- From: `Destroyed`
- On: `SubscribeAllAgentEvents`(session_bound_runtimes, external_members)
- Guards:
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `no_session_bound_runtime`
  - `live_members_present`
- Emits: `RejectAllAgentEventSubscription`
- To: `Destroyed`

### `SubscribeMobEventsRunning`
- From: `Running`
- On: `SubscribeMobEvents`(initial_cursor, channel_capacity, poll_interval_ms, session_bound_runtimes, external_members)
- Guards:
  - `channel_capacity_positive`
  - `poll_interval_positive`
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `external_carrier_bindings_active`
- Emits: `AuthorizeMobEventRouter`
- To: `Running`

### `SubscribeMobEventsStopped`
- From: `Stopped`
- On: `SubscribeMobEvents`(initial_cursor, channel_capacity, poll_interval_ms, session_bound_runtimes, external_members)
- Guards:
  - `channel_capacity_positive`
  - `poll_interval_positive`
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `external_carrier_bindings_active`
- Emits: `AuthorizeMobEventRouter`
- To: `Stopped`

### `SubscribeMobEventsCompleted`
- From: `Completed`
- On: `SubscribeMobEvents`(initial_cursor, channel_capacity, poll_interval_ms, session_bound_runtimes, external_members)
- Guards:
  - `channel_capacity_positive`
  - `poll_interval_positive`
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `external_carrier_bindings_active`
- Emits: `AuthorizeMobEventRouter`
- To: `Completed`

### `SubscribeMobEventsDestroyed`
- From: `Destroyed`
- On: `SubscribeMobEvents`(initial_cursor, channel_capacity, poll_interval_ms, session_bound_runtimes, external_members)
- Guards:
  - `channel_capacity_positive`
  - `poll_interval_positive`
  - `session_bound_runtimes_match`
  - `external_members_match`
  - `external_carrier_bindings_active`
- Emits: `AuthorizeMobEventRouter`
- To: `Destroyed`

### `SubscribeStructuralEventsRunning`
- From: `Running`
- On: `SubscribeStructuralEvents`(after_cursor, latest_cursor, explicit_after_cursor, batch_limit, channel_capacity)
- Guards:
  - `cursor_not_stale`
  - `batch_limit_positive`
  - `channel_capacity_positive`
- Emits: `AuthorizeStructuralEventSubscription`
- To: `Running`

### `SubscribeStructuralEventsStopped`
- From: `Stopped`
- On: `SubscribeStructuralEvents`(after_cursor, latest_cursor, explicit_after_cursor, batch_limit, channel_capacity)
- Guards:
  - `cursor_not_stale`
  - `batch_limit_positive`
  - `channel_capacity_positive`
- Emits: `AuthorizeStructuralEventSubscription`
- To: `Stopped`

### `SubscribeStructuralEventsCompleted`
- From: `Completed`
- On: `SubscribeStructuralEvents`(after_cursor, latest_cursor, explicit_after_cursor, batch_limit, channel_capacity)
- Guards:
  - `cursor_not_stale`
  - `batch_limit_positive`
  - `channel_capacity_positive`
- Emits: `AuthorizeStructuralEventSubscription`
- To: `Completed`

### `SubscribeStructuralEventsDestroyed`
- From: `Destroyed`
- On: `SubscribeStructuralEvents`(after_cursor, latest_cursor, explicit_after_cursor, batch_limit, channel_capacity)
- Guards:
  - `cursor_not_stale`
  - `batch_limit_positive`
  - `channel_capacity_positive`
- Emits: `AuthorizeStructuralEventSubscription`
- To: `Destroyed`

### `SubscribeStructuralEventsStaleRunning`
- From: `Running`
- On: `SubscribeStructuralEvents`(after_cursor, latest_cursor, explicit_after_cursor, batch_limit, channel_capacity)
- Guards:
  - `cursor_stale`
- Emits: `RejectStructuralEventSubscription`
- To: `Running`

### `SubscribeStructuralEventsStaleStopped`
- From: `Stopped`
- On: `SubscribeStructuralEvents`(after_cursor, latest_cursor, explicit_after_cursor, batch_limit, channel_capacity)
- Guards:
  - `cursor_stale`
- Emits: `RejectStructuralEventSubscription`
- To: `Stopped`

### `SubscribeStructuralEventsStaleCompleted`
- From: `Completed`
- On: `SubscribeStructuralEvents`(after_cursor, latest_cursor, explicit_after_cursor, batch_limit, channel_capacity)
- Guards:
  - `cursor_stale`
- Emits: `RejectStructuralEventSubscription`
- To: `Completed`

### `SubscribeStructuralEventsStaleDestroyed`
- From: `Destroyed`
- On: `SubscribeStructuralEvents`(after_cursor, latest_cursor, explicit_after_cursor, batch_limit, channel_capacity)
- Guards:
  - `cursor_stale`
- Emits: `RejectStructuralEventSubscription`
- To: `Destroyed`

### `PollEventsStrictRunning`
- From: `Running`
- On: `PollEventsStrict`(after_cursor, latest_cursor, limit)
- Guards:
  - `cursor_not_stale`
- Emits: `AuthorizeStrictEventPoll`
- To: `Running`

### `PollEventsStrictStopped`
- From: `Stopped`
- On: `PollEventsStrict`(after_cursor, latest_cursor, limit)
- Guards:
  - `cursor_not_stale`
- Emits: `AuthorizeStrictEventPoll`
- To: `Stopped`

### `PollEventsStrictCompleted`
- From: `Completed`
- On: `PollEventsStrict`(after_cursor, latest_cursor, limit)
- Guards:
  - `cursor_not_stale`
- Emits: `AuthorizeStrictEventPoll`
- To: `Completed`

### `PollEventsStrictDestroyed`
- From: `Destroyed`
- On: `PollEventsStrict`(after_cursor, latest_cursor, limit)
- Guards:
  - `cursor_not_stale`
- Emits: `AuthorizeStrictEventPoll`
- To: `Destroyed`

### `PollEventsStrictStaleRunning`
- From: `Running`
- On: `PollEventsStrict`(after_cursor, latest_cursor, limit)
- Guards:
  - `cursor_stale`
- Emits: `RejectStrictEventPoll`
- To: `Running`

### `PollEventsStrictStaleStopped`
- From: `Stopped`
- On: `PollEventsStrict`(after_cursor, latest_cursor, limit)
- Guards:
  - `cursor_stale`
- Emits: `RejectStrictEventPoll`
- To: `Stopped`

### `PollEventsStrictStaleCompleted`
- From: `Completed`
- On: `PollEventsStrict`(after_cursor, latest_cursor, limit)
- Guards:
  - `cursor_stale`
- Emits: `RejectStrictEventPoll`
- To: `Completed`

### `PollEventsStrictStaleDestroyed`
- From: `Destroyed`
- On: `PollEventsStrict`(after_cursor, latest_cursor, limit)
- Guards:
  - `cursor_stale`
- Emits: `RejectStrictEventPoll`
- To: `Destroyed`

### `AuthorizeMobEventRouterMemberSubscriptionRunning`
- From: `Running`
- On: `AuthorizeMobEventRouterMemberSubscription`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_runtime_matches`
  - `runtime_live`
  - `fence_matches`
  - `session_bound`
- Emits: `AuthorizeMobEventRouterMemberSubscription`
- To: `Running`

### `AuthorizeMobEventRouterMemberSubscriptionStopped`
- From: `Stopped`
- On: `AuthorizeMobEventRouterMemberSubscription`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_runtime_matches`
  - `runtime_live`
  - `fence_matches`
  - `session_bound`
- Emits: `AuthorizeMobEventRouterMemberSubscription`
- To: `Stopped`

### `AuthorizeMobEventRouterMemberSubscriptionCompleted`
- From: `Completed`
- On: `AuthorizeMobEventRouterMemberSubscription`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_runtime_matches`
  - `runtime_live`
  - `fence_matches`
  - `session_bound`
- Emits: `AuthorizeMobEventRouterMemberSubscription`
- To: `Completed`

### `AuthorizeMobEventRouterMemberSubscriptionDestroyed`
- From: `Destroyed`
- On: `AuthorizeMobEventRouterMemberSubscription`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_runtime_matches`
  - `runtime_live`
  - `fence_matches`
  - `session_bound`
- Emits: `AuthorizeMobEventRouterMemberSubscription`
- To: `Destroyed`

### `AuthorizeMobEventRouterMemberRemovalMissingRunning`
- From: `Running`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_absent`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Running`

### `AuthorizeMobEventRouterMemberRemovalMissingStopped`
- From: `Stopped`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_absent`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Stopped`

### `AuthorizeMobEventRouterMemberRemovalMissingCompleted`
- From: `Completed`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_absent`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Completed`

### `AuthorizeMobEventRouterMemberRemovalMissingDestroyed`
- From: `Destroyed`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_absent`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Destroyed`

### `AuthorizeMobEventRouterMemberRemovalUnboundRunning`
- From: `Running`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_present`
  - `session_unbound`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Running`

### `AuthorizeMobEventRouterMemberRemovalUnboundStopped`
- From: `Stopped`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_present`
  - `session_unbound`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Stopped`

### `AuthorizeMobEventRouterMemberRemovalUnboundCompleted`
- From: `Completed`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_present`
  - `session_unbound`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Completed`

### `AuthorizeMobEventRouterMemberRemovalUnboundDestroyed`
- From: `Destroyed`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_present`
  - `session_unbound`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Destroyed`

### `AuthorizeMobEventRouterMemberRemovalRuntimeNotLiveRunning`
- From: `Running`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_present`
  - `session_bound`
  - `runtime_not_live`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Running`

### `AuthorizeMobEventRouterMemberRemovalRuntimeNotLiveStopped`
- From: `Stopped`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_present`
  - `session_bound`
  - `runtime_not_live`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Stopped`

### `AuthorizeMobEventRouterMemberRemovalRuntimeNotLiveCompleted`
- From: `Completed`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_present`
  - `session_bound`
  - `runtime_not_live`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Completed`

### `AuthorizeMobEventRouterMemberRemovalRuntimeNotLiveDestroyed`
- From: `Destroyed`
- On: `AuthorizeMobEventRouterMemberRemoval`(agent_identity)
- Guards:
  - `identity_present`
  - `session_bound`
  - `runtime_not_live`
- Emits: `AuthorizeMobEventRouterMemberRemoval`
- To: `Destroyed`

### `ShutdownRunning`
- From: `Running`
- On: `Shutdown`()
- Guards:
  - `explicit_resume_settled`
  - `adaptive_lifecycle_drained`
- Emits: `EmitRunLifecycleNotice`, `HoldMemberRunStarts`, `MemberWakesAbandoned`, `CloseMemberPeerIngress`
- To: `Stopped`

### `ShutdownStopped`
- From: `Stopped`
- On: `Shutdown`()
- Guards:
  - `explicit_resume_settled`
  - `adaptive_lifecycle_drained`
- Emits: `EmitRunLifecycleNotice`, `HoldMemberRunStarts`
- To: `Stopped`

### `ShutdownCompleted`
- From: `Completed`
- On: `Shutdown`()
- Guards:
  - `explicit_resume_settled`
  - `adaptive_lifecycle_drained`
- Emits: `EmitRunLifecycleNotice`, `HoldMemberRunStarts`
- To: `Completed`

### `CancelFlowRunning`
- From: `Running`
- On: `CancelFlow`(run_id)
- Guards:
  - `run_known`
- Emits: `NotifyCoordinator`
- To: `Running`

### `InitializeOrchestratorRunning`
- From: `Running`
- On: `InitializeOrchestrator`()
- Guards:
  - `lifecycle_origin_open`
- Emits: `NotifyCoordinator`
- To: `Running`

### `BindCoordinatorRunning`
- From: `Running`
- On: `BindCoordinator`()
- Guards:
  - `lifecycle_origin_open`
- Emits: `NotifyCoordinator`
- To: `Running`

### `UnbindCoordinatorRunning`
- From: `Running`
- On: `UnbindCoordinator`()
- Emits: `NotifyCoordinator`
- To: `Running`

### `StageSpawnRunning`
- From: `Running`
- On: `StageSpawn`(agent_identity, session_id)
- Guards:
  - `lifecycle_origin_open`
  - `pending_identity_unused`
- Emits: `ExposePendingSpawn`, `PendingSpawnOperationOwnerAuthorized`
- To: `Running`

### `StopOrchestratorRunning`
- From: `Running`
- On: `StopOrchestrator`()
- Emits: `NotifyCoordinator`
- To: `Running`

### `StopOrchestratorStopped`
- From: `Stopped`
- On: `StopOrchestrator`()
- Emits: `NotifyCoordinator`
- To: `Stopped`

### `StopOrchestratorCompleted`
- From: `Completed`
- On: `StopOrchestrator`()
- Emits: `NotifyCoordinator`
- To: `Completed`

### `ResumeOrchestratorRunning`
- From: `Running`
- On: `ResumeOrchestrator`()
- Emits: `NotifyCoordinator`
- To: `Running`

### `ResumeOrchestratorStopped`
- From: `Stopped`
- On: `ResumeOrchestrator`()
- Emits: `NotifyCoordinator`
- To: `Stopped`

### `ResumeOrchestratorCompleted`
- From: `Completed`
- On: `ResumeOrchestrator`()
- Emits: `NotifyCoordinator`
- To: `Completed`

### `DestroyOrchestratorRunning`
- From: `Running`
- On: `DestroyOrchestrator`()
- Emits: `NotifyCoordinator`
- To: `Running`

### `DestroyOrchestratorStopped`
- From: `Stopped`
- On: `DestroyOrchestrator`()
- Emits: `NotifyCoordinator`
- To: `Stopped`

### `DestroyOrchestratorCompleted`
- From: `Completed`
- On: `DestroyOrchestrator`()
- Emits: `NotifyCoordinator`
- To: `Completed`

### `ForceCancelMemberRunning`
- From: `Running`
- On: `ForceCancelMember`()
- Emits: `EmitMemberTerminalNotice`
- To: `Running`

### `MemberPeerExposedRunning`
- From: `Running`
- On: `MemberPeerExposed`()
- Emits: `AdmitPeerInput`
- To: `Running`

### `MemberTerminalizedRunning`
- From: `Running`
- On: `MemberTerminalized`()
- Emits: `EmitMemberTerminalNotice`
- To: `Running`

### `OperationPeerTrustedRunning`
- From: `Running`
- On: `OperationPeerTrusted`()
- Emits: `AdmitPeerInput`
- To: `Running`

### `PeerInputAdmittedRunning`
- From: `Running`
- On: `PeerInputAdmitted`()
- Emits: `AdmitPeerInput`
- To: `Running`

### `BeginCleanupStopped`
- From: `Stopped`
- On: `BeginCleanup`()
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `BeginCleanupCompleted`
- From: `Completed`
- On: `BeginCleanup`()
- Emits: `EmitRunLifecycleNotice`, `HoldMemberRunStarts`
- To: `Stopped`

### `FinishCleanupStopped`
- From: `Stopped`
- On: `FinishCleanup`()
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `FinishCleanupCompleted`
- From: `Completed`
- On: `FinishCleanup`()
- Emits: `EmitRunLifecycleNotice`, `HoldMemberRunStarts`
- To: `Stopped`

### `RunFlowRunning`
- From: `Running`
- On: `RunFlow`(run_id, step_ids, ordered_steps, step_status, output_recorded, step_condition_results, step_has_conditions, step_dependencies, step_dependency_modes, step_branches, step_collection_policies, step_quorum_thresholds, step_target_counts, step_target_success_counts, step_target_terminal_failure_counts, escalation_threshold, max_step_retries, max_active_nodes, max_active_frames, max_frame_depth)
- Guards:
  - `lifecycle_origin_open`
  - `coordinator_bound`
  - `run_seed_is_new`
  - `run_seed_ordered_steps_match_tracked_steps`
  - `run_seed_defaults_cover_tracked_steps`
  - `run_seed_maps_cover_tracked_steps`
  - `run_seed_map_keys_are_tracked`
  - `run_seed_dependency_targets_are_tracked`
- Emits: `EmitFlowRunNotice`
- To: `Running`

### `CreateRunSeedRunning`
- From: `Running`
- On: `CreateRunSeed`(run_id, step_ids, ordered_steps, step_status, output_recorded, step_condition_results, step_has_conditions, step_dependencies, step_dependency_modes, step_branches, step_collection_policies, step_quorum_thresholds, step_target_counts, step_target_success_counts, step_target_terminal_failure_counts, escalation_threshold, max_step_retries, max_active_nodes, max_active_frames, max_frame_depth)
- Guards:
  - `lifecycle_origin_open`
  - `run_seed_is_new`
  - `run_seed_ordered_steps_match_tracked_steps`
  - `run_seed_defaults_cover_tracked_steps`
  - `run_seed_maps_cover_tracked_steps`
  - `run_seed_map_keys_are_tracked`
  - `run_seed_dependency_targets_are_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `CreateFrameSeedRunning`
- From: `Running`
- On: `CreateFrameSeed`(run_id, frame_id, frame_scope, loop_instance_id, iteration, tracked_nodes, ordered_nodes, node_kind, node_dependencies, node_dependency_modes, node_branches, node_step_ids, node_loop_ids, node_status, node_failure_policy, ready_queue, output_recorded, node_condition_results, last_admitted_node)
- Guards:
  - `lifecycle_origin_open`
  - `frame_seed_is_new`
  - `run_known`
  - `body_frame_has_parent_loop`
  - `frame_seed_has_no_last_admitted_node`
  - `frame_seed_ordered_nodes_match_tracked_nodes`
  - `frame_seed_status_covers_tracked_nodes`
  - `frame_seed_defaults_cover_tracked_nodes`
  - `frame_seed_maps_cover_tracked_nodes`
  - `frame_seed_map_keys_are_tracked`
  - `frame_seed_ready_queue_nodes_are_tracked`
  - `frame_seed_dependency_targets_are_tracked`
  - `frame_seed_node_kind_covers_tracked_nodes`
  - `frame_seed_node_kind_keys_are_tracked`
  - `frame_seed_ready_queue_matches_dependency_roots`
  - `frame_seed_step_nodes_have_exact_step_ids`
  - `frame_seed_loop_nodes_have_exact_loop_ids`
  - `frame_seed_step_id_keys_are_tracked_steps`
  - `frame_seed_loop_id_keys_are_tracked_loops`
- Emits: `EmitRunLifecycleNotice`, `FrameSeedConfirmed`
- To: `Running`

### `CreateFrameSeedAlreadySeededRunning`
- From: `Running`
- On: `CreateFrameSeed`(run_id, frame_id, frame_scope, loop_instance_id, iteration, tracked_nodes, ordered_nodes, node_kind, node_dependencies, node_dependency_modes, node_branches, node_step_ids, node_loop_ids, node_status, node_failure_policy, ready_queue, output_recorded, node_condition_results, last_admitted_node)
- Guards:
  - `frame_seed_already_tracked`
- Emits: `FrameSeedConfirmed`
- To: `Running`

### `CreateFrameSeedAlreadySeededStopped`
- From: `Stopped`
- On: `CreateFrameSeed`(run_id, frame_id, frame_scope, loop_instance_id, iteration, tracked_nodes, ordered_nodes, node_kind, node_dependencies, node_dependency_modes, node_branches, node_step_ids, node_loop_ids, node_status, node_failure_policy, ready_queue, output_recorded, node_condition_results, last_admitted_node)
- Guards:
  - `frame_seed_already_tracked`
- Emits: `FrameSeedConfirmed`
- To: `Stopped`

### `CreateFrameSeedAlreadySeededCompleted`
- From: `Completed`
- On: `CreateFrameSeed`(run_id, frame_id, frame_scope, loop_instance_id, iteration, tracked_nodes, ordered_nodes, node_kind, node_dependencies, node_dependency_modes, node_branches, node_step_ids, node_loop_ids, node_status, node_failure_policy, ready_queue, output_recorded, node_condition_results, last_admitted_node)
- Guards:
  - `frame_seed_already_tracked`
- Emits: `FrameSeedConfirmed`
- To: `Completed`

### `CreateFrameSeedAlreadySeededDestroyed`
- From: `Destroyed`
- On: `CreateFrameSeed`(run_id, frame_id, frame_scope, loop_instance_id, iteration, tracked_nodes, ordered_nodes, node_kind, node_dependencies, node_dependency_modes, node_branches, node_step_ids, node_loop_ids, node_status, node_failure_policy, ready_queue, output_recorded, node_condition_results, last_admitted_node)
- Guards:
  - `frame_seed_already_tracked`
- Emits: `FrameSeedConfirmed`
- To: `Destroyed`

### `CreateLoopSeedRunning`
- From: `Running`
- On: `CreateLoopSeed`(loop_instance_id, parent_frame_id, parent_node_id, loop_id, depth, max_iterations)
- Guards:
  - `lifecycle_origin_open`
  - `loop_seed_is_new`
  - `parent_frame_known`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `RecordLoopBodyFrameCompletedRunning`
- From: `Running`
- On: `RecordLoopBodyFrameCompleted`(loop_instance_id, iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `RecordLoopUntilConditionMetRunning`
- From: `Running`
- On: `RecordLoopUntilConditionMet`(loop_instance_id, iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `iteration_matches_last_completed`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `RecordLoopUntilConditionFailedRunning`
- From: `Running`
- On: `RecordLoopUntilConditionFailed`(loop_instance_id, iteration)
- Guards:
  - `lifecycle_origin_open`
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `iteration_matches_last_completed`
  - `iterations_remaining`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `RecordLoopUntilConditionFailedExhausted`
- From: `Running`
- On: `RecordLoopUntilConditionFailed`(loop_instance_id, iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `iteration_matches_last_completed`
  - `iterations_exhausted`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandStartRun`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `start_run_command`
  - `run_pending`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandDispatchStep`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `dispatch_step_command`
  - `has_step_id`
  - `step_tracked`
  - `dispatched_step_status`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandCompleteStep`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `complete_step_command`
  - `has_step_id`
  - `completed_step_status`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandRecordStepOutput`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_step_output_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandConditionPassed`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `condition_passed_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandConditionRejected`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `condition_rejected_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandFailStep`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `fail_step_command`
  - `has_step_id`
  - `failed_step_status`
  - `step_tracked`
  - `supervisor_escalation_not_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Running`

### `AuthorizeFlowRunReducerCommandFailStepEscalating`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `fail_step_command`
  - `has_step_id`
  - `failed_step_status`
  - `step_tracked`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`, `EscalateSupervisor`
- To: `Running`

### `AuthorizeFlowRunReducerCommandFailStepEscalationSuppressedByLifecycle`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_closed`
  - `known_run`
  - `run_running`
  - `fail_step_command`
  - `has_step_id`
  - `failed_step_status`
  - `step_tracked`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Running`

### `AuthorizeFlowRunReducerCommandSkipStep`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `skip_step_command`
  - `has_step_id`
  - `skipped_step_status`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatus`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_completed_or_skipped`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatusFailed`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_failed`
  - `supervisor_escalation_not_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Running`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatusFailedEscalating`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_failed`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`, `EscalateSupervisor`
- To: `Running`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatusFailedEscalationSuppressedByLifecycle`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_closed`
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_failed`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Running`

### `AuthorizeFlowRunReducerCommandCancelStep`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `cancel_step_command`
  - `has_step_id`
  - `step_tracked`
  - `canceled_step_status`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandRegisterTargets`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `register_targets_command`
  - `has_step_id`
  - `has_target_count`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandRecordTargetSuccess`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_success_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandRecordTargetTerminalFailure`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_terminal_failure_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandRecordTargetCanceled`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_canceled_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandRecordTargetFailure`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_failure_command`
  - `has_step_id`
  - `has_retry_key`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandRegisterReadyFrame`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `register_ready_frame_command`
  - `has_frame_id`
  - `known_frame`
  - `frame_not_already_ready`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandRegisterReadyFrameAlreadyReady`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `register_ready_frame_command`
  - `has_frame_id`
  - `known_frame`
  - `frame_already_ready`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandPumpNodeScheduler`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `pump_node_scheduler_command`
  - `has_frame_id`
  - `ready_frame_registered`
  - `machine_selected_ready_frame`
  - `node_capacity_available`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandRegisterPendingBodyFrame`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `register_pending_body_frame_command`
  - `has_loop_instance_id`
  - `known_loop`
  - `loop_not_already_pending_body_frame`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandPumpFrameScheduler`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `pump_frame_scheduler_command`
  - `has_loop_instance_id`
  - `pending_body_frame_registered`
  - `machine_selected_pending_body_frame_loop`
  - `frame_capacity_available`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandNodeExecutionReleased`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `node_execution_released_command`
  - `active_node_count_present`
  - `active_node_count_positive`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandFrameTerminated`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `frame_terminated_command`
  - `active_frame_count_present`
  - `active_frame_count_positive`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandFrameTerminatedNoActiveFrame`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `frame_terminated_command`
  - `active_frame_count_present`
  - `active_frame_count_zero`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandTerminalCompleted`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `terminal_completed_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandTerminalFailed`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `terminal_failed_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowRunReducerCommandTerminalCanceled`
- From: `Running`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `terminal_canceled_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowFrameReducerCommandAdmitNextReadyNode`
- From: `Running`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `lifecycle_origin_open`
  - `known_frame`
  - `frame_running`
  - `admit_next_ready_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `running_node_status`
  - `node_tracked`
  - `node_currently_ready`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowFrameReducerCommandCompleteNode`
- From: `Running`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `complete_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `completed_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowFrameReducerCommandRecordNodeOutput`
- From: `Running`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `record_node_output_command`
  - `no_terminal_status`
  - `has_node_id`
  - `node_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowFrameReducerCommandFailNode`
- From: `Running`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `fail_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `failed_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowFrameReducerCommandSkipNode`
- From: `Running`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `skip_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `skipped_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowFrameReducerCommandCancelNode`
- From: `Running`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `cancel_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `canceled_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowFrameReducerCommandSealFrameRunning`
- From: `Running`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `seal_frame_command`
  - `terminal_frame_status`
  - `all_nodes_terminal`
  - `terminal_class_matches_nodes`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeFlowFrameReducerCommandSealFrameStopped`
- From: `Stopped`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `seal_frame_command`
  - `terminal_frame_status`
  - `all_nodes_terminal`
  - `terminal_class_matches_nodes`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowFrameReducerCommandSealFrameCompleted`
- From: `Completed`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `seal_frame_command`
  - `terminal_frame_status`
  - `all_nodes_terminal`
  - `terminal_class_matches_nodes`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeLoopIterationReducerCommandBodyFrameStarted`
- From: `Running`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `lifecycle_origin_open`
  - `known_loop`
  - `loop_running`
  - `body_frame_started_command`
  - `blocked_use_CreateFrameSeed_body_side_effect`
  - `no_body_frame_iteration`
  - `body_frame_already_active`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeLoopIterationReducerCommandBodyFrameCompleted`
- From: `Running`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `body_frame_completed_command`
  - `blocked_use_RecordLoopBodyFrameCompleted`
  - `body_frame_iteration_present`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeLoopIterationReducerCommandBodyFrameFailed`
- From: `Running`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `body_frame_failed_command`
  - `body_frame_iteration_present`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeLoopIterationReducerCommandBodyFrameCanceled`
- From: `Running`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `body_frame_canceled_command`
  - `body_frame_iteration_present`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeLoopIterationReducerCommandUntilFeedback`
- From: `Running`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `blocked_use_RecordLoopUntilConditionFeedback`
  - `no_body_frame_iteration`
  - `until_feedback_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `AuthorizeLoopIterationReducerCommandCancelLoop`
- From: `Running`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `cancel_loop_command`
  - `no_body_frame_iteration`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `StartFlowRunning`
- From: `Running`
- On: `StartFlow`()
- Guards:
  - `lifecycle_origin_open`
  - `coordinator_bound`
- Emits: `EmitFlowRunNotice`
- To: `Running`

### `CreateRunRunning`
- From: `Running`
- On: `CreateRun`()
- Guards:
  - `lifecycle_origin_open`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `StartRunRunning`
- From: `Running`
- On: `StartRun`()
- Guards:
  - `lifecycle_origin_open`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `CompleteFlowRunning`
- From: `Running`
- On: `CompleteFlow`()
- Guards:
  - `active_runs_present`
- Emits: `FlowTerminalized`
- To: `Running`

### `CompleteFlowRunningZero`
- From: `Running`
- On: `CompleteFlow`()
- Guards:
  - `no_active_runs`
- Emits: `NotifyCoordinator`
- To: `Running`

### `FinishRunRunning`
- From: `Running`
- On: `FinishRun`()
- Guards:
  - `active_runs_present`
- Emits: `EmitRunLifecycleNotice`
- To: `Running`

### `FinishRunRunningZero`
- From: `Running`
- On: `FinishRun`()
- Guards:
  - `no_active_runs`
- Emits: `NotifyCoordinator`
- To: `Running`

### `CompleteFlowStopped`
- From: `Stopped`
- On: `CompleteFlow`()
- Guards:
  - `active_runs_present`
- Emits: `FlowTerminalized`
- To: `Stopped`

### `CompleteFlowStoppedZero`
- From: `Stopped`
- On: `CompleteFlow`()
- Guards:
  - `no_active_runs`
- Emits: `NotifyCoordinator`
- To: `Stopped`

### `CompleteFlowCompleted`
- From: `Completed`
- On: `CompleteFlow`()
- Guards:
  - `active_runs_present`
- Emits: `FlowTerminalized`
- To: `Completed`

### `CompleteFlowCompletedZero`
- From: `Completed`
- On: `CompleteFlow`()
- Guards:
  - `no_active_runs`
- Emits: `NotifyCoordinator`
- To: `Completed`

### `CompleteFlowDestroyed`
- From: `Destroyed`
- On: `CompleteFlow`()
- Guards:
  - `active_runs_present`
- Emits: `FlowTerminalized`
- To: `Destroyed`

### `CompleteFlowDestroyedZero`
- From: `Destroyed`
- On: `CompleteFlow`()
- Guards:
  - `no_active_runs`
- Emits: `NotifyCoordinator`
- To: `Destroyed`

### `FinishRunStopped`
- From: `Stopped`
- On: `FinishRun`()
- Guards:
  - `active_runs_present`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `FinishRunStoppedZero`
- From: `Stopped`
- On: `FinishRun`()
- Guards:
  - `no_active_runs`
- Emits: `NotifyCoordinator`
- To: `Stopped`

### `FinishRunCompleted`
- From: `Completed`
- On: `FinishRun`()
- Guards:
  - `active_runs_present`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `FinishRunCompletedZero`
- From: `Completed`
- On: `FinishRun`()
- Guards:
  - `no_active_runs`
- Emits: `NotifyCoordinator`
- To: `Completed`

### `FinishRunDestroyed`
- From: `Destroyed`
- On: `FinishRun`()
- Guards:
  - `active_runs_present`
- Emits: `EmitRunLifecycleNotice`
- To: `Destroyed`

### `FinishRunDestroyedZero`
- From: `Destroyed`
- On: `FinishRun`()
- Guards:
  - `no_active_runs`
- Emits: `NotifyCoordinator`
- To: `Destroyed`

### `ClassifyRetirePendingSpawnDispositionCancelCommittedRunning`
- From: `Running`
- On: `ClassifyRetirePendingSpawnDisposition`(agent_identity)
- Guards:
  - `retire_identity_is_committed`
  - `retire_generation_is_committed`
  - `retire_pending_spawn_is_present`
- Emits: `RetirePendingSpawnCancellationAuthorized`
- To: `Running`

### `ClassifyRetirePendingSpawnDispositionCancelCommittedStopped`
- From: `Stopped`
- On: `ClassifyRetirePendingSpawnDisposition`(agent_identity)
- Guards:
  - `retire_identity_is_committed`
  - `retire_generation_is_committed`
  - `retire_pending_spawn_is_present`
- Emits: `RetirePendingSpawnCancellationAuthorized`
- To: `Stopped`

### `ClassifyRetirePendingSpawnDispositionCommittedWithoutPendingRunning`
- From: `Running`
- On: `ClassifyRetirePendingSpawnDisposition`(agent_identity)
- Guards:
  - `retire_identity_is_committed`
  - `retire_generation_is_committed`
  - `retire_pending_spawn_is_absent`
- Emits: `RetireCommittedIncarnationWithoutPendingSpawnResolved`
- To: `Running`

### `ClassifyRetirePendingSpawnDispositionCommittedWithoutPendingStopped`
- From: `Stopped`
- On: `ClassifyRetirePendingSpawnDisposition`(agent_identity)
- Guards:
  - `retire_identity_is_committed`
  - `retire_generation_is_committed`
  - `retire_pending_spawn_is_absent`
- Emits: `RetireCommittedIncarnationWithoutPendingSpawnResolved`
- To: `Stopped`

### `ClassifyRetirePendingSpawnDispositionPreserveAbsentRunning`
- From: `Running`
- On: `ClassifyRetirePendingSpawnDisposition`(agent_identity)
- Guards:
  - `retire_identity_is_absent`
- Emits: `RetireAbsentPendingSpawnPreservationResolved`
- To: `Running`

### `ClassifyRetirePendingSpawnDispositionPreserveAbsentStopped`
- From: `Stopped`
- On: `ClassifyRetirePendingSpawnDisposition`(agent_identity)
- Guards:
  - `retire_identity_is_absent`
- Emits: `RetireAbsentPendingSpawnPreservationResolved`
- To: `Stopped`

### `RetireRunningReleasing`
- From: `Running`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_absent`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_present`
  - `releasing_matches_current`
  - `session_matches_releasing`
  - `member_not_dormant`
  - `member_not_waking`
  - `member_release_not_closing`
  - `runtime_retire_routable`
- Emits: `AppendLifecycleJournal`, `RequestRuntimeRetire`, `RequestSessionIngressDetachForMobDestroy`, `MemberSessionBindingChanged`, `RequestKickoffQuiesce`
- To: `Running`

### `RetireRunningReleasingArchiveOnly`
- From: `Running`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_absent`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_present`
  - `releasing_matches_current`
  - `session_matches_releasing`
  - `same_session_rotation_absent`
  - `retire_archive_only`
- Emits: `AppendLifecycleJournal`, `RequestSessionIngressDetachForMobDestroy`, `MemberSessionBindingChanged`, `RequestKickoffQuiesce`
- To: `Running`

### `RetireRemoteReleasingRunning`
- From: `Running`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_present`
  - `placed_carrier_binding_active`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_present`
  - `releasing_matches_current`
  - `session_matches_releasing`
- Emits: `AppendLifecycleJournal`, `RequestMemberRelease`, `RequestKickoffQuiesce`
- To: `Running`

### `RetireRemoteConfirmedRevokedRunning`
- From: `Running`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_present`
  - `placed_carrier_binding_confirmed_revoked`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_present`
  - `releasing_matches_current`
  - `session_matches_releasing`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Running`

### `RetireRunningPreservingBinding`
- From: `Running`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_absent`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_absent`
  - `session_binding_matches`
  - `member_not_dormant`
  - `member_not_waking`
  - `member_release_not_closing`
  - `runtime_retire_routable`
- Emits: `AppendLifecycleJournal`, `RequestRuntimeRetire`, `RequestKickoffQuiesce`
- To: `Running`

### `RetireRunningPreservingBindingArchiveOnly`
- From: `Running`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_absent`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_absent`
  - `session_binding_matches`
  - `retire_archive_only`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Running`

### `RetireRunningNoBinding`
- From: `Running`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `no_prior_session_binding`
  - `retirement_session_absent`
  - `releasing_absent`
  - `session_absent`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Running`

### `RetireStoppedReleasing`
- From: `Stopped`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_absent`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_present`
  - `releasing_matches_current`
  - `session_matches_releasing`
  - `member_not_dormant`
  - `member_not_waking`
  - `member_release_not_closing`
  - `runtime_retire_routable`
- Emits: `AppendLifecycleJournal`, `RequestRuntimeRetire`, `RequestSessionIngressDetachForMobDestroy`, `MemberSessionBindingChanged`, `RequestKickoffQuiesce`
- To: `Stopped`

### `RetireStoppedReleasingArchiveOnly`
- From: `Stopped`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_absent`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_present`
  - `releasing_matches_current`
  - `session_matches_releasing`
  - `same_session_rotation_absent`
  - `retire_archive_only`
- Emits: `AppendLifecycleJournal`, `RequestSessionIngressDetachForMobDestroy`, `MemberSessionBindingChanged`, `RequestKickoffQuiesce`
- To: `Stopped`

### `RequestPendingSessionIngressDetachForMobDestroyRunning`
- From: `Running`
- On: `RequestPendingSessionIngressDetachForMobDestroy`(mob_id, agent_runtime_id)
- Guards:
  - `pending_detach_present`
- Emits: `RequestSessionIngressDetachForMobDestroy`
- To: `Running`

### `RequestPendingSessionIngressDetachForMobDestroyStopped`
- From: `Stopped`
- On: `RequestPendingSessionIngressDetachForMobDestroy`(mob_id, agent_runtime_id)
- Guards:
  - `pending_detach_present`
- Emits: `RequestSessionIngressDetachForMobDestroy`
- To: `Stopped`

### `SessionIngressDetachedForMobDestroyRunning`
- From: `Running`
- On: `SessionIngressDetachedForMobDestroy`(mob_id, agent_runtime_id)
- Guards:
  - `pending_detach_present`
- To: `Running`

### `SessionIngressDetachedForMobDestroyStopped`
- From: `Stopped`
- On: `SessionIngressDetachedForMobDestroy`(mob_id, agent_runtime_id)
- Guards:
  - `pending_detach_present`
- To: `Stopped`

### `SessionIngressDetachFailedForMobDestroyRunning`
- From: `Running`
- On: `SessionIngressDetachFailedForMobDestroy`(mob_id, agent_runtime_id, reason)
- Guards:
  - `pending_detach_present`
- To: `Running`

### `SessionIngressDetachFailedForMobDestroyStopped`
- From: `Stopped`
- On: `SessionIngressDetachFailedForMobDestroy`(mob_id, agent_runtime_id, reason)
- Guards:
  - `pending_detach_present`
- To: `Stopped`

### `RetireRemoteReleasingStopped`
- From: `Stopped`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_present`
  - `placed_carrier_binding_active`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_present`
  - `releasing_matches_current`
  - `session_matches_releasing`
- Emits: `AppendLifecycleJournal`, `RequestMemberRelease`, `RequestKickoffQuiesce`
- To: `Stopped`

### `RetireRemoteConfirmedRevokedStopped`
- From: `Stopped`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_present`
  - `placed_carrier_binding_confirmed_revoked`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_present`
  - `releasing_matches_current`
  - `session_matches_releasing`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Stopped`

### `RetireStoppedPreservingBinding`
- From: `Stopped`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_absent`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_absent`
  - `session_binding_matches`
  - `member_not_dormant`
  - `member_not_waking`
  - `member_release_not_closing`
  - `runtime_retire_routable`
- Emits: `AppendLifecycleJournal`, `RequestRuntimeRetire`, `RequestKickoffQuiesce`
- To: `Stopped`

### `RetireStoppedPreservingBindingArchiveOnly`
- From: `Stopped`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `placement_absent`
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `prior_session_binding_present`
  - `releasing_absent`
  - `session_binding_matches`
  - `retire_archive_only`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Stopped`

### `RetireStoppedNoBinding`
- From: `Stopped`
- On: `Retire`(mob_id, agent_runtime_id, agent_identity, generation, releasing, session_id)
- Guards:
  - `active_members_present`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `generation_matches`
  - `no_prior_session_binding`
  - `retirement_session_absent`
  - `releasing_absent`
  - `session_absent`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Stopped`

### `RetireAbsentRunning`
- From: `Running`
- On: `RetireAbsent`(agent_identity)
- Guards:
  - `identity_absent`
- To: `Running`

### `RetireAbsentStopped`
- From: `Stopped`
- On: `RetireAbsent`(agent_identity)
- Guards:
  - `identity_absent`
- To: `Stopped`

### `RetireAbsentCompleted`
- From: `Completed`
- On: `RetireAbsent`(agent_identity)
- Guards:
  - `identity_absent`
- To: `Completed`

### `RetireAbsentDestroyed`
- From: `Destroyed`
- On: `RetireAbsent`(agent_identity)
- Guards:
  - `identity_absent`
- To: `Destroyed`

### `RetireAllRunning`
- From: `Running`
- On: `RetireAll`()
- Guards:
  - `adaptive_lifecycle_drained`
- Emits: `EmitMemberLifecycleNotice`
- To: `Running`

### `RetireAllStopped`
- From: `Stopped`
- On: `RetireAll`()
- Guards:
  - `adaptive_lifecycle_drained`
- Emits: `EmitMemberLifecycleNotice`
- To: `Stopped`

### `RetireAllCompleted`
- From: `Completed`
- On: `RetireAll`()
- Guards:
  - `adaptive_lifecycle_drained`
- Emits: `EmitMemberLifecycleNotice`
- To: `Completed`

### `CompleteSpawnRunning`
- From: `Running`
- On: `CompleteSpawn`(agent_identity)
- Guards:
  - `pending_spawns_present`
  - `pending_identity_present`
- Emits: `EmitMemberLifecycleNotice`
- To: `Running`

### `CompleteSpawnStopped`
- From: `Stopped`
- On: `CompleteSpawn`(agent_identity)
- Guards:
  - `pending_spawns_present`
  - `pending_identity_present`
- Emits: `EmitMemberLifecycleNotice`, `HoldMemberRunStarts`
- To: `Stopped`

### `CompleteSpawnLateArrivalRunning`
- From: `Running`
- On: `CompleteSpawn`(agent_identity)
- Guards:
  - `pending_identity_absent`
- To: `Running`

### `CompleteSpawnLateArrivalStopped`
- From: `Stopped`
- On: `CompleteSpawn`(agent_identity)
- Guards:
  - `pending_identity_absent`
- To: `Stopped`

### `CompleteSpawnLateArrivalCompleted`
- From: `Completed`
- On: `CompleteSpawn`(agent_identity)
- Guards:
  - `pending_identity_absent`
- To: `Completed`

### `CompleteSpawnDestroyed`
- From: `Destroyed`
- On: `CompleteSpawn`(agent_identity)
- To: `Destroyed`

### `CancelPendingSpawnPresentRunning`
- From: `Running`
- On: `CancelPendingSpawn`(agent_identity)
- Guards:
  - `pending_spawns_present`
  - `pending_identity_present`
- To: `Running`

### `CancelPendingSpawnPresentStopped`
- From: `Stopped`
- On: `CancelPendingSpawn`(agent_identity)
- Guards:
  - `pending_spawns_present`
  - `pending_identity_present`
- To: `Stopped`

### `CancelPendingSpawnPresentCompleted`
- From: `Completed`
- On: `CancelPendingSpawn`(agent_identity)
- Guards:
  - `pending_spawns_present`
  - `pending_identity_present`
- To: `Completed`

### `CancelPendingSpawnAbsentRunning`
- From: `Running`
- On: `CancelPendingSpawn`(agent_identity)
- Guards:
  - `pending_identity_absent`
- To: `Running`

### `CancelPendingSpawnAbsentStopped`
- From: `Stopped`
- On: `CancelPendingSpawn`(agent_identity)
- Guards:
  - `pending_identity_absent`
- To: `Stopped`

### `CancelPendingSpawnAbsentCompleted`
- From: `Completed`
- On: `CancelPendingSpawn`(agent_identity)
- Guards:
  - `pending_identity_absent`
- To: `Completed`

### `CancelPendingSpawnDestroyed`
- From: `Destroyed`
- On: `CancelPendingSpawn`(agent_identity)
- To: `Destroyed`

### `DestroyFromAny`
- From: `Running`, `Stopped`, `Completed`
- On: `Destroy`()
- Guards:
  - `explicit_resume_settled`
  - `adaptive_lifecycle_drained`
  - `rotations_abandoned_at_admission`
  - `session_ingress_detaches_closed`
  - `placed_completion_quiesce_started`
  - `placed_completion_destroy_intent`
  - `remote_turn_pending_drained`
  - `remote_turn_committed_drained`
  - `remote_turn_resolved_drained`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
  - `placed_kickoff_pending_drained`
  - `placed_kickoff_resolved_drained`
  - `host_bind_phases_drained`
  - `replacement_host_bind_requests_drained`
  - `bound_hosts_drained`
  - `host_authority_epochs_drained`
  - `host_public_keys_drained`
  - `host_endpoints_drained`
  - `host_live_endpoints_drained`
  - `placed_carrier_cleanup_drained`
  - `pending_placed_spawns_drained`
  - `committed_placed_spawns_drained`
  - `kickoff_waiters_quiesced`
  - `pending_spawns_drained`
- Emits: `RebuildWakeRoutes`
- To: `Destroyed`

### `RespawnRunning`
- From: `Running`
- On: `Respawn`(agent_identity, agent_runtime_id)
- Guards:
  - `lifecycle_origin_open`
  - `runtime_id_present`
  - `identity_matches`
  - `not_an_identity_entry`
  - `coordinator_bound`
- Emits: `ExposePendingSpawn`
- To: `Running`

### `RespawnIdentityEntryRefusedRunning`
- From: `Running`
- On: `Respawn`(agent_identity, agent_runtime_id)
- Guards:
  - `identity_matches`
  - `an_identity_entry`
- Emits: `RespawnRefused`
- To: `Running`

### `RespawnIdentityEntryRefusedStopped`
- From: `Stopped`
- On: `Respawn`(agent_identity, agent_runtime_id)
- Guards:
  - `identity_matches`
  - `an_identity_entry`
- Emits: `RespawnRefused`
- To: `Stopped`

### `RespawnIdentityEntryRefusedCompleted`
- From: `Completed`
- On: `Respawn`(agent_identity, agent_runtime_id)
- Guards:
  - `identity_matches`
  - `an_identity_entry`
- Emits: `RespawnRefused`
- To: `Completed`

### `CancelAllWorkRunning`
- From: `Running`
- On: `CancelAllWork`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `active_members_present`
  - `identity_binding_matches`
  - `current_binding_matches`
  - `fence_token_matches`
- Emits: `FlowTerminalized`
- To: `Running`

### `ResolveCancelAllWorkRejectionStopped`
- From: `Stopped`
- On: `ResolveCancelAllWorkRejection`(agent_identity, agent_runtime_id, fence_token)
- Emits: `CancelAllWorkRejected`
- To: `Stopped`

### `ResolveCancelAllWorkRejectionCompleted`
- From: `Completed`
- On: `ResolveCancelAllWorkRejection`(agent_identity, agent_runtime_id, fence_token)
- Emits: `CancelAllWorkRejected`
- To: `Completed`

### `ResolveCancelAllWorkRejectionDestroyed`
- From: `Destroyed`
- On: `ResolveCancelAllWorkRejection`(agent_identity, agent_runtime_id, fence_token)
- Emits: `CancelAllWorkRejected`
- To: `Destroyed`

### `ResolveCancelAllWorkRejectionMemberNotFound`
- From: `Running`
- On: `ResolveCancelAllWorkRejection`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_absent`
- Emits: `CancelAllWorkRejected`
- To: `Running`

### `ResolveCancelAllWorkRejectionCurrentRuntimeNotLive`
- From: `Running`
- On: `ResolveCancelAllWorkRejection`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_present`
  - `current_runtime_not_live`
- Emits: `CancelAllWorkRejected`
- To: `Running`

### `ResolveCancelAllWorkRejectionStaleFenceToken`
- From: `Running`
- On: `ResolveCancelAllWorkRejection`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_present`
  - `current_runtime_live`
  - `runtime_or_fence_stale`
- Emits: `CancelAllWorkRejected`
- To: `Running`

### `RecordCoordinationWorkIntent`
- From: `Running`
- On: `RecordCoordinationWorkIntent`(intent_id, requested_status, owner_present, summary_present, metadata_public, draft_mob_id, authority_mob_id, resource_tokens, expires_at_ms)
- Guards:
  - `lifecycle_origin_open`
  - `intent_is_new`
  - `summary_present`
  - `metadata_public`
  - `owning_mob_ref_matches`
  - `resources_non_empty`
  - `owner_present`
- Emits: `WorkIntentRecorded`
- To: `Running`

### `RecordCoordinationResourceClaim`
- From: `Running`
- On: `RecordCoordinationResourceClaim`(claim_id, requested_kind, requested_status, owner_present, metadata_public, draft_mob_id, authority_mob_id, resource_tokens, expires_at_ms)
- Guards:
  - `lifecycle_origin_open`
  - `claim_is_new`
  - `metadata_public`
  - `owning_mob_ref_matches`
  - `resources_non_empty`
  - `owner_present`
- Emits: `ResourceClaimRecorded`
- To: `Running`

### `UpdateCoordinationWorkIntentPlanned`
- From: `Running`
- On: `UpdateCoordinationWorkIntentStatus`(intent_id, expected_revision, requested_status, now_ms)
- Guards:
  - `lifecycle_origin_open`
  - `intent_present`
  - `revision_cas`
  - `target_is_planned`
  - `not_expired`
- Emits: `WorkIntentStatusChanged`
- To: `Running`

### `UpdateCoordinationWorkIntentActive`
- From: `Running`
- On: `UpdateCoordinationWorkIntentStatus`(intent_id, expected_revision, requested_status, now_ms)
- Guards:
  - `lifecycle_origin_open`
  - `intent_present`
  - `revision_cas`
  - `target_is_active`
  - `not_expired`
- Emits: `WorkIntentStatusChanged`
- To: `Running`

### `UpdateCoordinationWorkIntentBlocked`
- From: `Running`
- On: `UpdateCoordinationWorkIntentStatus`(intent_id, expected_revision, requested_status, now_ms)
- Guards:
  - `lifecycle_origin_open`
  - `intent_present`
  - `revision_cas`
  - `target_is_blocked`
  - `not_expired`
- Emits: `WorkIntentStatusChanged`
- To: `Running`

### `UpdateCoordinationWorkIntentCompleted`
- From: `Running`
- On: `UpdateCoordinationWorkIntentStatus`(intent_id, expected_revision, requested_status, now_ms)
- Guards:
  - `intent_present`
  - `revision_cas`
  - `target_is_completed`
- Emits: `WorkIntentStatusChanged`
- To: `Running`

### `UpdateCoordinationWorkIntentCancelled`
- From: `Running`
- On: `UpdateCoordinationWorkIntentStatus`(intent_id, expected_revision, requested_status, now_ms)
- Guards:
  - `intent_present`
  - `revision_cas`
  - `target_is_cancelled`
- Emits: `WorkIntentStatusChanged`
- To: `Running`

### `UpdateCoordinationResourceClaimActive`
- From: `Running`
- On: `UpdateCoordinationResourceClaimStatus`(claim_id, expected_revision, requested_status, now_ms)
- Guards:
  - `lifecycle_origin_open`
  - `claim_present`
  - `revision_cas`
  - `target_is_active`
  - `not_expired`
- Emits: `ResourceClaimStatusChanged`
- To: `Running`

### `UpdateCoordinationResourceClaimReleased`
- From: `Running`
- On: `UpdateCoordinationResourceClaimStatus`(claim_id, expected_revision, requested_status, now_ms)
- Guards:
  - `claim_present`
  - `revision_cas`
  - `target_is_released`
- Emits: `ResourceClaimStatusChanged`
- To: `Running`

### `UpdateCoordinationResourceClaimExpired`
- From: `Running`
- On: `UpdateCoordinationResourceClaimStatus`(claim_id, expected_revision, requested_status, now_ms)
- Guards:
  - `claim_present`
  - `revision_cas`
  - `target_is_expired`
- Emits: `ResourceClaimStatusChanged`
- To: `Running`

### `UpdateCoordinationResourceClaimCancelled`
- From: `Running`
- On: `UpdateCoordinationResourceClaimStatus`(claim_id, expected_revision, requested_status, now_ms)
- Guards:
  - `claim_present`
  - `revision_cas`
  - `target_is_cancelled`
- Emits: `ResourceClaimStatusChanged`
- To: `Running`

### `ObserveCoordinationResourceClaimOverlap`
- From: `Running`
- On: `ObserveCoordinationResourceClaimOverlap`(claim_id, now_ms, candidate_overlap_ids)
- Guards:
  - `claim_present`
  - `candidates_are_valid_overlaps`
  - `no_omitted_overlap`
- Emits: `ResourceClaimOverlapObserved`
- To: `Running`

### `BeginExplicitResumeStopped`
- From: `Stopped`
- On: `BeginExplicitResume`(attempt)
- Guards:
  - `no_resume_attempt`
  - `stop_intent`
- To: `Stopped`

### `CancelExplicitResumeStopped`
- From: `Stopped`
- On: `CancelExplicitResume`(attempt)
- Guards:
  - `exact_resume_attempt`
- To: `Stopped`

### `CancelExplicitResumeRunning`
- From: `Running`
- On: `CancelExplicitResume`(attempt)
- Guards:
  - `exact_resume_attempt`
- To: `Running`

### `SettleExplicitResumePreparationStopped`
- From: `Stopped`
- On: `SettleExplicitResumePreparation`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `preparation_pending`
- To: `Stopped`

### `AuthorizeExplicitResumeMemberRunning`
- From: `Running`
- On: `AuthorizeExplicitResumeMember`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `preparation_settled`
  - `readiness_not_started`
  - `member_work_not_pending`
  - `host_preparation_settled`
  - `current_definition`
  - `current_runtime`
  - `current_fence`
  - `current_session`
  - `member_dormant`
  - `composition_authoritative`
  - `operation_owner_not_ended`
- To: `Running`

### `ClassifyExplicitResumeMemberLiveRevivable`
- From: `Running`
- On: `ClassifyExplicitResumeMemberLive`(attempt, agent_identity, binding, observation, reason)
- Guards:
  - `exact_resume_attempt`
  - `member_work_pending`
  - `resume_not_cancelled`
  - `lifecycle_origin_open`
  - `current_definition`
  - `current_runtime`
  - `current_fence`
  - `current_session`
  - `member_waking`
  - `durable_snapshot_present`
- Emits: `MemberLiveMaterializationClassified`
- To: `Running`

### `ClassifyExplicitResumeMemberLiveMissing`
- From: `Running`
- On: `ClassifyExplicitResumeMemberLive`(attempt, agent_identity, binding, observation, reason)
- Guards:
  - `exact_resume_attempt`
  - `member_work_pending`
  - `resume_not_cancelled`
  - `current_definition`
  - `current_runtime`
  - `current_fence`
  - `current_session`
  - `member_waking`
  - `durable_snapshot_missing`
- Emits: `MemberLiveMaterializationClassified`
- To: `Running`

### `ClassifyExplicitResumeMemberOutcomeCurrent`
- From: `Running`
- On: `ClassifyExplicitResumeMemberOutcome`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `member_work_pending`
  - `resume_not_cancelled`
  - `current_definition`
  - `current_runtime`
  - `current_fence`
  - `current_session`
- Emits: `ExplicitResumeMemberOutcomeClassified`
- To: `Running`

### `ClassifyExplicitResumeMemberOutcomeRollback`
- From: `Running`
- On: `ClassifyExplicitResumeMemberOutcome`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `member_work_pending`
  - `cancelled_or_replaced`
- Emits: `ExplicitResumeMemberOutcomeClassified`
- To: `Running`

### `SettleExplicitResumeMemberRunning`
- From: `Running`
- On: `SettleExplicitResumeMember`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `member_work_pending`
  - `current_runtime`
  - `current_fence`
  - `current_session`
  - `attempt_closed`
- To: `Running`

### `SettleExplicitResumeMemberReplacedRunning`
- From: `Running`
- On: `SettleExplicitResumeMember`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `member_work_pending`
  - `member_replaced`
  - `attempt_closed_or_incarnation_replaced`
- To: `Running`

### `BeginExplicitResumeReadinessStopped`
- From: `Stopped`
- On: `BeginExplicitResumeReadiness`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `preparation_settled`
  - `member_work_settled`
  - `readiness_not_pending`
  - `readiness_not_settled`
- To: `Stopped`

### `BeginExplicitResumeReadinessRunning`
- From: `Running`
- On: `BeginExplicitResumeReadiness`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `preparation_settled`
  - `member_work_settled`
  - `readiness_not_pending`
  - `readiness_not_settled`
- To: `Running`

### `SettleExplicitResumeReadinessStopped`
- From: `Stopped`
- On: `SettleExplicitResumeReadiness`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `readiness_pending`
- To: `Stopped`

### `SettleExplicitResumeReadinessRunning`
- From: `Running`
- On: `SettleExplicitResumeReadiness`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `readiness_pending`
- To: `Running`

### `BeginExplicitResumeTopologyRunning`
- From: `Running`
- On: `BeginExplicitResumeTopology`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `member_work_settled`
  - `readiness_settled`
  - `readiness_not_pending`
  - `topology_not_pending`
  - `topology_not_settled`
- To: `Running`

### `SettleExplicitResumeTopologyRunning`
- From: `Running`
- On: `SettleExplicitResumeTopology`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `topology_pending`
- To: `Running`

### `BeginExplicitResumeCleanupStopped`
- From: `Stopped`
- On: `BeginExplicitResumeCleanup`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `resume_cancelled`
  - `cleanup_not_pending`
- To: `Stopped`

### `BeginExplicitResumeCleanupRunning`
- From: `Running`
- On: `BeginExplicitResumeCleanup`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `resume_cancelled`
  - `cleanup_not_pending`
- To: `Running`

### `SettleExplicitResumeCleanupStopped`
- From: `Stopped`
- On: `SettleExplicitResumeCleanup`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `cleanup_pending`
- To: `Stopped`

### `SettleExplicitResumeCleanupRunning`
- From: `Running`
- On: `SettleExplicitResumeCleanup`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `cleanup_pending`
- To: `Running`

### `FinishExplicitResumeRunning`
- From: `Running`
- On: `FinishExplicitResume`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `preparation_settled`
  - `member_work_settled`
  - `readiness_not_pending`
  - `topology_not_pending`
  - `cleanup_not_pending`
  - `completion_or_cancellation_settled`
- Emits: `ExplicitResumeFinished`
- To: `Running`

### `FinishExplicitResumeCancelledStopped`
- From: `Stopped`
- On: `FinishExplicitResume`(attempt)
- Guards:
  - `exact_resume_attempt`
  - `resume_cancelled`
  - `preparation_settled`
  - `member_work_settled`
  - `readiness_not_pending`
  - `topology_not_pending`
  - `cleanup_not_pending`
- Emits: `ExplicitResumeFinished`
- To: `Stopped`

### `AdmitDestroyCleanupStopped`
- From: `Stopped`
- On: `AdmitDestroyCleanup`()
- Guards:
  - `adaptive_lifecycle_drained`
  - `placed_completion_quiesce_started`
  - `placed_completion_destroy_intent`
- Emits: `AppendLifecycleJournal`, `RequestPendingSpawnQuiesceForDestroy`, `RotationSessionsAbandoned`
- To: `Stopped`

### `AdmitDestroyCleanupCompleted`
- From: `Completed`
- On: `AdmitDestroyCleanup`()
- Guards:
  - `adaptive_lifecycle_drained`
  - `placed_completion_quiesce_started`
  - `placed_completion_destroy_intent`
- Emits: `AppendLifecycleJournal`, `RequestPendingSpawnQuiesceForDestroy`, `RotationSessionsAbandoned`
- To: `Completed`

### `AuthorizeFlowFrameReducerCommandAdmitNextReadyNodeStopped`
- From: `Stopped`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `lifecycle_origin_open`
  - `known_frame`
  - `frame_running`
  - `admit_next_ready_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `running_node_status`
  - `node_tracked`
  - `node_currently_ready`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowFrameReducerCommandAdmitNextReadyNodeCompleted`
- From: `Completed`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `lifecycle_origin_open`
  - `known_frame`
  - `frame_running`
  - `admit_next_ready_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `running_node_status`
  - `node_tracked`
  - `node_currently_ready`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowFrameReducerCommandCancelNodeStopped`
- From: `Stopped`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `cancel_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `canceled_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowFrameReducerCommandCancelNodeCompleted`
- From: `Completed`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `cancel_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `canceled_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowFrameReducerCommandCompleteNodeStopped`
- From: `Stopped`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `complete_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `completed_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowFrameReducerCommandCompleteNodeCompleted`
- From: `Completed`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `complete_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `completed_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowFrameReducerCommandFailNodeStopped`
- From: `Stopped`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `fail_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `failed_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowFrameReducerCommandFailNodeCompleted`
- From: `Completed`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `fail_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `failed_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowFrameReducerCommandRecordNodeOutputStopped`
- From: `Stopped`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `record_node_output_command`
  - `no_terminal_status`
  - `has_node_id`
  - `node_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowFrameReducerCommandRecordNodeOutputCompleted`
- From: `Completed`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `record_node_output_command`
  - `no_terminal_status`
  - `has_node_id`
  - `node_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowFrameReducerCommandSkipNodeStopped`
- From: `Stopped`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `skip_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `skipped_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowFrameReducerCommandSkipNodeCompleted`
- From: `Completed`
- On: `AuthorizeFlowFrameReducerCommand`(frame_id, command, node_id, node_status, terminal_status)
- Guards:
  - `known_frame`
  - `frame_running`
  - `skip_node_command`
  - `no_terminal_status`
  - `has_node_id`
  - `skipped_node_status`
  - `node_tracked`
  - `node_currently_running`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandCancelStepStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `cancel_step_command`
  - `has_step_id`
  - `step_tracked`
  - `canceled_step_status`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandCancelStepCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `cancel_step_command`
  - `has_step_id`
  - `step_tracked`
  - `canceled_step_status`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandCompleteStepStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `complete_step_command`
  - `has_step_id`
  - `completed_step_status`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandCompleteStepCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `complete_step_command`
  - `has_step_id`
  - `completed_step_status`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandConditionPassedStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `condition_passed_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandConditionPassedCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `condition_passed_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandConditionRejectedStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `condition_rejected_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandConditionRejectedCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `condition_rejected_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandDispatchStepStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `dispatch_step_command`
  - `has_step_id`
  - `step_tracked`
  - `dispatched_step_status`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandDispatchStepCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `dispatch_step_command`
  - `has_step_id`
  - `step_tracked`
  - `dispatched_step_status`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandFailStepStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `fail_step_command`
  - `has_step_id`
  - `failed_step_status`
  - `step_tracked`
  - `supervisor_escalation_not_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandFailStepCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `fail_step_command`
  - `has_step_id`
  - `failed_step_status`
  - `step_tracked`
  - `supervisor_escalation_not_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandFailStepEscalatingStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `fail_step_command`
  - `has_step_id`
  - `failed_step_status`
  - `step_tracked`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`, `EscalateSupervisor`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandFailStepEscalatingCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `fail_step_command`
  - `has_step_id`
  - `failed_step_status`
  - `step_tracked`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`, `EscalateSupervisor`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandFailStepEscalationSuppressedByLifecycleStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_closed`
  - `known_run`
  - `run_running`
  - `fail_step_command`
  - `has_step_id`
  - `failed_step_status`
  - `step_tracked`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandFailStepEscalationSuppressedByLifecycleCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_closed`
  - `known_run`
  - `run_running`
  - `fail_step_command`
  - `has_step_id`
  - `failed_step_status`
  - `step_tracked`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandFrameTerminatedStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `frame_terminated_command`
  - `active_frame_count_present`
  - `active_frame_count_positive`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandFrameTerminatedCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `frame_terminated_command`
  - `active_frame_count_present`
  - `active_frame_count_positive`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandFrameTerminatedNoActiveFrameStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `frame_terminated_command`
  - `active_frame_count_present`
  - `active_frame_count_zero`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandFrameTerminatedNoActiveFrameCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `frame_terminated_command`
  - `active_frame_count_present`
  - `active_frame_count_zero`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandNodeExecutionReleasedStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `node_execution_released_command`
  - `active_node_count_present`
  - `active_node_count_positive`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandNodeExecutionReleasedCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `node_execution_released_command`
  - `active_node_count_present`
  - `active_node_count_positive`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatusStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_completed_or_skipped`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatusCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_completed_or_skipped`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatusFailedStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_failed`
  - `supervisor_escalation_not_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatusFailedCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_failed`
  - `supervisor_escalation_not_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatusFailedEscalatingStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_failed`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`, `EscalateSupervisor`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatusFailedEscalatingCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_failed`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`, `EscalateSupervisor`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatusFailedEscalationSuppressedByLifecycleStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_closed`
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_failed`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandProjectFrameStepStatusFailedEscalationSuppressedByLifecycleCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_closed`
  - `known_run`
  - `run_running`
  - `project_frame_step_status_command`
  - `has_step_id`
  - `has_frame_id`
  - `has_node_id`
  - `step_tracked`
  - `frame_belongs_to_run`
  - `frame_node_tracked`
  - `frame_node_maps_to_step`
  - `run_step_not_already_terminal_projected`
  - `frame_node_failed`
  - `supervisor_escalation_due`
- Emits: `EmitRunLifecycleNotice`, `AppendFailureLedger`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandPumpFrameSchedulerStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `pump_frame_scheduler_command`
  - `has_loop_instance_id`
  - `pending_body_frame_registered`
  - `machine_selected_pending_body_frame_loop`
  - `frame_capacity_available`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandPumpFrameSchedulerCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `pump_frame_scheduler_command`
  - `has_loop_instance_id`
  - `pending_body_frame_registered`
  - `machine_selected_pending_body_frame_loop`
  - `frame_capacity_available`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandPumpNodeSchedulerStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `pump_node_scheduler_command`
  - `has_frame_id`
  - `ready_frame_registered`
  - `machine_selected_ready_frame`
  - `node_capacity_available`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandPumpNodeSchedulerCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `pump_node_scheduler_command`
  - `has_frame_id`
  - `ready_frame_registered`
  - `machine_selected_ready_frame`
  - `node_capacity_available`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandRecordStepOutputStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_step_output_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandRecordStepOutputCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_step_output_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandRecordTargetCanceledStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_canceled_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandRecordTargetCanceledCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_canceled_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandRecordTargetFailureStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_failure_command`
  - `has_step_id`
  - `has_retry_key`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandRecordTargetFailureCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_failure_command`
  - `has_step_id`
  - `has_retry_key`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandRecordTargetSuccessStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_success_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandRecordTargetSuccessCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_success_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandRecordTargetTerminalFailureStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_terminal_failure_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandRecordTargetTerminalFailureCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `record_target_terminal_failure_command`
  - `has_step_id`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandRegisterPendingBodyFrameStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `register_pending_body_frame_command`
  - `has_loop_instance_id`
  - `known_loop`
  - `loop_not_already_pending_body_frame`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandRegisterPendingBodyFrameCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `register_pending_body_frame_command`
  - `has_loop_instance_id`
  - `known_loop`
  - `loop_not_already_pending_body_frame`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandRegisterReadyFrameStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `register_ready_frame_command`
  - `has_frame_id`
  - `known_frame`
  - `frame_not_already_ready`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandRegisterReadyFrameCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `register_ready_frame_command`
  - `has_frame_id`
  - `known_frame`
  - `frame_not_already_ready`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandRegisterReadyFrameAlreadyReadyStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `register_ready_frame_command`
  - `has_frame_id`
  - `known_frame`
  - `frame_already_ready`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandRegisterReadyFrameAlreadyReadyCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `register_ready_frame_command`
  - `has_frame_id`
  - `known_frame`
  - `frame_already_ready`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandRegisterTargetsStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `register_targets_command`
  - `has_step_id`
  - `has_target_count`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandRegisterTargetsCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `run_running`
  - `register_targets_command`
  - `has_step_id`
  - `has_target_count`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandSkipStepStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `skip_step_command`
  - `has_step_id`
  - `skipped_step_status`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandSkipStepCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `skip_step_command`
  - `has_step_id`
  - `skipped_step_status`
  - `step_tracked`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandStartRunStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `start_run_command`
  - `run_pending`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandStartRunCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `lifecycle_origin_open`
  - `known_run`
  - `start_run_command`
  - `run_pending`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandTerminalCanceledStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `terminal_canceled_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandTerminalCanceledCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `terminal_canceled_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandTerminalCompletedStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `terminal_completed_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandTerminalCompletedCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `terminal_completed_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeFlowRunReducerCommandTerminalFailedStopped`
- From: `Stopped`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `terminal_failed_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeFlowRunReducerCommandTerminalFailedCompleted`
- From: `Completed`
- On: `AuthorizeFlowRunReducerCommand`(run_id, command, step_id, step_status, target_count, frame_id, node_id, loop_instance_id, retry_key)
- Guards:
  - `known_run`
  - `run_running`
  - `terminal_failed_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeLoopIterationReducerCommandBodyFrameCanceledStopped`
- From: `Stopped`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `body_frame_canceled_command`
  - `body_frame_iteration_present`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeLoopIterationReducerCommandBodyFrameCanceledCompleted`
- From: `Completed`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `body_frame_canceled_command`
  - `body_frame_iteration_present`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeLoopIterationReducerCommandBodyFrameCompletedStopped`
- From: `Stopped`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `body_frame_completed_command`
  - `blocked_use_RecordLoopBodyFrameCompleted`
  - `body_frame_iteration_present`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeLoopIterationReducerCommandBodyFrameCompletedCompleted`
- From: `Completed`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `body_frame_completed_command`
  - `blocked_use_RecordLoopBodyFrameCompleted`
  - `body_frame_iteration_present`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeLoopIterationReducerCommandBodyFrameFailedStopped`
- From: `Stopped`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `body_frame_failed_command`
  - `body_frame_iteration_present`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeLoopIterationReducerCommandBodyFrameFailedCompleted`
- From: `Completed`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `body_frame_failed_command`
  - `body_frame_iteration_present`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeLoopIterationReducerCommandBodyFrameStartedStopped`
- From: `Stopped`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `lifecycle_origin_open`
  - `known_loop`
  - `loop_running`
  - `body_frame_started_command`
  - `blocked_use_CreateFrameSeed_body_side_effect`
  - `no_body_frame_iteration`
  - `body_frame_already_active`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeLoopIterationReducerCommandBodyFrameStartedCompleted`
- From: `Completed`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `lifecycle_origin_open`
  - `known_loop`
  - `loop_running`
  - `body_frame_started_command`
  - `blocked_use_CreateFrameSeed_body_side_effect`
  - `no_body_frame_iteration`
  - `body_frame_already_active`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeLoopIterationReducerCommandCancelLoopStopped`
- From: `Stopped`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `cancel_loop_command`
  - `no_body_frame_iteration`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeLoopIterationReducerCommandCancelLoopCompleted`
- From: `Completed`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `cancel_loop_command`
  - `no_body_frame_iteration`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `AuthorizeLoopIterationReducerCommandUntilFeedbackStopped`
- From: `Stopped`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `blocked_use_RecordLoopUntilConditionFeedback`
  - `no_body_frame_iteration`
  - `until_feedback_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `AuthorizeLoopIterationReducerCommandUntilFeedbackCompleted`
- From: `Completed`
- On: `AuthorizeLoopIterationReducerCommand`(loop_instance_id, command, body_frame_id, body_frame_iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `blocked_use_RecordLoopUntilConditionFeedback`
  - `no_body_frame_iteration`
  - `until_feedback_command`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `RecordLoopBodyFrameCompletedStopped`
- From: `Stopped`
- On: `RecordLoopBodyFrameCompleted`(loop_instance_id, iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `RecordLoopBodyFrameCompletedCompleted`
- From: `Completed`
- On: `RecordLoopBodyFrameCompleted`(loop_instance_id, iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `body_frame_active`
  - `iteration_matches_current`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `RecordLoopUntilConditionFailedExhaustedStopped`
- From: `Stopped`
- On: `RecordLoopUntilConditionFailed`(loop_instance_id, iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `iteration_matches_last_completed`
  - `iterations_exhausted`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `RecordLoopUntilConditionFailedExhaustedCompleted`
- From: `Completed`
- On: `RecordLoopUntilConditionFailed`(loop_instance_id, iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `iteration_matches_last_completed`
  - `iterations_exhausted`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `RecordLoopUntilConditionFailedStopped`
- From: `Stopped`
- On: `RecordLoopUntilConditionFailed`(loop_instance_id, iteration)
- Guards:
  - `lifecycle_origin_open`
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `iteration_matches_last_completed`
  - `iterations_remaining`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `RecordLoopUntilConditionFailedCompleted`
- From: `Completed`
- On: `RecordLoopUntilConditionFailed`(loop_instance_id, iteration)
- Guards:
  - `lifecycle_origin_open`
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `iteration_matches_last_completed`
  - `iterations_remaining`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `RecordLoopUntilConditionMetStopped`
- From: `Stopped`
- On: `RecordLoopUntilConditionMet`(loop_instance_id, iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `iteration_matches_last_completed`
- Emits: `EmitRunLifecycleNotice`
- To: `Stopped`

### `RecordLoopUntilConditionMetCompleted`
- From: `Completed`
- On: `RecordLoopUntilConditionMet`(loop_instance_id, iteration)
- Guards:
  - `known_loop`
  - `loop_running`
  - `awaiting_until_evaluation`
  - `iteration_matches_last_completed`
- Emits: `EmitRunLifecycleNotice`
- To: `Completed`

### `RecoverIdentityGenerationHighwaterRunning`
- From: `Running`
- On: `RecoverIdentityGenerationHighwater`(agent_identity, generation)
- Guards:
  - `highwater_recovery_open`
  - `highwater_not_lowered`
- To: `Running`

### `RecoverIdentityGenerationHighwaterStopped`
- From: `Stopped`
- On: `RecoverIdentityGenerationHighwater`(agent_identity, generation)
- Guards:
  - `highwater_recovery_open`
  - `highwater_not_lowered`
- To: `Stopped`

### `RecoverIdentityGenerationHighwaterCompleted`
- From: `Completed`
- On: `RecoverIdentityGenerationHighwater`(agent_identity, generation)
- Guards:
  - `highwater_recovery_open`
  - `highwater_not_lowered`
- To: `Completed`

### `RecoverIdentityGenerationHighwaterDestroyed`
- From: `Destroyed`
- On: `RecoverIdentityGenerationHighwater`(agent_identity, generation)
- Guards:
  - `highwater_recovery_open`
  - `highwater_not_lowered`
- To: `Destroyed`

### `SealIdentityGenerationHighwaterRunning`
- From: `Running`
- On: `SealIdentityGenerationHighwater`()
- Guards:
  - `highwater_recovery_open`
- To: `Running`

### `SealIdentityGenerationHighwaterStopped`
- From: `Stopped`
- On: `SealIdentityGenerationHighwater`()
- Guards:
  - `highwater_recovery_open`
- To: `Stopped`

### `SealIdentityGenerationHighwaterCompleted`
- From: `Completed`
- On: `SealIdentityGenerationHighwater`()
- Guards:
  - `highwater_recovery_open`
- To: `Completed`

### `SealIdentityGenerationHighwaterDestroyed`
- From: `Destroyed`
- On: `SealIdentityGenerationHighwater`()
- Guards:
  - `highwater_recovery_open`
- To: `Destroyed`

### `RetireAtScopeCurrentRunning`
- From: `Running`
- On: `RetireAtScope`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `identity_mapped`
  - `scope_runtime_current`
  - `scope_fence_current`
  - `scope_session_current`
- Emits: `RetireAtScopeResolved`
- To: `Running`

### `RetireAtScopeCurrentStopped`
- From: `Stopped`
- On: `RetireAtScope`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `identity_mapped`
  - `scope_runtime_current`
  - `scope_fence_current`
  - `scope_session_current`
- Emits: `RetireAtScopeResolved`
- To: `Stopped`

### `RetireAtScopeNoCurrentIncarnationRunning`
- From: `Running`
- On: `RetireAtScope`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `identity_unmapped`
- Emits: `RetireAtScopeResolved`
- To: `Running`

### `RetireAtScopeNoCurrentIncarnationStopped`
- From: `Stopped`
- On: `RetireAtScope`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `identity_unmapped`
- Emits: `RetireAtScopeResolved`
- To: `Stopped`

### `RetireAtScopeStaleFenceTokenRunning`
- From: `Running`
- On: `RetireAtScope`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `identity_mapped`
  - `scope_incarnation_stale`
- Emits: `RetireAtScopeResolved`
- To: `Running`

### `RetireAtScopeStaleFenceTokenStopped`
- From: `Stopped`
- On: `RetireAtScope`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `identity_mapped`
  - `scope_incarnation_stale`
- Emits: `RetireAtScopeResolved`
- To: `Stopped`

### `RetireAtScopeStaleSessionBindingRunning`
- From: `Running`
- On: `RetireAtScope`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `identity_mapped`
  - `scope_runtime_current`
  - `scope_fence_current`
  - `scope_session_not_bound`
  - `scope_session_not_releasing`
- Emits: `RetireAtScopeResolved`
- To: `Running`

### `RetireAtScopeStaleSessionBindingStopped`
- From: `Stopped`
- On: `RetireAtScope`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `identity_mapped`
  - `scope_runtime_current`
  - `scope_fence_current`
  - `scope_session_not_bound`
  - `scope_session_not_releasing`
- Emits: `RetireAtScopeResolved`
- To: `Stopped`

### `RetireAtScopeMobNotRunningCompleted`
- From: `Completed`
- On: `RetireAtScope`(agent_identity, agent_runtime_id, fence_token, session_id)
- Emits: `RetireAtScopeResolved`
- To: `Completed`

### `RetireAtScopeMobNotRunningDestroyed`
- From: `Destroyed`
- On: `RetireAtScope`(agent_identity, agent_runtime_id, fence_token, session_id)
- Emits: `RetireAtScopeResolved`
- To: `Destroyed`

### `ResolveMemberRevivalHostRefusedRunning`
- From: `Running`
- On: `ResolveMemberRevivalHostRefused`(agent_identity, refusal_code, reason, attempt)
- Guards:
  - `attempt_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `RecoverMemberRestoreHostRefusedRunning`
- From: `Running`
- On: `RecoverMemberRestoreHostRefused`(agent_identity, refusal_code, reason)
- To: `Running`

### `ResolveAutonomousShutdownMemberActionKeepForResumeRunning`
- From: `Running`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `not_local_terminal_retry_anchor`
  - `not_peer_only_terminal_retry_anchor`
  - `not_placed_terminal_retry_anchor`
  - `kept_for_resume`
  - `member_not_retiring`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Running`

### `ResolveAutonomousShutdownMemberActionKeepForResumeStopped`
- From: `Stopped`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `not_local_terminal_retry_anchor`
  - `not_peer_only_terminal_retry_anchor`
  - `not_placed_terminal_retry_anchor`
  - `kept_for_resume`
  - `member_not_retiring`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Stopped`

### `ResolveAutonomousShutdownMemberActionKeepForResumeCompleted`
- From: `Completed`
- On: `ResolveAutonomousShutdownMemberAction`(agent_identity, agent_runtime_id, fence_token, generation, session_id, session_has_live_actor, session_projection_visible, runtime_residue_present, archive_authority_known, placed_release_confirmed, keeps_durable_run)
- Guards:
  - `exact_runtime`
  - `exact_generation`
  - `exact_fence`
  - `autonomous_member`
  - `not_local_terminal_retry_anchor`
  - `not_peer_only_terminal_retry_anchor`
  - `not_placed_terminal_retry_anchor`
  - `kept_for_resume`
  - `member_not_retiring`
- Emits: `AutonomousShutdownMemberActionResolved`
- To: `Completed`

### `ObserveRuntimeDestroyedStopped`
- From: `Stopped`
- On: `ObserveRuntimeDestroyed`(agent_runtime_id, fence_token)
- Guards:
  - `current_binding_matches`
  - `fence_token_matches`
  - `session_ingress_detach_closed`
- Emits: `EmitMemberLifecycleNotice`
- To: `Stopped`

### `ObserveRuntimeDestroyedCompleted`
- From: `Completed`
- On: `ObserveRuntimeDestroyed`(agent_runtime_id, fence_token)
- Guards:
  - `current_binding_matches`
  - `fence_token_matches`
  - `session_ingress_detach_closed`
- Emits: `EmitMemberLifecycleNotice`
- To: `Completed`

### `AdmitDestroyMemberRetireRuntimeEndedRunning`
- From: `Running`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `runtime_not_live`
  - `fence_token_matches_history`
  - `generation_matches`
  - `member_not_retiring`
  - `session_ingress_detach_absent`
  - `retirement_session_absent`
  - `retire_refusal_absent`
  - `session_present`
  - `session_binding_matches`
- Emits: `AppendLifecycleJournal`, `RequestSessionIngressDetachForMobDestroy`, `RequestKickoffQuiesce`
- To: `Running`

### `AdmitDestroyMemberRetireRuntimeEndedStopped`
- From: `Stopped`
- On: `AdmitDestroyMemberRetire`(mob_id, agent_identity, agent_runtime_id, fence_token, generation, session_id)
- Guards:
  - `destroy_admitted`
  - `placement_absent`
  - `identity_binding_matches`
  - `runtime_not_live`
  - `fence_token_matches_history`
  - `generation_matches`
  - `member_not_retiring`
  - `session_ingress_detach_absent`
  - `retirement_session_absent`
  - `retire_refusal_absent`
  - `session_present`
  - `session_binding_matches`
- Emits: `AppendLifecycleJournal`, `RequestSessionIngressDetachForMobDestroy`, `RequestKickoffQuiesce`
- To: `Stopped`

### `SeedMemberResidencyRunning`
- From: `Running`
- On: `SeedMemberResidency`(policy, composition_authority, host_pending)
- Guards:
  - `boot_plan_not_sealed`
  - `no_open_wake_attempt`
- To: `Running`

### `SeedMemberResidencyStopped`
- From: `Stopped`
- On: `SeedMemberResidency`(policy, composition_authority, host_pending)
- Guards:
  - `boot_plan_not_sealed`
  - `no_open_wake_attempt`
- To: `Stopped`

### `SeedMemberResidencyCompleted`
- From: `Completed`
- On: `SeedMemberResidency`(policy, composition_authority, host_pending)
- Guards:
  - `boot_plan_not_sealed`
  - `no_open_wake_attempt`
- To: `Completed`

### `WakeMemberAuthorizedRunning`
- From: `Running`
- On: `WakeMember`(agent_identity, cause, observed_missing, input_class, sender_waking)
- Guards:
  - `wake_not_refused`
  - `member_may_be_woken`
  - `member_dormant`
- Emits: `MemberWakeClassified`, `MaterializeMember`
- To: `Running`

### `WakeMemberJoinedRunning`
- From: `Running`
- On: `WakeMember`(agent_identity, cause, observed_missing, input_class, sender_waking)
- Guards:
  - `wake_not_refused`
  - `member_may_be_woken`
  - `member_waking`
- Emits: `MemberWakeClassified`
- To: `Running`

### `WakeMemberAlreadyLiveRunning`
- From: `Running`
- On: `WakeMember`(agent_identity, cause, observed_missing, input_class, sender_waking)
- Guards:
  - `wake_not_refused`
  - `member_may_be_woken`
  - `member_live`
- Emits: `MemberWakeClassified`
- To: `Running`

### `WakeMemberRefusedRunning`
- From: `Running`
- On: `WakeMember`(agent_identity, cause, observed_missing, input_class, sender_waking)
- Guards:
  - `wake_refused`
- Emits: `MemberWakeClassified`
- To: `Running`

### `WakeMemberRefusedStopped`
- From: `Stopped`
- On: `WakeMember`(agent_identity, cause, observed_missing, input_class, sender_waking)
- Emits: `MemberWakeClassified`
- To: `Stopped`

### `WakeMemberRefusedCompleted`
- From: `Completed`
- On: `WakeMember`(agent_identity, cause, observed_missing, input_class, sender_waking)
- Emits: `MemberWakeClassified`
- To: `Completed`

### `WakeMemberRefusedDestroyed`
- From: `Destroyed`
- On: `WakeMember`(agent_identity, cause, observed_missing, input_class, sender_waking)
- Emits: `MemberWakeClassified`
- To: `Destroyed`

### `PlanBootMaterializationWake`
- From: `Running`
- On: `PlanBootMaterialization`(agent_identity, obligation, host_required, orchestrator_notified)
- Guards:
  - `member_dormant`
  - `boot_verdict_wake`
- Emits: `MaterializeMember`, `BootMaterializationPlanned`
- To: `Running`

### `PlanBootMaterializationVerify`
- From: `Running`
- On: `PlanBootMaterialization`(agent_identity, obligation, host_required, orchestrator_notified)
- Guards:
  - `member_dormant`
  - `boot_verdict_verify`
- Emits: `VerifyMember`, `BootMaterializationPlanned`
- To: `Running`

### `PlanBootMaterializationStayDormant`
- From: `Running`
- On: `PlanBootMaterialization`(agent_identity, obligation, host_required, orchestrator_notified)
- Guards:
  - `member_dormant`
  - `boot_verdict_stay_dormant`
- Emits: `BootMaterializationPlanned`
- To: `Running`

### `SealBootMaterializationPlan`
- From: `Running`
- On: `SealBootMaterializationPlan`()
- Guards:
  - `unmaterialized_members_have_endpoints`
  - `edges_join_seated_or_held_members`
- Emits: `RebuildWakeRoutes`
- To: `Running`

### `ClassifyPeerNoticeRunning`
- From: `Running`
- On: `ClassifyPeerNotice`(recipient, sender, notice_class)
- Emits: `PeerNoticeClassified`
- To: `Running`

### `ClassifyPeerNoticeStopped`
- From: `Stopped`
- On: `ClassifyPeerNotice`(recipient, sender, notice_class)
- Emits: `PeerNoticeClassified`
- To: `Stopped`

### `ClassifyPeerNoticeCompleted`
- From: `Completed`
- On: `ClassifyPeerNotice`(recipient, sender, notice_class)
- Emits: `PeerNoticeClassified`
- To: `Completed`

### `ClassifyPeerNoticeDestroyed`
- From: `Destroyed`
- On: `ClassifyPeerNotice`(recipient, sender, notice_class)
- Emits: `PeerNoticeClassified`
- To: `Destroyed`

### `CommitDormantSeatRunning`
- From: `Running`
- On: `CommitDormantSeat`(agent_identity, agent_runtime_id, fence_token, generation, external_addressable, runtime_mode, bridge_session_id, member_peer_endpoint, session_archived, kickoff_owed, session_unborn, fresh_launch, definition_wiring_exempt)
- Guards:
  - `lifecycle_origin_open`
  - `composition_authoritative`
  - `seat_owes_no_kickoff`
  - `spawn_exec_opened`
  - `name_not_reserved`
  - `no_prior_session_binding`
  - `current_binding_absent`
  - `generation_is_next`
  - `member_not_placed`
  - `runtime_not_live`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `session_not_archived_or_revived`
  - `archived_record_session`
  - `created_seat_takes_its_record`
  - `unseated_entry_owed_its_seat`
  - `never_born_session_seats_unborn`
  - `unborn_seat_session_is_new_or_never_born`
  - `peer_id_available_for_identity`
  - `member_peer_id_is_not_host`
  - `member_peer_not_registered`
  - `member_endpoint_not_registered`
- Emits: `AppendLifecycleJournal`, `MemberSessionBindingChanged`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`
- To: `Running`

### `ResolveMemberHostPreparationRunning`
- From: `Running`
- On: `ResolveMemberHostPreparation`(agent_identity)
- To: `Running`

### `ResolveMemberHostPreparationStopped`
- From: `Stopped`
- On: `ResolveMemberHostPreparation`(agent_identity)
- To: `Stopped`

### `ResolveMemberHostPreparationCompleted`
- From: `Completed`
- On: `ResolveMemberHostPreparation`(agent_identity)
- To: `Completed`

### `ResolveMemberBuildPreparationRunning`
- From: `Running`
- On: `ResolveMemberBuildPreparation`(agent_identity)
- To: `Running`

### `ResolveMemberBuildPreparationStopped`
- From: `Stopped`
- On: `ResolveMemberBuildPreparation`(agent_identity)
- To: `Stopped`

### `ResolveMemberBuildPreparationCompleted`
- From: `Completed`
- On: `ResolveMemberBuildPreparation`(agent_identity)
- To: `Completed`

### `BeginMemberRotationRunning`
- From: `Running`
- On: `BeginMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, peer_endpoint, session_archived, target, profile_name)
- Guards:
  - `fresh_session_target`
  - `composition_authoritative`
  - `destroy_not_admitted`
  - `identity_binding_matches`
  - `fence_token_matches_history`
  - `generation_matches`
  - `member_retiring`
  - `member_not_placed`
  - `rotation_not_pending`
  - `new_session`
  - `session_not_archived`
  - `peer_id_available_for_identity`
  - `member_peer_id_is_not_host`
- To: `Running`

### `BeginMemberRotationSameSessionRunning`
- From: `Running`
- On: `BeginMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, peer_endpoint, session_archived, target, profile_name)
- Guards:
  - `same_session_target`
  - `composition_authoritative`
  - `destroy_not_admitted`
  - `runtime_id_present`
  - `identity_binding_matches`
  - `fence_token_matches_history`
  - `generation_matches`
  - `member_not_retiring`
  - `member_not_placed`
  - `rotation_not_pending`
  - `same_session`
  - `session_not_archived`
  - `endpoint_only_for_another_role`
  - `endpoint_keeps_the_members_peer_id`
- Emits: `AppendLifecycleJournal`, `RequestKickoffQuiesce`
- To: `Running`

### `CommitMemberRotationLiveRunning`
- From: `Running`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `fresh_session_target`
  - `session_disposed`
  - `composition_authoritative`
  - `rotation_owes_no_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `peer_id_available_for_identity`
  - `member_peer_id_is_not_host`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `MemberSessionBindingChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`
- To: `Running`

### `CommitMemberRotationLiveStopped`
- From: `Stopped`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `fresh_session_target`
  - `session_disposed`
  - `composition_authoritative`
  - `rotation_owes_no_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `peer_id_available_for_identity`
  - `member_peer_id_is_not_host`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `MemberSessionBindingChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`
- To: `Stopped`

### `CommitMemberRotationRetiredRunning`
- From: `Running`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `fresh_session_target`
  - `session_disposed`
  - `composition_authoritative`
  - `rotation_owes_no_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_not_live`
  - `fence_token_matches_history`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `peer_id_available_for_identity`
  - `member_peer_id_is_not_host`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `MemberSessionBindingChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`
- To: `Running`

### `CommitMemberRotationRetiredStopped`
- From: `Stopped`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `fresh_session_target`
  - `session_disposed`
  - `composition_authoritative`
  - `rotation_owes_no_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_not_live`
  - `fence_token_matches_history`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `peer_id_available_for_identity`
  - `member_peer_id_is_not_host`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `MemberSessionBindingChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`
- To: `Stopped`

### `ResolveMemberRevivalBoundRunning`
- From: `Running`
- On: `ResolveMemberRevivalBound`(agent_identity, attempt)
- Guards:
  - `attempt_open`
  - `member_is_local`
  - `runtime_binding_present`
  - `fence_binding_present`
  - `generation_binding_present`
  - `session_binding_present`
  - `seat_session_born`
- Emits: `RequestRuntimeBinding`, `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveMemberRevivalRetryableRunning`
- From: `Running`
- On: `ResolveMemberRevivalRetryable`(agent_identity, attempt, kind)
- Guards:
  - `attempt_open`
  - `no_build_preparation_to_record`
- Emits: `MemberWakeFeedbackResolved`, `OwedMemberWakesRecorded`
- To: `Running`

### `ResolveMemberRevivalRetryableBuildPreparationRunning`
- From: `Running`
- On: `ResolveMemberRevivalRetryable`(agent_identity, attempt, kind)
- Guards:
  - `attempt_open`
  - `build_preparation_refused`
  - `no_host_preparation_owed`
- Emits: `MemberWakeFeedbackResolved`, `MemberBuildPreparationRetryArmed`, `OwedMemberWakesRecorded`
- To: `Running`

### `AbandonMemberWakeDormantRunning`
- From: `Running`
- On: `AbandonMemberWake`(agent_identity, attempt, kind, reason)
- Guards:
  - `attempt_open`
  - `abandon_to_dormant`
- Emits: `MemberWakeFeedbackResolved`, `OwedMemberWakesRecorded`
- To: `Running`

### `AbandonMemberWakeBrokenRunning`
- From: `Running`
- On: `AbandonMemberWake`(agent_identity, attempt, kind, reason)
- Guards:
  - `attempt_open`
  - `abandon_to_broken`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveMemberRevivalBoundStaleRunning`
- From: `Running`
- On: `ResolveMemberRevivalBound`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveMemberRevivalBoundStaleStopped`
- From: `Stopped`
- On: `ResolveMemberRevivalBound`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Stopped`

### `ResolveMemberRevivalBoundStaleCompleted`
- From: `Completed`
- On: `ResolveMemberRevivalBound`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Completed`

### `ResolveMemberRevivalBoundStaleDestroyed`
- From: `Destroyed`
- On: `ResolveMemberRevivalBound`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Destroyed`

### `ResolveMemberRevivalSucceededStaleRunning`
- From: `Running`
- On: `ResolveMemberRevivalSucceeded`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveMemberRevivalSucceededStaleStopped`
- From: `Stopped`
- On: `ResolveMemberRevivalSucceeded`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Stopped`

### `ResolveMemberRevivalSucceededStaleCompleted`
- From: `Completed`
- On: `ResolveMemberRevivalSucceeded`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Completed`

### `ResolveMemberRevivalSucceededStaleDestroyed`
- From: `Destroyed`
- On: `ResolveMemberRevivalSucceeded`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Destroyed`

### `ResolveMemberRevivalFailedStaleRunning`
- From: `Running`
- On: `ResolveMemberRevivalFailed`(agent_identity, reason, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveMemberRevivalFailedStaleStopped`
- From: `Stopped`
- On: `ResolveMemberRevivalFailed`(agent_identity, reason, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Stopped`

### `ResolveMemberRevivalFailedStaleCompleted`
- From: `Completed`
- On: `ResolveMemberRevivalFailed`(agent_identity, reason, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Completed`

### `ResolveMemberRevivalFailedStaleDestroyed`
- From: `Destroyed`
- On: `ResolveMemberRevivalFailed`(agent_identity, reason, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Destroyed`

### `ResolveMemberRevivalHostRefusedStaleRunning`
- From: `Running`
- On: `ResolveMemberRevivalHostRefused`(agent_identity, refusal_code, reason, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveMemberRevivalHostRefusedStaleStopped`
- From: `Stopped`
- On: `ResolveMemberRevivalHostRefused`(agent_identity, refusal_code, reason, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Stopped`

### `ResolveMemberRevivalHostRefusedStaleCompleted`
- From: `Completed`
- On: `ResolveMemberRevivalHostRefused`(agent_identity, refusal_code, reason, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Completed`

### `ResolveMemberRevivalHostRefusedStaleDestroyed`
- From: `Destroyed`
- On: `ResolveMemberRevivalHostRefused`(agent_identity, refusal_code, reason, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Destroyed`

### `ResolveMemberRevivalRetryableStaleRunning`
- From: `Running`
- On: `ResolveMemberRevivalRetryable`(agent_identity, attempt, kind)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveMemberRevivalRetryableStaleStopped`
- From: `Stopped`
- On: `ResolveMemberRevivalRetryable`(agent_identity, attempt, kind)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Stopped`

### `ResolveMemberRevivalRetryableStaleCompleted`
- From: `Completed`
- On: `ResolveMemberRevivalRetryable`(agent_identity, attempt, kind)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Completed`

### `ResolveMemberRevivalRetryableStaleDestroyed`
- From: `Destroyed`
- On: `ResolveMemberRevivalRetryable`(agent_identity, attempt, kind)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Destroyed`

### `AbandonMemberWakeStaleRunning`
- From: `Running`
- On: `AbandonMemberWake`(agent_identity, attempt, kind, reason)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `AbandonMemberWakeStaleStopped`
- From: `Stopped`
- On: `AbandonMemberWake`(agent_identity, attempt, kind, reason)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Stopped`

### `AbandonMemberWakeStaleCompleted`
- From: `Completed`
- On: `AbandonMemberWake`(agent_identity, attempt, kind, reason)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Completed`

### `AbandonMemberWakeStaleDestroyed`
- From: `Destroyed`
- On: `AbandonMemberWake`(agent_identity, attempt, kind, reason)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Destroyed`

### `ResolveRecreatedMemberSessionSucceededStaleRunning`
- From: `Running`
- On: `ResolveRecreatedMemberSessionSucceeded`(agent_identity, agent_runtime_id, fence_token, generation, bridge_session_id, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveRecreatedMemberSessionSucceededStaleStopped`
- From: `Stopped`
- On: `ResolveRecreatedMemberSessionSucceeded`(agent_identity, agent_runtime_id, fence_token, generation, bridge_session_id, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Stopped`

### `ResolveRecreatedMemberSessionSucceededStaleCompleted`
- From: `Completed`
- On: `ResolveRecreatedMemberSessionSucceeded`(agent_identity, agent_runtime_id, fence_token, generation, bridge_session_id, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Completed`

### `ResolveRecreatedMemberSessionSucceededStaleDestroyed`
- From: `Destroyed`
- On: `ResolveRecreatedMemberSessionSucceeded`(agent_identity, agent_runtime_id, fence_token, generation, bridge_session_id, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Destroyed`

### `ReleaseMemberMaterializationReleasedRunning`
- From: `Running`
- On: `ReleaseMemberMaterialization`(agent_runtime_id, fence_token, runtime_epoch_id, cause)
- Guards:
  - `exact_live_registration`
- Emits: `MemberMaterializationReleased`
- To: `Running`

### `ReleaseMemberMaterializationReleasedStopped`
- From: `Stopped`
- On: `ReleaseMemberMaterialization`(agent_runtime_id, fence_token, runtime_epoch_id, cause)
- Guards:
  - `exact_live_registration`
- Emits: `MemberMaterializationReleased`
- To: `Stopped`

### `ReleaseMemberMaterializationReleasedCompleted`
- From: `Completed`
- On: `ReleaseMemberMaterialization`(agent_runtime_id, fence_token, runtime_epoch_id, cause)
- Guards:
  - `exact_live_registration`
- Emits: `MemberMaterializationReleased`
- To: `Completed`

### `ReleaseMemberMaterializationStaleRunning`
- From: `Running`
- On: `ReleaseMemberMaterialization`(agent_runtime_id, fence_token, runtime_epoch_id, cause)
- Guards:
  - `no_exact_live_registration`
- Emits: `MemberMaterializationReleased`
- To: `Running`

### `ReleaseMemberMaterializationStaleStopped`
- From: `Stopped`
- On: `ReleaseMemberMaterialization`(agent_runtime_id, fence_token, runtime_epoch_id, cause)
- Guards:
  - `no_exact_live_registration`
- Emits: `MemberMaterializationReleased`
- To: `Stopped`

### `ReleaseMemberMaterializationStaleCompleted`
- From: `Completed`
- On: `ReleaseMemberMaterialization`(agent_runtime_id, fence_token, runtime_epoch_id, cause)
- Guards:
  - `no_exact_live_registration`
- Emits: `MemberMaterializationReleased`
- To: `Completed`

### `ReleaseMemberMaterializationStaleDestroyed`
- From: `Destroyed`
- On: `ReleaseMemberMaterialization`(agent_runtime_id, fence_token, runtime_epoch_id, cause)
- Guards:
  - `no_exact_live_registration`
- Emits: `MemberMaterializationReleased`
- To: `Destroyed`

### `ClassifyMemberLiveMaterializationTerminalDormant`
- From: `Running`
- On: `ClassifyMemberLiveMaterialization`(agent_identity, observation, reason)
- Guards:
  - `identity_present`
  - `session_binding_present`
  - `member_dormant`
  - `no_explicit_resume_work`
  - `durable_snapshot_missing`
  - `seat_session_born`
- Emits: `MemberLiveMaterializationClassified`
- To: `Running`

### `AuthorizeExplicitResumeMemberLiveRunning`
- From: `Running`
- On: `AuthorizeExplicitResumeMember`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `preparation_settled`
  - `readiness_not_started`
  - `member_work_not_pending`
  - `host_preparation_settled`
  - `current_definition`
  - `current_runtime`
  - `current_fence`
  - `current_session`
  - `member_live`
  - `composition_authoritative`
  - `endpoint_present_after_seal`
  - `operation_owner_not_ended`
- To: `Running`

### `AuthorizeExplicitResumeMemberJoinRunning`
- From: `Running`
- On: `AuthorizeExplicitResumeMember`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `preparation_settled`
  - `readiness_not_pending`
  - `topology_not_started`
  - `member_work_not_pending`
  - `host_preparation_settled`
  - `current_definition`
  - `current_runtime`
  - `current_fence`
  - `current_session`
  - `member_waking`
  - `operation_owner_not_ended`
- To: `Running`

### `AuthorizeExplicitResumeMemberHeldRunning`
- From: `Running`
- On: `AuthorizeExplicitResumeMember`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `member_work_not_pending`
  - `host_preparation_owed`
- Emits: `ExplicitResumeMemberHeld`
- To: `Running`

### `AuthorizeExplicitResumeMemberHeldStopped`
- From: `Stopped`
- On: `AuthorizeExplicitResumeMember`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `member_work_not_pending`
  - `host_preparation_owed`
- Emits: `ExplicitResumeMemberHeld`
- To: `Stopped`

### `ClassifyMemberBuildDeliveryPending`
- From: `Running`
- On: `ClassifyMemberBuildDelivery`(agent_identity, build_release_owed, registered)
- Guards:
  - `edited_registration`
- Emits: `MemberBuildDeliveryClassified`
- To: `Running`

### `ClassifyMemberBuildDeliveryClear`
- From: `Running`
- On: `ClassifyMemberBuildDelivery`(agent_identity, build_release_owed, registered)
- Guards:
  - `no_edited_registration`
- Emits: `MemberBuildDeliveryClassified`
- To: `Running`

### `ClassifyMemberBuildDeliveryInactiveStopped`
- From: `Stopped`
- On: `ClassifyMemberBuildDelivery`(agent_identity, build_release_owed, registered)
- Emits: `MemberBuildDeliveryClassified`
- To: `Stopped`

### `ClassifyMemberBuildDeliveryInactiveCompleted`
- From: `Completed`
- On: `ClassifyMemberBuildDelivery`(agent_identity, build_release_owed, registered)
- Emits: `MemberBuildDeliveryClassified`
- To: `Completed`

### `ClassifyMemberBuildDeliveryInactiveDestroyed`
- From: `Destroyed`
- On: `ClassifyMemberBuildDelivery`(agent_identity, build_release_owed, registered)
- Emits: `MemberBuildDeliveryClassified`
- To: `Destroyed`

### `ClassifyMemberReleaseRunning`
- From: `Running`
- On: `ClassifyMemberRelease`(agent_identity, scope_agent_runtime_id, scope_fence_token, scope_session_id, has_dependents_for_edit)
- Guards:
  - `scope_current`
- Emits: `MemberReleaseClassified`
- To: `Running`

### `ClassifyMemberReleaseStopped`
- From: `Stopped`
- On: `ClassifyMemberRelease`(agent_identity, scope_agent_runtime_id, scope_fence_token, scope_session_id, has_dependents_for_edit)
- Guards:
  - `scope_current`
- Emits: `MemberReleaseClassified`
- To: `Stopped`

### `ClassifyMemberReleaseCompleted`
- From: `Completed`
- On: `ClassifyMemberRelease`(agent_identity, scope_agent_runtime_id, scope_fence_token, scope_session_id, has_dependents_for_edit)
- Guards:
  - `scope_current`
- Emits: `MemberReleaseClassified`
- To: `Completed`

### `ClassifyMemberReleaseDestroyed`
- From: `Destroyed`
- On: `ClassifyMemberRelease`(agent_identity, scope_agent_runtime_id, scope_fence_token, scope_session_id, has_dependents_for_edit)
- Guards:
  - `scope_current`
- Emits: `MemberReleaseClassified`
- To: `Destroyed`

### `ClassifyMemberReleaseStaleRunning`
- From: `Running`
- On: `ClassifyMemberRelease`(agent_identity, scope_agent_runtime_id, scope_fence_token, scope_session_id, has_dependents_for_edit)
- Guards:
  - `scope_stale`
- Emits: `MemberReleaseClassified`
- To: `Running`

### `ClassifyMemberReleaseStaleStopped`
- From: `Stopped`
- On: `ClassifyMemberRelease`(agent_identity, scope_agent_runtime_id, scope_fence_token, scope_session_id, has_dependents_for_edit)
- Guards:
  - `scope_stale`
- Emits: `MemberReleaseClassified`
- To: `Stopped`

### `ClassifyMemberReleaseStaleCompleted`
- From: `Completed`
- On: `ClassifyMemberRelease`(agent_identity, scope_agent_runtime_id, scope_fence_token, scope_session_id, has_dependents_for_edit)
- Guards:
  - `scope_stale`
- Emits: `MemberReleaseClassified`
- To: `Completed`

### `ClassifyMemberReleaseStaleDestroyed`
- From: `Destroyed`
- On: `ClassifyMemberRelease`(agent_identity, scope_agent_runtime_id, scope_fence_token, scope_session_id, has_dependents_for_edit)
- Guards:
  - `scope_stale`
- Emits: `MemberReleaseClassified`
- To: `Destroyed`

### `CommitMemberRotationLiveKickoffRunning`
- From: `Running`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `fresh_session_target`
  - `session_disposed`
  - `composition_authoritative`
  - `rotation_owes_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `peer_id_available_for_identity`
  - `member_peer_id_is_not_host`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `MemberSessionBindingChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`, `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `CommitMemberRotationLiveKickoffStopped`
- From: `Stopped`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `fresh_session_target`
  - `session_disposed`
  - `composition_authoritative`
  - `rotation_owes_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `peer_id_available_for_identity`
  - `member_peer_id_is_not_host`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `MemberSessionBindingChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`, `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `CommitMemberRotationRetiredKickoffRunning`
- From: `Running`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `fresh_session_target`
  - `session_disposed`
  - `composition_authoritative`
  - `rotation_owes_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_not_live`
  - `fence_token_matches_history`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `peer_id_available_for_identity`
  - `member_peer_id_is_not_host`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `MemberSessionBindingChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`, `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `CommitMemberRotationRetiredKickoffStopped`
- From: `Stopped`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `fresh_session_target`
  - `session_disposed`
  - `composition_authoritative`
  - `rotation_owes_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_not_live`
  - `fence_token_matches_history`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `peer_id_available_for_identity`
  - `member_peer_id_is_not_host`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `MemberSessionBindingChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`, `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `CommitMemberRotationSameSessionRunning`
- From: `Running`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `same_session_target`
  - `session_kept`
  - `composition_authoritative`
  - `rotation_owes_no_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_kept`
  - `rotation_session_is_the_binding`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `grant_takes_the_started_role`
  - `rotation_endpoint_keeps_the_members_peer_id`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`
- To: `Running`

### `CommitMemberRotationSameSessionStopped`
- From: `Stopped`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `same_session_target`
  - `session_kept`
  - `composition_authoritative`
  - `rotation_owes_no_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_kept`
  - `rotation_session_is_the_binding`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `grant_takes_the_started_role`
  - `rotation_endpoint_keeps_the_members_peer_id`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`
- To: `Stopped`

### `CommitMemberRotationSameSessionKickoffRunning`
- From: `Running`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `same_session_target`
  - `session_kept`
  - `composition_authoritative`
  - `rotation_owes_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_kept`
  - `rotation_session_is_the_binding`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `grant_takes_the_started_role`
  - `rotation_endpoint_keeps_the_members_peer_id`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`, `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Running`

### `CommitMemberRotationSameSessionKickoffStopped`
- From: `Stopped`
- On: `CommitMemberRotation`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, next_agent_runtime_id, next_fence_token, next_generation, runtime_mode, external_addressable, kickoff_owed, kickoff_objective_id, definition_wiring_exempt)
- Guards:
  - `rotation_pending`
  - `same_session_target`
  - `session_kept`
  - `composition_authoritative`
  - `rotation_owes_kickoff`
  - `destroy_not_admitted`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `member_not_placed`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_kept`
  - `rotation_session_is_the_binding`
  - `kickoff_quiesced`
  - `generation_is_next`
  - `next_runtime_fresh`
  - `spawn_profile_name_authorized`
  - `spawn_profile_addressability_authorized`
  - `grant_takes_the_started_role`
  - `rotation_endpoint_keeps_the_members_peer_id`
- Emits: `AppendLifecycleJournal`, `AppendLifecycleJournal`, `WiringGraphChanged`, `EmitMemberLifecycleNotice`, `EmitMemberLifecycleNotice`, `PublishWakeRoute`, `PersistKickoffUpdate`, `EmitKickoffLifecycleNotice`
- To: `Stopped`

### `RecoverMemberRotationIntentFreshSessionRunning`
- From: `Running`
- On: `RecoverMemberRotationIntent`(agent_identity, agent_runtime_id, target, session_id, peer_endpoint, profile_name)
- Guards:
  - `fresh_session_target`
  - `destroy_not_admitted`
  - `identity_binding_matches`
  - `member_retiring`
  - `member_not_placed`
  - `rotation_not_recorded`
  - `new_session`
- To: `Running`

### `RecoverMemberRotationIntentSameSessionRunning`
- From: `Running`
- On: `RecoverMemberRotationIntent`(agent_identity, agent_runtime_id, target, session_id, peer_endpoint, profile_name)
- Guards:
  - `same_session_target`
  - `destroy_not_admitted`
  - `identity_binding_matches`
  - `member_retiring`
  - `member_not_placed`
  - `rotation_not_recorded`
  - `same_session`
  - `endpoint_only_for_another_role`
  - `endpoint_keeps_the_members_peer_id`
- To: `Running`

### `RecoverMemberRotationIntentDestroyingRunning`
- From: `Running`
- On: `RecoverMemberRotationIntent`(agent_identity, agent_runtime_id, target, session_id, peer_endpoint, profile_name)
- Guards:
  - `destroy_admitted`
- To: `Running`

### `ResolveRuntimeBindingRefusalStaleRunning`
- From: `Running`
- On: `ResolveRuntimeBindingRefusal`(agent_identity, agent_runtime_id, session_id, refusal_code, reason, attempt)
- Guards:
  - `refusal_stale`
- Emits: `RuntimeBindingRefusalStale`
- To: `Running`

### `ResolveRuntimeBindingRefusalStaleStopped`
- From: `Stopped`
- On: `ResolveRuntimeBindingRefusal`(agent_identity, agent_runtime_id, session_id, refusal_code, reason, attempt)
- Guards:
  - `refusal_stale`
- Emits: `RuntimeBindingRefusalStale`
- To: `Stopped`

### `ResolveRuntimeBindingRefusalStaleCompleted`
- From: `Completed`
- On: `ResolveRuntimeBindingRefusal`(agent_identity, agent_runtime_id, session_id, refusal_code, reason, attempt)
- Guards:
  - `refusal_stale`
- Emits: `RuntimeBindingRefusalStale`
- To: `Completed`

### `ResolveRuntimeBindingRefusalStaleDestroyed`
- From: `Destroyed`
- On: `ResolveRuntimeBindingRefusal`(agent_identity, agent_runtime_id, session_id, refusal_code, reason, attempt)
- Guards:
  - `refusal_stale`
- Emits: `RuntimeBindingRefusalStale`
- To: `Destroyed`

### `WireMembersPlacedPeerWakeFirstEnd`
- From: `Running`
- On: `WireMembers`(edge)
- Guards:
  - `lifecycle_origin_open`
  - `edge_not_already_wired`
  - `edge_endpoints_seated_or_held`
  - `first_end_local`
  - `second_end_placed`
  - `first_end_dormant`
  - `first_end_wake_admitted`
  - `first_end_may_be_woken`
- Emits: `WiringGraphChanged`, `EmitWiringLifecycleNotice`, `MaterializeMember`
- To: `Running`

### `WireMembersPlacedPeerWakeSecondEnd`
- From: `Running`
- On: `WireMembers`(edge)
- Guards:
  - `lifecycle_origin_open`
  - `edge_not_already_wired`
  - `edge_endpoints_seated_or_held`
  - `second_end_local`
  - `first_end_placed`
  - `second_end_dormant`
  - `second_end_wake_admitted`
  - `second_end_may_be_woken`
- Emits: `WiringGraphChanged`, `EmitWiringLifecycleNotice`, `MaterializeMember`
- To: `Running`

### `WireMembersWithTrustPlacedPeerWakeFirstEnd`
- From: `Running`
- On: `WireMembersWithTrust`(edge, a_identity, b_identity)
- Guards:
  - `lifecycle_origin_open`
  - `edge_not_already_wired`
  - `edge_matches_members`
  - `a_member_peer_registered`
  - `b_member_peer_registered`
  - `a_member_endpoint_registered`
  - `b_member_endpoint_registered`
  - `edge_endpoints_seated_or_held`
  - `first_end_local`
  - `second_end_placed`
  - `first_end_dormant`
  - `first_end_wake_admitted`
  - `first_end_may_be_woken`
- Emits: `WiringGraphChanged`, `MemberTrustWiringRequested`, `EmitWiringLifecycleNotice`, `MaterializeMember`
- To: `Running`

### `WireMembersWithTrustPlacedPeerWakeSecondEnd`
- From: `Running`
- On: `WireMembersWithTrust`(edge, a_identity, b_identity)
- Guards:
  - `lifecycle_origin_open`
  - `edge_not_already_wired`
  - `edge_matches_members`
  - `a_member_peer_registered`
  - `b_member_peer_registered`
  - `a_member_endpoint_registered`
  - `b_member_endpoint_registered`
  - `edge_endpoints_seated_or_held`
  - `second_end_local`
  - `first_end_placed`
  - `second_end_dormant`
  - `second_end_wake_admitted`
  - `second_end_may_be_woken`
- Emits: `WiringGraphChanged`, `MemberTrustWiringRequested`, `EmitWiringLifecycleNotice`, `MaterializeMember`
- To: `Running`

### `ResolveWiringEdgeRealizationRealizedRunning`
- From: `Running`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `realized`
- To: `Running`

### `ResolveWiringEdgeRealizationRealizedStopped`
- From: `Stopped`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `realized`
- To: `Stopped`

### `ResolveWiringEdgeRealizationRealizedCompleted`
- From: `Completed`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `realized`
- To: `Completed`

### `ResolveWiringEdgeRealizationRealizedDestroyed`
- From: `Destroyed`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `realized`
- To: `Destroyed`

### `ResolveWiringEdgeRealizationOwedRunning`
- From: `Running`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_wired`
  - `ends_seated`
  - `ends_not_retiring`
- Emits: `OwedEdgeRepairsRecorded`
- To: `Running`

### `ResolveWiringEdgeRealizationOwedStopped`
- From: `Stopped`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_wired`
  - `ends_seated`
  - `ends_not_retiring`
- Emits: `OwedEdgeRepairsRecorded`
- To: `Stopped`

### `ResolveWiringEdgeRealizationOwedCompleted`
- From: `Completed`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_wired`
  - `ends_seated`
  - `ends_not_retiring`
- Emits: `OwedEdgeRepairsRecorded`
- To: `Completed`

### `ResolveWiringEdgeRealizationOwedDestroyed`
- From: `Destroyed`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_wired`
  - `ends_seated`
  - `ends_not_retiring`
- Emits: `OwedEdgeRepairsRecorded`
- To: `Destroyed`

### `ResolveWiringEdgeRealizationStaleRunning`
- From: `Running`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_not_repairable`
- To: `Running`

### `ResolveWiringEdgeRealizationStaleStopped`
- From: `Stopped`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_not_repairable`
- To: `Stopped`

### `ResolveWiringEdgeRealizationStaleCompleted`
- From: `Completed`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_not_repairable`
- To: `Completed`

### `ResolveWiringEdgeRealizationStaleDestroyed`
- From: `Destroyed`
- On: `ResolveWiringEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_not_repairable`
- To: `Destroyed`

### `ResolveExternalEdgeRealizationRealizedRunning`
- From: `Running`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `realized`
- To: `Running`

### `ResolveExternalEdgeRealizationRealizedStopped`
- From: `Stopped`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `realized`
- To: `Stopped`

### `ResolveExternalEdgeRealizationRealizedCompleted`
- From: `Completed`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `realized`
- To: `Completed`

### `ResolveExternalEdgeRealizationRealizedDestroyed`
- From: `Destroyed`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `realized`
- To: `Destroyed`

### `ResolveExternalEdgeRealizationOwedRunning`
- From: `Running`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_wired`
  - `local_seated`
  - `local_not_retiring`
- Emits: `OwedEdgeRepairsRecorded`
- To: `Running`

### `ResolveExternalEdgeRealizationOwedStopped`
- From: `Stopped`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_wired`
  - `local_seated`
  - `local_not_retiring`
- Emits: `OwedEdgeRepairsRecorded`
- To: `Stopped`

### `ResolveExternalEdgeRealizationOwedCompleted`
- From: `Completed`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_wired`
  - `local_seated`
  - `local_not_retiring`
- Emits: `OwedEdgeRepairsRecorded`
- To: `Completed`

### `ResolveExternalEdgeRealizationOwedDestroyed`
- From: `Destroyed`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_wired`
  - `local_seated`
  - `local_not_retiring`
- Emits: `OwedEdgeRepairsRecorded`
- To: `Destroyed`

### `ResolveExternalEdgeRealizationStaleRunning`
- From: `Running`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_not_repairable`
- To: `Running`

### `ResolveExternalEdgeRealizationStaleStopped`
- From: `Stopped`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_not_repairable`
- To: `Stopped`

### `ResolveExternalEdgeRealizationStaleCompleted`
- From: `Completed`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_not_repairable`
- To: `Completed`

### `ResolveExternalEdgeRealizationStaleDestroyed`
- From: `Destroyed`
- On: `ResolveExternalEdgeRealization`(edge, realized)
- Guards:
  - `unrealized`
  - `edge_not_repairable`
- To: `Destroyed`

### `ResolveMemberRevivalSessionCreatedRunning`
- From: `Running`
- On: `ResolveMemberRevivalSessionCreated`(agent_identity, attempt)
- Guards:
  - `attempt_open`
  - `member_is_local`
  - `runtime_binding_present`
  - `fence_binding_present`
  - `generation_binding_present`
  - `session_binding_present`
  - `seat_session_unborn`
- Emits: `RequestRuntimeBinding`, `MemberWakeFeedbackResolved`, `PersistMemberSeatSessionBorn`
- To: `Running`

### `ResolveMemberRevivalSessionCreatedStaleRunning`
- From: `Running`
- On: `ResolveMemberRevivalSessionCreated`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Running`

### `ResolveMemberRevivalSessionCreatedStaleStopped`
- From: `Stopped`
- On: `ResolveMemberRevivalSessionCreated`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Stopped`

### `ResolveMemberRevivalSessionCreatedStaleCompleted`
- From: `Completed`
- On: `ResolveMemberRevivalSessionCreated`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Completed`

### `ResolveMemberRevivalSessionCreatedStaleDestroyed`
- From: `Destroyed`
- On: `ResolveMemberRevivalSessionCreated`(agent_identity, attempt)
- Guards:
  - `attempt_not_open`
- Emits: `MemberWakeFeedbackResolved`
- To: `Destroyed`

### `RecoverMemberSeatSessionUnbornRunning`
- From: `Running`
- On: `RecoverMemberSeatSession`(agent_identity, agent_runtime_id, unborn)
- Guards:
  - `seat_session_unborn_row`
  - `replay_not_sealed`
  - `identity_runtime_matches`
  - `session_binding_present`
  - `member_is_local`
  - `member_not_materialized`
- To: `Running`

### `RecoverMemberSeatSessionBornRunning`
- From: `Running`
- On: `RecoverMemberSeatSession`(agent_identity, agent_runtime_id, unborn)
- Guards:
  - `seat_session_born_row`
  - `replay_not_sealed`
  - `identity_runtime_matches`
  - `session_binding_present`
- To: `Running`

### `AuthorizeSpawnProfileSeatedRunning`
- From: `Running`
- On: `AuthorizeSpawnProfile`(agent_identity, profile_name, model, profile_material_digest, tool_config_digest, skills_digest, provider_params_digest, output_schema_digest, external_addressable, resolved_spec_digest)
- Guards:
  - `lifecycle_origin_open`
  - `coordinator_bound`
  - `member_seated`
  - `no_rotation_intent`
- Emits: `SpawnProfileAuthorized`
- To: `Running`

### `ExemptMemberFromDefinitionWiringSeatedRunning`
- From: `Running`
- On: `ExemptMemberFromDefinitionWiring`(agent_identity, agent_runtime_id)
- Guards:
  - `replay_not_sealed`
  - `identity_runtime_matches`
  - `member_local`
- To: `Running`

### `ExemptMemberFromDefinitionWiringSeatedStopped`
- From: `Stopped`
- On: `ExemptMemberFromDefinitionWiring`(agent_identity, agent_runtime_id)
- Guards:
  - `replay_not_sealed`
  - `identity_runtime_matches`
  - `member_local`
- To: `Stopped`

### `RecoverIdentityEntrySeatedRunning`
- From: `Running`
- On: `RecoverIdentityEntry`(agent_identity, agent_runtime_id, origin)
- Guards:
  - `replay_not_sealed`
  - `identity_runtime_matches`
  - `entry_of_the_rows_origin`
- To: `Running`

### `RecoverIdentityEntrySeatedStopped`
- From: `Stopped`
- On: `RecoverIdentityEntry`(agent_identity, agent_runtime_id, origin)
- Guards:
  - `replay_not_sealed`
  - `identity_runtime_matches`
  - `entry_of_the_rows_origin`
- To: `Stopped`

### `AdoptLegacyIdentityEntryAdopted`
- From: `Running`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Guards:
  - `composition_authoritative`
  - `listed`
  - `member_seated`
  - `observed_incarnation_current`
  - `legacy_adoption_verdict`
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Running`

### `AdoptLegacyIdentityEntryAdoptedUnlisted`
- From: `Running`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Guards:
  - `composition_authoritative`
  - `unlisted`
  - `member_seated`
  - `observed_incarnation_current`
  - `legacy_adoption_verdict`
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Running`

### `AdoptLegacyIdentityEntryNameHeldByWorker`
- From: `Running`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Guards:
  - `composition_authoritative`
  - `member_seated`
  - `observed_incarnation_current`
  - `legacy_adoption_verdict`
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Running`

### `AdoptLegacyIdentityEntryRetireUnadopted`
- From: `Running`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Guards:
  - `composition_authoritative`
  - `member_seated`
  - `observed_incarnation_current`
  - `legacy_adoption_verdict`
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Running`

### `AdoptLegacyIdentityEntryNotAdoptable`
- From: `Running`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Guards:
  - `composition_authoritative`
  - `entry_free_name`
  - `member_seated`
  - `observed_incarnation_current`
  - `legacy_adoption_verdict`
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Running`

### `AdoptLegacyIdentityEntryStaleObservation`
- From: `Running`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Guards:
  - `composition_authoritative`
  - `member_seated`
  - `legacy_adoption_verdict`
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Running`

### `AdoptLegacyIdentityEntryNotSeated`
- From: `Running`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Guards:
  - `composition_authoritative`
  - `member_not_seated`
  - `legacy_adoption_verdict`
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Running`

### `AdoptLegacyIdentityEntryAlreadyAnEntry`
- From: `Running`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Guards:
  - `composition_authoritative`
  - `declared_entry`
  - `legacy_adoption_verdict`
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Running`

### `AdoptLegacyIdentityEntryOtherCustody`
- From: `Running`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Guards:
  - `composition_authoritative`
  - `other_custody_or_reserved_name`
  - `legacy_adoption_verdict`
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Running`

### `AdoptLegacyIdentityEntryNonAuthoritative`
- From: `Running`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Guards:
  - `composition_non_authoritative`
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Running`

### `AdoptLegacyIdentityEntryMobNotRunningStopped`
- From: `Stopped`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Stopped`

### `AdoptLegacyIdentityEntryMobNotRunningCompleted`
- From: `Completed`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Completed`

### `AdoptLegacyIdentityEntryMobNotRunningDestroyed`
- From: `Destroyed`
- On: `AdoptLegacyIdentityEntry`(agent_identity, generation, durable_identity_marker, own_identity_label, listed, intent_row)
- Emits: `LegacyIdentityEntryAdoptionResolved`
- To: `Destroyed`

### `ResolveAgentLaneMemberAdmissionAdmittedRunning`
- From: `Running`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `not_an_identity_entry`
  - `name_readable`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Running`

### `ResolveAgentLaneMemberAdmissionAdmittedStopped`
- From: `Stopped`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `not_an_identity_entry`
  - `name_readable`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Stopped`

### `ResolveAgentLaneMemberAdmissionAdmittedCompleted`
- From: `Completed`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `not_an_identity_entry`
  - `name_readable`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Completed`

### `ResolveAgentLaneMemberAdmissionAdmittedDestroyed`
- From: `Destroyed`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `not_an_identity_entry`
  - `name_readable`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Destroyed`

### `ResolveAgentLaneMemberAdmissionIdentityMemberRunning`
- From: `Running`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `identity_entry`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Running`

### `ResolveAgentLaneMemberAdmissionIdentityMemberStopped`
- From: `Stopped`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `identity_entry`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Stopped`

### `ResolveAgentLaneMemberAdmissionIdentityMemberCompleted`
- From: `Completed`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `identity_entry`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Completed`

### `ResolveAgentLaneMemberAdmissionIdentityMemberDestroyed`
- From: `Destroyed`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `identity_entry`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Destroyed`

### `ResolveAgentLaneMemberAdmissionUnreadableNameRunning`
- From: `Running`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `not_an_identity_entry`
  - `name_unreadable`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Running`

### `ResolveAgentLaneMemberAdmissionUnreadableNameStopped`
- From: `Stopped`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `not_an_identity_entry`
  - `name_unreadable`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Stopped`

### `ResolveAgentLaneMemberAdmissionUnreadableNameCompleted`
- From: `Completed`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `not_an_identity_entry`
  - `name_unreadable`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Completed`

### `ResolveAgentLaneMemberAdmissionUnreadableNameDestroyed`
- From: `Destroyed`
- On: `ResolveAgentLaneMemberAdmission`(agent_identity)
- Guards:
  - `not_an_identity_entry`
  - `name_unreadable`
- Emits: `AgentLaneMemberAdmissionResolved`
- To: `Destroyed`

### `DeclareIdentityEntryKept`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_kept`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntrySeatOwed`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_seat_owed`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryHostedOnFirstUse`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_hosted_on_first_use`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryAwaitHeldCreation`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_await_held_creation`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryPreparationPending`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_preparation_pending`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryRecordOnly`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_record_only`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryRuntimeModeRestamp`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_runtime_mode_restamp`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryRoleMigrate`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_role_migrate`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryRoleRotate`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_role_rotate`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryRoleMigrationHeld`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_role_migration_held`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryLifecycleInFlight`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_lifecycle_in_flight`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryRefusedNameHeldByWorker`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_refused_name_held_by_worker`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryRefusedHostAdopted`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_refused_host_adopted`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryRefusedNonAuthoritative`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `entry_of_the_declared_custody`
  - `name_not_reserved`
  - `verdict_refused_non_authoritative`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryRefusedNameOwnedByCreated`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `roster_custody`
  - `created_entry`
  - `name_not_reserved`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryRefusedNameTombstoned`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `name_tombstoned`
  - `name_readable`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryRefusedNameUnreadable`
- From: `Running`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Guards:
  - `name_unreadable`
- Emits: `IdentityEntryDeclared`
- To: `Running`

### `DeclareIdentityEntryMobNotRunningStopped`
- From: `Stopped`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Emits: `IdentityEntryDeclared`
- To: `Stopped`

### `DeclareIdentityEntryMobNotRunningCompleted`
- From: `Completed`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Emits: `IdentityEntryDeclared`
- To: `Completed`

### `DeclareIdentityEntryMobNotRunningDestroyed`
- From: `Destroyed`
- On: `DeclareIdentityEntry`(agent_identity, profile_name, runtime_mode, placement, held_creation, declared_migration_from, intent_managed, session_memory_only, resume_session_role, first_boot, created_custody, preparation_required, legacy_marker, legacy_label, legacy_generation)
- Emits: `IdentityEntryDeclared`
- To: `Destroyed`

### `SealDeclaredRosterSealed`
- From: `Running`
- On: `SealDeclaredRoster`(desired, intent_named)
- Guards:
  - `composition_authoritative`
  - `no_unlisted_entry_to_end`
- Emits: `DeclaredRosterSealed`
- To: `Running`

### `SealDeclaredRosterRefused`
- From: `Running`
- On: `SealDeclaredRoster`(desired, intent_named)
- Guards:
  - `composition_authoritative`
  - `unlisted_entry_to_end`
- Emits: `DeclaredRosterSealRefused`
- To: `Running`

### `SealDeclaredRosterNonAuthoritative`
- From: `Running`
- On: `SealDeclaredRoster`(desired, intent_named)
- Guards:
  - `composition_non_authoritative`
- Emits: `DeclaredRosterSealed`
- To: `Running`

### `SealDeclaredRosterMobNotRunningStopped`
- From: `Stopped`
- On: `SealDeclaredRoster`(desired, intent_named)
- Emits: `DeclaredRosterSealed`
- To: `Stopped`

### `SealDeclaredRosterMobNotRunningCompleted`
- From: `Completed`
- On: `SealDeclaredRoster`(desired, intent_named)
- Emits: `DeclaredRosterSealed`
- To: `Completed`

### `SealDeclaredRosterMobNotRunningDestroyed`
- From: `Destroyed`
- On: `SealDeclaredRoster`(desired, intent_named)
- Emits: `DeclaredRosterSealed`
- To: `Destroyed`

### `UnlistIdentityEntryRetiring`
- From: `Running`
- On: `UnlistIdentityEntry`(agent_identity)
- Guards:
  - `unlist_retiring`
- Emits: `IdentityEntryUnlisted`
- To: `Running`

### `UnlistIdentityEntryRemoved`
- From: `Running`
- On: `UnlistIdentityEntry`(agent_identity)
- Guards:
  - `unlist_removed`
- Emits: `IdentityEntryUnlisted`, `IdentityEnded`
- To: `Running`

### `UnlistIdentityEntryDeferred`
- From: `Running`
- On: `UnlistIdentityEntry`(agent_identity)
- Guards:
  - `unlist_deferred`
- Emits: `IdentityEntryUnlisted`
- To: `Running`

### `UnlistIdentityEntryNotADeclaredEntry`
- From: `Running`
- On: `UnlistIdentityEntry`(agent_identity)
- Guards:
  - `unlist_not_a_declared_entry`
- Emits: `IdentityEntryUnlisted`
- To: `Running`

### `UnlistIdentityEntryNonAuthoritative`
- From: `Running`
- On: `UnlistIdentityEntry`(agent_identity)
- Guards:
  - `unlist_non_authoritative`
- Emits: `IdentityEntryUnlisted`
- To: `Running`

### `UnlistIdentityEntryMobNotRunningStopped`
- From: `Stopped`
- On: `UnlistIdentityEntry`(agent_identity)
- Emits: `IdentityEntryUnlisted`
- To: `Stopped`

### `UnlistIdentityEntryMobNotRunningCompleted`
- From: `Completed`
- On: `UnlistIdentityEntry`(agent_identity)
- Emits: `IdentityEntryUnlisted`
- To: `Completed`

### `UnlistIdentityEntryMobNotRunningDestroyed`
- From: `Destroyed`
- On: `UnlistIdentityEntry`(agent_identity)
- Emits: `IdentityEntryUnlisted`
- To: `Destroyed`

### `RecoverIdentityEntryRetiringMarkedRunning`
- From: `Running`
- On: `RecoverIdentityEntryRetiring`(agent_identity, agent_runtime_id)
- Guards:
  - `replay_not_sealed`
  - `identity_runtime_matches`
  - `declared_entry`
- To: `Running`

### `RecoverIdentityEntryRetiringStaleRunning`
- From: `Running`
- On: `RecoverIdentityEntryRetiring`(agent_identity, agent_runtime_id)
- Guards:
  - `replay_not_sealed`
  - `not_the_seated_declared_entry`
- To: `Running`

### `ForgetArchivedSession`
- From: `Running`
- On: `ForgetArchivedSession`(agent_identity, session_id, reason)
- Guards:
  - `composition_authoritative`
  - `identity_unseated`
  - `record_names_session`
- Emits: `ArchivedSessionForgotten`
- To: `Running`

### `OpenDeclaredApplyOpened`
- From: `Running`
- On: `OpenDeclaredApply`()
- Guards:
  - `no_apply_open`
- Emits: `DeclaredApplyOpenResolved`
- To: `Running`

### `OpenDeclaredApplyBusy`
- From: `Running`
- On: `OpenDeclaredApply`()
- Guards:
  - `apply_open`
- Emits: `DeclaredApplyOpenResolved`
- To: `Running`

### `OpenDeclaredApplyMobNotRunningStopped`
- From: `Stopped`
- On: `OpenDeclaredApply`()
- Emits: `DeclaredApplyOpenResolved`
- To: `Stopped`

### `OpenDeclaredApplyMobNotRunningCompleted`
- From: `Completed`
- On: `OpenDeclaredApply`()
- Emits: `DeclaredApplyOpenResolved`
- To: `Completed`

### `OpenDeclaredApplyMobNotRunningDestroyed`
- From: `Destroyed`
- On: `OpenDeclaredApply`()
- Emits: `DeclaredApplyOpenResolved`
- To: `Destroyed`

### `CloseDeclaredApplyRunning`
- From: `Running`
- On: `CloseDeclaredApply`()
- To: `Running`

### `CloseDeclaredApplyStopped`
- From: `Stopped`
- On: `CloseDeclaredApply`()
- To: `Stopped`

### `CloseDeclaredApplyCompleted`
- From: `Completed`
- On: `CloseDeclaredApply`()
- To: `Completed`

### `CloseDeclaredApplyDestroyed`
- From: `Destroyed`
- On: `CloseDeclaredApply`()
- To: `Destroyed`

### `AdmitResetRunning`
- From: `Running`
- On: `AdmitReset`()
- Guards:
  - `explicit_resume_settled`
  - `adaptive_lifecycle_drained`
  - `remote_turn_pending_drained`
  - `remote_turn_committed_drained`
  - `remote_turn_resolved_drained`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
  - `placed_completion_reset_intent`
  - `placed_kickoff_pending_drained`
  - `placed_kickoff_resolved_drained`
- To: `Running`

### `AdmitResetStopped`
- From: `Stopped`
- On: `AdmitReset`()
- Guards:
  - `explicit_resume_settled`
  - `adaptive_lifecycle_drained`
  - `remote_turn_pending_drained`
  - `remote_turn_committed_drained`
  - `remote_turn_resolved_drained`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
  - `placed_completion_reset_intent`
  - `placed_kickoff_pending_drained`
  - `placed_kickoff_resolved_drained`
- To: `Stopped`

### `AdmitResetCompleted`
- From: `Completed`
- On: `AdmitReset`()
- Guards:
  - `explicit_resume_settled`
  - `adaptive_lifecycle_drained`
  - `remote_turn_pending_drained`
  - `remote_turn_committed_drained`
  - `remote_turn_resolved_drained`
  - `placed_completion_pending_drained`
  - `placed_completion_cancel_requested_drained`
  - `placed_completion_resolved_drained`
  - `placed_completion_reset_intent`
  - `placed_kickoff_pending_drained`
  - `placed_kickoff_resolved_drained`
- To: `Completed`

### `RecoverCreatedIdentityEntrySeatedRunning`
- From: `Running`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_present`
  - `member_seated_locally`
  - `no_declared_entry`
  - `name_readable`
  - `name_not_tombstoned`
  - `no_spawn_ladder`
- To: `Running`

### `RecoverCreatedIdentityEntrySeatedStopped`
- From: `Stopped`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_present`
  - `member_seated_locally`
  - `no_declared_entry`
  - `name_readable`
  - `name_not_tombstoned`
  - `no_spawn_ladder`
- To: `Stopped`

### `RecoverCreatedIdentityEntryRetiredRunning`
- From: `Running`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_present`
  - `no_member`
  - `no_declared_entry`
  - `name_readable`
  - `name_not_tombstoned`
  - `no_spawn_ladder`
- To: `Running`

### `RecoverCreatedIdentityEntryRetiredStopped`
- From: `Stopped`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_present`
  - `no_member`
  - `no_declared_entry`
  - `name_readable`
  - `name_not_tombstoned`
  - `no_spawn_ladder`
- To: `Stopped`

### `RecoverCreatedIdentityEntryPendingRunning`
- From: `Running`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_pending_preparation`
  - `no_member`
  - `no_declared_entry`
  - `name_readable`
  - `name_not_tombstoned`
  - `no_spawn_ladder`
- To: `Running`

### `RecoverCreatedIdentityEntryPendingStopped`
- From: `Stopped`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_pending_preparation`
  - `no_member`
  - `no_declared_entry`
  - `name_readable`
  - `name_not_tombstoned`
  - `no_spawn_ladder`
- To: `Stopped`

### `RecoverCreatedIdentityEntryTombstoneRunning`
- From: `Running`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_removed`
  - `no_member`
  - `name_readable`
  - `name_not_tombstoned`
  - `not_archiving`
  - `no_spawn_ladder`
- To: `Running`

### `RecoverCreatedIdentityEntryTombstoneStopped`
- From: `Stopped`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_removed`
  - `no_member`
  - `name_readable`
  - `name_not_tombstoned`
  - `not_archiving`
  - `no_spawn_ladder`
- To: `Stopped`

### `RecoverCreatedIdentityEntryUnreadableRunning`
- From: `Running`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_unreadable_or_contradicted`
- To: `Running`

### `RecoverCreatedIdentityEntryUnreadableStopped`
- From: `Stopped`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_unreadable_or_contradicted`
- To: `Stopped`

### `RecoverCreatedIdentityEntryRemovingRunning`
- From: `Running`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_removed`
  - `member_seated`
  - `entry_recorded`
  - `name_readable`
  - `name_not_tombstoned`
  - `no_spawn_ladder`
  - `no_archive_mark`
- To: `Running`

### `RecoverCreatedIdentityEntryRemovingStopped`
- From: `Stopped`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_removed`
  - `member_seated`
  - `entry_recorded`
  - `name_readable`
  - `name_not_tombstoned`
  - `no_spawn_ladder`
  - `no_archive_mark`
- To: `Stopped`

### `RecoverCreatedIdentityEntryArchivingRunning`
- From: `Running`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_archived`
  - `member_seated`
  - `store_owned_entry`
  - `name_readable`
  - `name_not_tombstoned`
  - `no_spawn_ladder`
  - `no_removal_mark`
- To: `Running`

### `RecoverCreatedIdentityEntryArchivingStopped`
- From: `Stopped`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_archived`
  - `member_seated`
  - `store_owned_entry`
  - `name_readable`
  - `name_not_tombstoned`
  - `no_spawn_ladder`
  - `no_removal_mark`
- To: `Stopped`

### `RecoverCreatedIdentityEntryArchivedRunning`
- From: `Running`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_archived`
  - `no_member`
  - `no_declared_entry`
  - `name_readable`
  - `name_not_tombstoned`
  - `not_removing`
  - `no_spawn_ladder`
- To: `Running`

### `RecoverCreatedIdentityEntryArchivedStopped`
- From: `Stopped`
- On: `RecoverCreatedIdentityEntry`(agent_identity, presence, last_session)
- Guards:
  - `replay_not_sealed`
  - `row_archived`
  - `no_member`
  - `no_declared_entry`
  - `name_readable`
  - `name_not_tombstoned`
  - `not_removing`
  - `no_spawn_ladder`
- To: `Stopped`

### `AdmitIdentityChangeAdmitted`
- From: `Running`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Guards:
  - `admission_admitted`
- Emits: `IdentityChangeAdmissionResolved`
- To: `Running`

### `AdmitIdentityChangeReplayed`
- From: `Running`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Guards:
  - `admission_replayed`
- Emits: `IdentityChangeAdmissionResolved`
- To: `Running`

### `AdmitIdentityChangeOperationReused`
- From: `Running`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Guards:
  - `admission_operation_reused`
- Emits: `IdentityChangeAdmissionResolved`
- To: `Running`

### `AdmitIdentityChangeNonAuthoritative`
- From: `Running`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Guards:
  - `admission_non_authoritative`
- Emits: `IdentityChangeAdmissionResolved`
- To: `Running`

### `AdmitIdentityChangeChangesHeld`
- From: `Running`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Guards:
  - `admission_changes_held`
- Emits: `IdentityChangeAdmissionResolved`
- To: `Running`

### `AdmitIdentityChangeDecisionUnbound`
- From: `Running`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Guards:
  - `admission_decision_unbound`
- Emits: `IdentityChangeAdmissionResolved`
- To: `Running`

### `AdmitIdentityChangeDecisionExpired`
- From: `Running`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Guards:
  - `admission_decision_expired`
- Emits: `IdentityChangeAdmissionResolved`
- To: `Running`

### `AdmitIdentityChangeImportedNotHostOperator`
- From: `Running`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Guards:
  - `admission_imported_not_host_operator`
- Emits: `IdentityChangeAdmissionResolved`
- To: `Running`

### `AdmitIdentityChangeGrantRevoked`
- From: `Running`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Guards:
  - `admission_grant_revoked`
- Emits: `IdentityChangeAdmissionResolved`
- To: `Running`

### `AdmitIdentityChangeStaleSpec`
- From: `Running`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Guards:
  - `admission_stale_spec`
- Emits: `IdentityChangeAdmissionResolved`
- To: `Running`

### `AdmitIdentityChangeMobNotRunningStopped`
- From: `Stopped`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Emits: `IdentityChangeAdmissionResolved`
- To: `Stopped`

### `AdmitIdentityChangeMobNotRunningCompleted`
- From: `Completed`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Emits: `IdentityChangeAdmissionResolved`
- To: `Completed`

### `AdmitIdentityChangeMobNotRunningDestroyed`
- From: `Destroyed`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Emits: `IdentityChangeAdmissionResolved`
- To: `Destroyed`

### `RecordCreatedIdentityEntryRecorded`
- From: `Running`
- On: `RecordCreatedIdentityEntry`(agent_identity, preparation_required, placement, held_creation)
- Guards:
  - `record_recorded`
- Emits: `CreatedIdentityEntryRecorded`
- To: `Running`

### `RecordCreatedIdentityEntryNameHeldByIdentity`
- From: `Running`
- On: `RecordCreatedIdentityEntry`(agent_identity, preparation_required, placement, held_creation)
- Guards:
  - `record_name_held_by_identity`
- Emits: `CreatedIdentityEntryRecorded`
- To: `Running`

### `RecordCreatedIdentityEntryNameHeldByWorker`
- From: `Running`
- On: `RecordCreatedIdentityEntry`(agent_identity, preparation_required, placement, held_creation)
- Guards:
  - `record_name_held_by_worker`
- Emits: `CreatedIdentityEntryRecorded`
- To: `Running`

### `RecordCreatedIdentityEntryNameTombstoned`
- From: `Running`
- On: `RecordCreatedIdentityEntry`(agent_identity, preparation_required, placement, held_creation)
- Guards:
  - `record_name_tombstoned`
- Emits: `CreatedIdentityEntryRecorded`
- To: `Running`

### `RecordCreatedIdentityEntryNameUnreadable`
- From: `Running`
- On: `RecordCreatedIdentityEntry`(agent_identity, preparation_required, placement, held_creation)
- Guards:
  - `record_name_unreadable`
- Emits: `CreatedIdentityEntryRecorded`
- To: `Running`

### `RecordCreatedIdentityEntryNonAuthoritative`
- From: `Running`
- On: `RecordCreatedIdentityEntry`(agent_identity, preparation_required, placement, held_creation)
- Guards:
  - `record_non_authoritative`
- Emits: `CreatedIdentityEntryRecorded`
- To: `Running`

### `RecordCreatedIdentityEntryChangesHeld`
- From: `Running`
- On: `RecordCreatedIdentityEntry`(agent_identity, preparation_required, placement, held_creation)
- Guards:
  - `record_changes_held`
- Emits: `CreatedIdentityEntryRecorded`
- To: `Running`

### `RecordCreatedIdentityEntryMobNotRunningStopped`
- From: `Stopped`
- On: `RecordCreatedIdentityEntry`(agent_identity, preparation_required, placement, held_creation)
- Emits: `CreatedIdentityEntryRecorded`
- To: `Stopped`

### `RecordCreatedIdentityEntryMobNotRunningCompleted`
- From: `Completed`
- On: `RecordCreatedIdentityEntry`(agent_identity, preparation_required, placement, held_creation)
- Emits: `CreatedIdentityEntryRecorded`
- To: `Completed`

### `RecordCreatedIdentityEntryMobNotRunningDestroyed`
- From: `Destroyed`
- On: `RecordCreatedIdentityEntry`(agent_identity, preparation_required, placement, held_creation)
- Emits: `CreatedIdentityEntryRecorded`
- To: `Destroyed`

### `SetIdentityChangesHeldRunning`
- From: `Running`
- On: `SetIdentityChangesHeld`(held)
- To: `Running`

### `SetIdentityChangesHeldStopped`
- From: `Stopped`
- On: `SetIdentityChangesHeld`(held)
- To: `Stopped`

### `SetIdentityChangesHeldCompleted`
- From: `Completed`
- On: `SetIdentityChangesHeld`(held)
- To: `Completed`

### `SetIdentityChangesHeldDestroyed`
- From: `Destroyed`
- On: `SetIdentityChangesHeld`(held)
- To: `Destroyed`

### `RemoveIdentityEntryRetiring`
- From: `Running`
- On: `RemoveIdentityEntry`(agent_identity)
- Guards:
  - `change_retiring`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `RemoveIdentityEntryRemoved`
- From: `Running`
- On: `RemoveIdentityEntry`(agent_identity)
- Guards:
  - `change_removed`
- Emits: `IdentityEntryChangeResolved`, `IdentityEnded`
- To: `Running`

### `RemoveIdentityEntryAlreadyRemoved`
- From: `Running`
- On: `RemoveIdentityEntry`(agent_identity)
- Guards:
  - `change_already_removed`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `RemoveIdentityEntryUnknown`
- From: `Running`
- On: `RemoveIdentityEntry`(agent_identity)
- Guards:
  - `change_unknown`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `RemoveIdentityEntryInFlight`
- From: `Running`
- On: `RemoveIdentityEntry`(agent_identity)
- Guards:
  - `change_in_flight`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `RemoveIdentityEntryNameUnreadable`
- From: `Running`
- On: `RemoveIdentityEntry`(agent_identity)
- Guards:
  - `change_name_unreadable`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `RemoveIdentityEntryNonAuthoritative`
- From: `Running`
- On: `RemoveIdentityEntry`(agent_identity)
- Guards:
  - `change_non_authoritative`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `RemoveIdentityEntryChangesHeld`
- From: `Running`
- On: `RemoveIdentityEntry`(agent_identity)
- Guards:
  - `change_changes_held`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `RemoveIdentityEntryMobNotRunningStopped`
- From: `Stopped`
- On: `RemoveIdentityEntry`(agent_identity)
- Emits: `IdentityEntryChangeResolved`
- To: `Stopped`

### `RemoveIdentityEntryMobNotRunningCompleted`
- From: `Completed`
- On: `RemoveIdentityEntry`(agent_identity)
- Emits: `IdentityEntryChangeResolved`
- To: `Completed`

### `RemoveIdentityEntryMobNotRunningDestroyed`
- From: `Destroyed`
- On: `RemoveIdentityEntry`(agent_identity)
- Emits: `IdentityEntryChangeResolved`
- To: `Destroyed`

### `ArchiveIdentityEntryArchiving`
- From: `Running`
- On: `ArchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_archiving`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `ArchiveIdentityEntryArchived`
- From: `Running`
- On: `ArchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_archived`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `ArchiveIdentityEntryAlreadyArchived`
- From: `Running`
- On: `ArchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_already_archived`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `ArchiveIdentityEntryOwnedByRoster`
- From: `Running`
- On: `ArchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_owned_by_roster`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `ArchiveIdentityEntryUnknown`
- From: `Running`
- On: `ArchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_unknown`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `ArchiveIdentityEntryInFlight`
- From: `Running`
- On: `ArchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_in_flight`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `ArchiveIdentityEntryNameUnreadable`
- From: `Running`
- On: `ArchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_name_unreadable`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `ArchiveIdentityEntryNonAuthoritative`
- From: `Running`
- On: `ArchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_non_authoritative`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `ArchiveIdentityEntryChangesHeld`
- From: `Running`
- On: `ArchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_changes_held`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `ArchiveIdentityEntryPreparationPending`
- From: `Running`
- On: `ArchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_preparation_pending`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `ArchiveIdentityEntryMobNotRunningStopped`
- From: `Stopped`
- On: `ArchiveIdentityEntry`(agent_identity)
- Emits: `IdentityEntryChangeResolved`
- To: `Stopped`

### `ArchiveIdentityEntryMobNotRunningCompleted`
- From: `Completed`
- On: `ArchiveIdentityEntry`(agent_identity)
- Emits: `IdentityEntryChangeResolved`
- To: `Completed`

### `ArchiveIdentityEntryMobNotRunningDestroyed`
- From: `Destroyed`
- On: `ArchiveIdentityEntry`(agent_identity)
- Emits: `IdentityEntryChangeResolved`
- To: `Destroyed`

### `UnarchiveIdentityEntryRestored`
- From: `Running`
- On: `UnarchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_restored`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `UnarchiveIdentityEntryNotArchived`
- From: `Running`
- On: `UnarchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_not_archived`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `UnarchiveIdentityEntryOwnedByRoster`
- From: `Running`
- On: `UnarchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_owned_by_roster`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `UnarchiveIdentityEntryUnknown`
- From: `Running`
- On: `UnarchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_unknown`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `UnarchiveIdentityEntryInFlight`
- From: `Running`
- On: `UnarchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_in_flight`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `UnarchiveIdentityEntryNameUnreadable`
- From: `Running`
- On: `UnarchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_name_unreadable`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `UnarchiveIdentityEntryNonAuthoritative`
- From: `Running`
- On: `UnarchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_non_authoritative`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `UnarchiveIdentityEntryChangesHeld`
- From: `Running`
- On: `UnarchiveIdentityEntry`(agent_identity)
- Guards:
  - `change_changes_held`
- Emits: `IdentityEntryChangeResolved`
- To: `Running`

### `UnarchiveIdentityEntryMobNotRunningStopped`
- From: `Stopped`
- On: `UnarchiveIdentityEntry`(agent_identity)
- Emits: `IdentityEntryChangeResolved`
- To: `Stopped`

### `UnarchiveIdentityEntryMobNotRunningCompleted`
- From: `Completed`
- On: `UnarchiveIdentityEntry`(agent_identity)
- Emits: `IdentityEntryChangeResolved`
- To: `Completed`

### `UnarchiveIdentityEntryMobNotRunningDestroyed`
- From: `Destroyed`
- On: `UnarchiveIdentityEntry`(agent_identity)
- Emits: `IdentityEntryChangeResolved`
- To: `Destroyed`

### `BeginPreparationConstructionHeld`
- From: `Running`
- On: `BeginPreparationConstruction`(agent_identity, attempt, constructed)
- Guards:
  - `construction_held`
- Emits: `PreparationConstructionResolved`
- To: `Running`

### `BeginPreparationConstructionNotPending`
- From: `Running`
- On: `BeginPreparationConstruction`(agent_identity, attempt, constructed)
- Guards:
  - `construction_not_pending`
- Emits: `PreparationConstructionResolved`
- To: `Running`

### `BeginPreparationConstructionNotConstructed`
- From: `Running`
- On: `BeginPreparationConstruction`(agent_identity, attempt, constructed)
- Guards:
  - `construction_not_constructed`
- Emits: `PreparationConstructionResolved`
- To: `Running`

### `BeginPreparationConstructionConstructionOpen`
- From: `Running`
- On: `BeginPreparationConstruction`(agent_identity, attempt, constructed)
- Guards:
  - `construction_construction_open`
- Emits: `PreparationConstructionResolved`
- To: `Running`

### `BeginPreparationConstructionNonAuthoritative`
- From: `Running`
- On: `BeginPreparationConstruction`(agent_identity, attempt, constructed)
- Guards:
  - `construction_non_authoritative`
- Emits: `PreparationConstructionResolved`
- To: `Running`

### `BeginPreparationConstructionMobNotRunningStopped`
- From: `Stopped`
- On: `BeginPreparationConstruction`(agent_identity, attempt, constructed)
- Emits: `PreparationConstructionResolved`
- To: `Stopped`

### `BeginPreparationConstructionMobNotRunningCompleted`
- From: `Completed`
- On: `BeginPreparationConstruction`(agent_identity, attempt, constructed)
- Emits: `PreparationConstructionResolved`
- To: `Completed`

### `BeginPreparationConstructionMobNotRunningDestroyed`
- From: `Destroyed`
- On: `BeginPreparationConstruction`(agent_identity, attempt, constructed)
- Emits: `PreparationConstructionResolved`
- To: `Destroyed`

### `SettleHostPreparationSeat`
- From: `Running`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Guards:
  - `settle_seat`
- Emits: `PreparationSettleResolved`
- To: `Running`

### `SettleHostPreparationActivationAccepted`
- From: `Running`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Guards:
  - `settle_activation_accepted`
- Emits: `PreparationSettleResolved`
- To: `Running`

### `SettleHostPreparationNotPending`
- From: `Running`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Guards:
  - `settle_not_pending`
- Emits: `PreparationSettleResolved`
- To: `Running`

### `SettleHostPreparationConstructionRequired`
- From: `Running`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Guards:
  - `settle_construction_required`
- Emits: `PreparationSettleResolved`
- To: `Running`

### `SettleHostPreparationConstructionOpen`
- From: `Running`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Guards:
  - `settle_construction_open`
- Emits: `PreparationSettleResolved`
- To: `Running`

### `SettleHostPreparationStaleAttempt`
- From: `Running`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Guards:
  - `settle_stale_attempt`
- Emits: `PreparationSettleResolved`
- To: `Running`

### `SettleHostPreparationExpired`
- From: `Running`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Guards:
  - `settle_expired`
- Emits: `PreparationSettleResolved`
- To: `Running`

### `SettleHostPreparationMismatch`
- From: `Running`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Guards:
  - `settle_mismatch`
- Emits: `PreparationSettleResolved`
- To: `Running`

### `SettleHostPreparationActivationPending`
- From: `Running`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Guards:
  - `settle_activation_pending`
- Emits: `PreparationSettleResolved`
- To: `Running`

### `SettleHostPreparationNonAuthoritative`
- From: `Running`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Guards:
  - `settle_non_authoritative`
- Emits: `PreparationSettleResolved`
- To: `Running`

### `SettleHostPreparationMobNotRunningStopped`
- From: `Stopped`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Emits: `PreparationSettleResolved`
- To: `Stopped`

### `SettleHostPreparationMobNotRunningCompleted`
- From: `Completed`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Emits: `PreparationSettleResolved`
- To: `Completed`

### `SettleHostPreparationMobNotRunningDestroyed`
- From: `Destroyed`
- On: `SettleHostPreparation`(agent_identity, attempt, constructed, before_deadline, binding_matches)
- Emits: `PreparationSettleResolved`
- To: `Destroyed`

### `EndPreparationConstructionEndedRunning`
- From: `Running`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_ended`
- Emits: `PreparationConstructionEnded`
- To: `Running`

### `EndPreparationConstructionEndedStopped`
- From: `Stopped`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_ended`
- Emits: `PreparationConstructionEnded`
- To: `Stopped`

### `EndPreparationConstructionEndedCompleted`
- From: `Completed`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_ended`
- Emits: `PreparationConstructionEnded`
- To: `Completed`

### `EndPreparationConstructionEndedDestroyed`
- From: `Destroyed`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_ended`
- Emits: `PreparationConstructionEnded`
- To: `Destroyed`

### `EndPreparationConstructionNotOpenRunning`
- From: `Running`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_not_open`
- Emits: `PreparationConstructionEnded`
- To: `Running`

### `EndPreparationConstructionNotOpenStopped`
- From: `Stopped`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_not_open`
- Emits: `PreparationConstructionEnded`
- To: `Stopped`

### `EndPreparationConstructionNotOpenCompleted`
- From: `Completed`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_not_open`
- Emits: `PreparationConstructionEnded`
- To: `Completed`

### `EndPreparationConstructionNotOpenDestroyed`
- From: `Destroyed`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_not_open`
- Emits: `PreparationConstructionEnded`
- To: `Destroyed`

### `EndPreparationConstructionActivationPendingRunning`
- From: `Running`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_activation_pending`
- Emits: `PreparationConstructionEnded`
- To: `Running`

### `EndPreparationConstructionActivationPendingStopped`
- From: `Stopped`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_activation_pending`
- Emits: `PreparationConstructionEnded`
- To: `Stopped`

### `EndPreparationConstructionActivationPendingCompleted`
- From: `Completed`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_activation_pending`
- Emits: `PreparationConstructionEnded`
- To: `Completed`

### `EndPreparationConstructionActivationPendingDestroyed`
- From: `Destroyed`
- On: `EndPreparationConstruction`(agent_identity, attempt, end)
- Guards:
  - `end_activation_pending`
- Emits: `PreparationConstructionEnded`
- To: `Destroyed`

### `SetOperatorInstructionBodyTooLargeRunning`
- From: `Running`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_too_large`
- Emits: `OperatorInstructionRefused`
- To: `Running`

### `SetOperatorInstructionBodyTooLargeStopped`
- From: `Stopped`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_too_large`
- Emits: `OperatorInstructionRefused`
- To: `Stopped`

### `SetOperatorInstructionSlotLimitExceededRunning`
- From: `Running`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `slot_new`
  - `slot_limit_reached`
- Emits: `OperatorInstructionRefused`
- To: `Running`

### `SetOperatorInstructionSlotLimitExceededStopped`
- From: `Stopped`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `slot_new`
  - `slot_limit_reached`
- Emits: `OperatorInstructionRefused`
- To: `Stopped`

### `SetOperatorInstructionNewOverBudgetRunning`
- From: `Running`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `slot_new`
  - `slot_room`
  - `over_budget`
- Emits: `OperatorInstructionRefused`
- To: `Running`

### `SetOperatorInstructionNewOverBudgetStopped`
- From: `Stopped`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `slot_new`
  - `slot_room`
  - `over_budget`
- Emits: `OperatorInstructionRefused`
- To: `Stopped`

### `SetOperatorInstructionNewRunning`
- From: `Running`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `slot_new`
  - `slot_room`
  - `within_budget`
- Emits: `OperatorInstructionCommitted`
- To: `Running`

### `SetOperatorInstructionNewStopped`
- From: `Stopped`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `slot_new`
  - `slot_room`
  - `within_budget`
- Emits: `OperatorInstructionCommitted`
- To: `Stopped`

### `SetOperatorInstructionStaleRunning`
- From: `Running`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_below_current`
- Emits: `OperatorInstructionRefused`
- To: `Running`

### `SetOperatorInstructionStaleStopped`
- From: `Stopped`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_below_current`
- Emits: `OperatorInstructionRefused`
- To: `Stopped`

### `SetOperatorInstructionDuplicateRunning`
- From: `Running`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_not_below_current`
  - `revision_is_current`
  - `same_activation`
- Emits: `OperatorInstructionDuplicate`
- To: `Running`

### `SetOperatorInstructionDuplicateStopped`
- From: `Stopped`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_not_below_current`
  - `revision_is_current`
  - `same_activation`
- Emits: `OperatorInstructionDuplicate`
- To: `Stopped`

### `SetOperatorInstructionConflictRunning`
- From: `Running`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_not_below_current`
  - `revision_is_current`
  - `other_content`
- Emits: `OperatorInstructionRefused`
- To: `Running`

### `SetOperatorInstructionConflictStopped`
- From: `Stopped`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_not_below_current`
  - `revision_is_current`
  - `other_content`
- Emits: `OperatorInstructionRefused`
- To: `Stopped`

### `SetOperatorInstructionAdvanceSlotLimitExceededRunning`
- From: `Running`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_not_below_current`
  - `revision_advances`
  - `slot_limit_reached`
- Emits: `OperatorInstructionRefused`
- To: `Running`

### `SetOperatorInstructionAdvanceSlotLimitExceededStopped`
- From: `Stopped`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_not_below_current`
  - `revision_advances`
  - `slot_limit_reached`
- Emits: `OperatorInstructionRefused`
- To: `Stopped`

### `SetOperatorInstructionAdvanceOverBudgetRunning`
- From: `Running`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_not_below_current`
  - `revision_advances`
  - `slot_room`
  - `over_budget`
- Emits: `OperatorInstructionRefused`
- To: `Running`

### `SetOperatorInstructionAdvanceOverBudgetStopped`
- From: `Stopped`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_not_below_current`
  - `revision_advances`
  - `slot_room`
  - `over_budget`
- Emits: `OperatorInstructionRefused`
- To: `Stopped`

### `SetOperatorInstructionAdvanceRunning`
- From: `Running`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_not_below_current`
  - `revision_advances`
  - `slot_room`
  - `within_budget`
- Emits: `OperatorInstructionCommitted`
- To: `Running`

### `SetOperatorInstructionAdvanceStopped`
- From: `Stopped`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Guards:
  - `write_well_formed`
  - `body_within_limit`
  - `revision_not_below_current`
  - `revision_advances`
  - `slot_room`
  - `within_budget`
- Emits: `OperatorInstructionCommitted`
- To: `Stopped`

### `SetOperatorInstructionTerminalCompleted`
- From: `Completed`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Emits: `OperatorInstructionRefused`
- To: `Completed`

### `SetOperatorInstructionTerminalDestroyed`
- From: `Destroyed`
- On: `SetOperatorInstruction`(slot, revision, digest, body_bytes, target_kind, target_profile, target_member)
- Emits: `OperatorInstructionRefused`
- To: `Destroyed`

### `RevokeOperatorInstructionUnknownSlotRunning`
- From: `Running`
- On: `RevokeOperatorInstruction`(slot, revision)
- Guards:
  - `revision_positive`
  - `slot_unknown`
- Emits: `OperatorInstructionRefused`
- To: `Running`

### `RevokeOperatorInstructionUnknownSlotStopped`
- From: `Stopped`
- On: `RevokeOperatorInstruction`(slot, revision)
- Guards:
  - `revision_positive`
  - `slot_unknown`
- Emits: `OperatorInstructionRefused`
- To: `Stopped`

### `RevokeOperatorInstructionStaleRunning`
- From: `Running`
- On: `RevokeOperatorInstruction`(slot, revision)
- Guards:
  - `revision_positive`
  - `revision_below_current`
- Emits: `OperatorInstructionRefused`
- To: `Running`

### `RevokeOperatorInstructionStaleStopped`
- From: `Stopped`
- On: `RevokeOperatorInstruction`(slot, revision)
- Guards:
  - `revision_positive`
  - `revision_below_current`
- Emits: `OperatorInstructionRefused`
- To: `Stopped`

### `RevokeOperatorInstructionDuplicateRunning`
- From: `Running`
- On: `RevokeOperatorInstruction`(slot, revision)
- Guards:
  - `revision_positive`
  - `revision_not_below_current`
  - `revision_is_current`
  - `already_revoked`
- Emits: `OperatorInstructionDuplicate`
- To: `Running`

### `RevokeOperatorInstructionDuplicateStopped`
- From: `Stopped`
- On: `RevokeOperatorInstruction`(slot, revision)
- Guards:
  - `revision_positive`
  - `revision_not_below_current`
  - `revision_is_current`
  - `already_revoked`
- Emits: `OperatorInstructionDuplicate`
- To: `Stopped`

### `RevokeOperatorInstructionConflictRunning`
- From: `Running`
- On: `RevokeOperatorInstruction`(slot, revision)
- Guards:
  - `revision_positive`
  - `revision_not_below_current`
  - `revision_is_current`
  - `revision_active`
- Emits: `OperatorInstructionRefused`
- To: `Running`

### `RevokeOperatorInstructionConflictStopped`
- From: `Stopped`
- On: `RevokeOperatorInstruction`(slot, revision)
- Guards:
  - `revision_positive`
  - `revision_not_below_current`
  - `revision_is_current`
  - `revision_active`
- Emits: `OperatorInstructionRefused`
- To: `Stopped`

### `RevokeOperatorInstructionAdvanceRunning`
- From: `Running`
- On: `RevokeOperatorInstruction`(slot, revision)
- Guards:
  - `revision_positive`
  - `revision_not_below_current`
  - `revision_advances`
- Emits: `OperatorInstructionCommitted`
- To: `Running`

### `RevokeOperatorInstructionAdvanceStopped`
- From: `Stopped`
- On: `RevokeOperatorInstruction`(slot, revision)
- Guards:
  - `revision_positive`
  - `revision_not_below_current`
  - `revision_advances`
- Emits: `OperatorInstructionCommitted`
- To: `Stopped`

### `RevokeOperatorInstructionTerminalCompleted`
- From: `Completed`
- On: `RevokeOperatorInstruction`(slot, revision)
- Emits: `OperatorInstructionRefused`
- To: `Completed`

### `RevokeOperatorInstructionTerminalDestroyed`
- From: `Destroyed`
- On: `RevokeOperatorInstruction`(slot, revision)
- Emits: `OperatorInstructionRefused`
- To: `Destroyed`

### `RecoverOperatorInstructionAppliedRunning`
- From: `Running`
- On: `RecoverOperatorInstruction`(slot, revision, effect, digest, body_bytes, target_kind, target_profile, target_member, generation)
- Guards:
  - `generation_advances`
- To: `Running`

### `RecoverOperatorInstructionAppliedStopped`
- From: `Stopped`
- On: `RecoverOperatorInstruction`(slot, revision, effect, digest, body_bytes, target_kind, target_profile, target_member, generation)
- Guards:
  - `generation_advances`
- To: `Stopped`

### `RecoverOperatorInstructionAppliedCompleted`
- From: `Completed`
- On: `RecoverOperatorInstruction`(slot, revision, effect, digest, body_bytes, target_kind, target_profile, target_member, generation)
- Guards:
  - `generation_advances`
- To: `Completed`

### `RecoverOperatorInstructionStaleRunning`
- From: `Running`
- On: `RecoverOperatorInstruction`(slot, revision, effect, digest, body_bytes, target_kind, target_profile, target_member, generation)
- Guards:
  - `generation_not_above_current`
- To: `Running`

### `RecoverOperatorInstructionStaleStopped`
- From: `Stopped`
- On: `RecoverOperatorInstruction`(slot, revision, effect, digest, body_bytes, target_kind, target_profile, target_member, generation)
- Guards:
  - `generation_not_above_current`
- To: `Stopped`

### `RecoverOperatorInstructionStaleCompleted`
- From: `Completed`
- On: `RecoverOperatorInstruction`(slot, revision, effect, digest, body_bytes, target_kind, target_profile, target_member, generation)
- Guards:
  - `generation_not_above_current`
- To: `Completed`

### `RecoverOperatorInstructionGenerationHighwaterRaised`
- From: `Running`
- On: `RecoverOperatorInstructionGenerationHighwater`(generation)
- Guards:
  - `recovery_window_open`
  - `generation_advances`
- To: `Running`

### `RecoverOperatorInstructionGenerationHighwaterKept`
- From: `Running`
- On: `RecoverOperatorInstructionGenerationHighwater`(generation)
- Guards:
  - `recovery_window_open`
  - `generation_not_above_current`
- To: `Running`

### `PrepareMemberInstructionDeliveryNotOwedRunning`
- From: `Running`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `not_owed`
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Running`

### `PrepareMemberInstructionDeliveryNotOwedStopped`
- From: `Stopped`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `not_owed`
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Stopped`

### `PrepareMemberInstructionDeliveryUnbornRunning`
- From: `Running`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `owed`
  - `seat_session_unborn`
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Running`

### `PrepareMemberInstructionDeliveryUnbornStopped`
- From: `Stopped`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `owed`
  - `seat_session_unborn`
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Stopped`

### `PrepareMemberInstructionDeliveryUnboundRunning`
- From: `Running`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `owed`
  - `seat_session_born`
  - `session_unbound`
  - `member_not_retiring`
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Running`

### `PrepareMemberInstructionDeliveryUnboundStopped`
- From: `Stopped`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `owed`
  - `seat_session_born`
  - `session_unbound`
  - `member_not_retiring`
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Stopped`

### `PrepareMemberInstructionDeliveryRetiringRunning`
- From: `Running`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `owed`
  - `seat_session_born`
  - `member_retiring`
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Running`

### `PrepareMemberInstructionDeliveryRetiringStopped`
- From: `Stopped`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `owed`
  - `seat_session_born`
  - `member_retiring`
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Stopped`

### `PrepareMemberInstructionDeliveryDeliverRunning`
- From: `Running`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `owed`
  - `seat_session_born`
  - `session_bound`
  - `member_not_retiring`
  - `spawn_settled`
- Emits: `MemberInstructionDeliveryPrepared`
- To: `Running`

### `PrepareMemberInstructionDeliveryDeliverStopped`
- From: `Stopped`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `owed`
  - `seat_session_born`
  - `session_bound`
  - `member_not_retiring`
  - `spawn_settled`
- Emits: `MemberInstructionDeliveryPrepared`
- To: `Stopped`

### `PrepareMemberInstructionDeliverySpawningRunning`
- From: `Running`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `owed`
  - `seat_session_born`
  - `session_bound`
  - `member_not_retiring`
  - `spawn_in_flight`
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Running`

### `PrepareMemberInstructionDeliverySpawningStopped`
- From: `Stopped`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Guards:
  - `owed`
  - `seat_session_born`
  - `session_bound`
  - `member_not_retiring`
  - `spawn_in_flight`
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Stopped`

### `PrepareMemberInstructionDeliveryMobNotRunningCompleted`
- From: `Completed`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Completed`

### `PrepareMemberInstructionDeliveryMobNotRunningDestroyed`
- From: `Destroyed`
- On: `PrepareMemberInstructionDelivery`(agent_identity)
- Emits: `MemberInstructionDeliveryDeferred`
- To: `Destroyed`

### `BindMemberInstructionAttemptRunning`
- From: `Running`
- On: `BindMemberInstructionAttempt`(agent_identity, attempt)
- Guards:
  - `owed`
  - `bound`
  - `identified`
- To: `Running`

### `BindMemberInstructionAttemptStopped`
- From: `Stopped`
- On: `BindMemberInstructionAttempt`(agent_identity, attempt)
- Guards:
  - `owed`
  - `bound`
  - `identified`
- To: `Stopped`

### `AuthorizeMemberInstructionFeedbackCurrentRunning`
- From: `Running`
- On: `AuthorizeMemberInstructionFeedback`(agent_identity, attempt, session_id, generation, mob_id, authority_mob_id, agent_runtime_id, member_generation, fence_token, host_id, binding_generation)
- Guards:
  - `current`
- Emits: `MemberInstructionFeedbackAuthorized`
- To: `Running`

### `AuthorizeMemberInstructionFeedbackCurrentStopped`
- From: `Stopped`
- On: `AuthorizeMemberInstructionFeedback`(agent_identity, attempt, session_id, generation, mob_id, authority_mob_id, agent_runtime_id, member_generation, fence_token, host_id, binding_generation)
- Guards:
  - `current`
- Emits: `MemberInstructionFeedbackAuthorized`
- To: `Stopped`

### `AuthorizeMemberInstructionFeedbackCurrentCompleted`
- From: `Completed`
- On: `AuthorizeMemberInstructionFeedback`(agent_identity, attempt, session_id, generation, mob_id, authority_mob_id, agent_runtime_id, member_generation, fence_token, host_id, binding_generation)
- Guards:
  - `current`
- Emits: `MemberInstructionFeedbackAuthorized`
- To: `Completed`

### `AuthorizeMemberInstructionFeedbackCurrentDestroyed`
- From: `Destroyed`
- On: `AuthorizeMemberInstructionFeedback`(agent_identity, attempt, session_id, generation, mob_id, authority_mob_id, agent_runtime_id, member_generation, fence_token, host_id, binding_generation)
- Guards:
  - `current`
- Emits: `MemberInstructionFeedbackAuthorized`
- To: `Destroyed`

### `AuthorizeMemberInstructionFeedbackStaleRunning`
- From: `Running`
- On: `AuthorizeMemberInstructionFeedback`(agent_identity, attempt, session_id, generation, mob_id, authority_mob_id, agent_runtime_id, member_generation, fence_token, host_id, binding_generation)
- Guards:
  - `stale`
- To: `Running`

### `AuthorizeMemberInstructionFeedbackStaleStopped`
- From: `Stopped`
- On: `AuthorizeMemberInstructionFeedback`(agent_identity, attempt, session_id, generation, mob_id, authority_mob_id, agent_runtime_id, member_generation, fence_token, host_id, binding_generation)
- Guards:
  - `stale`
- To: `Stopped`

### `AuthorizeMemberInstructionFeedbackStaleCompleted`
- From: `Completed`
- On: `AuthorizeMemberInstructionFeedback`(agent_identity, attempt, session_id, generation, mob_id, authority_mob_id, agent_runtime_id, member_generation, fence_token, host_id, binding_generation)
- Guards:
  - `stale`
- To: `Completed`

### `AuthorizeMemberInstructionFeedbackStaleDestroyed`
- From: `Destroyed`
- On: `AuthorizeMemberInstructionFeedback`(agent_identity, attempt, session_id, generation, mob_id, authority_mob_id, agent_runtime_id, member_generation, fence_token, host_id, binding_generation)
- Guards:
  - `stale`
- To: `Destroyed`

### `RecordMemberInstructionTargetNotOwedRunning`
- From: `Running`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `not_owed`
- To: `Running`

### `RecordMemberInstructionTargetNotOwedStopped`
- From: `Stopped`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `not_owed`
- To: `Stopped`

### `RecordMemberInstructionTargetNotOwedCompleted`
- From: `Completed`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `not_owed`
- To: `Completed`

### `RecordMemberInstructionTargetNotOwedDestroyed`
- From: `Destroyed`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `not_owed`
- To: `Destroyed`

### `RecordMemberInstructionTargetStaleSessionRunning`
- From: `Running`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_not_bound`
- To: `Running`

### `RecordMemberInstructionTargetStaleSessionStopped`
- From: `Stopped`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_not_bound`
- To: `Stopped`

### `RecordMemberInstructionTargetStaleSessionCompleted`
- From: `Completed`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_not_bound`
- To: `Completed`

### `RecordMemberInstructionTargetStaleSessionDestroyed`
- From: `Destroyed`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_not_bound`
- To: `Destroyed`

### `RecordMemberInstructionTargetSupersededRunning`
- From: `Running`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `below_owed`
- To: `Running`

### `RecordMemberInstructionTargetSupersededStopped`
- From: `Stopped`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `below_owed`
- To: `Stopped`

### `RecordMemberInstructionTargetSupersededCompleted`
- From: `Completed`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `below_owed`
- To: `Completed`

### `RecordMemberInstructionTargetSupersededDestroyed`
- From: `Destroyed`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `below_owed`
- To: `Destroyed`

### `RecordMemberInstructionTargetCurrentRunning`
- From: `Running`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
  - `minted`
- Emits: `MemberInstructionTargetRecorded`
- To: `Running`

### `RecordMemberInstructionTargetCurrentStopped`
- From: `Stopped`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
  - `minted`
- Emits: `MemberInstructionTargetRecorded`
- To: `Stopped`

### `RecordMemberInstructionTargetCurrentCompleted`
- From: `Completed`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
  - `minted`
- Emits: `MemberInstructionTargetRecorded`
- To: `Completed`

### `RecordMemberInstructionTargetCurrentDestroyed`
- From: `Destroyed`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
  - `minted`
- Emits: `MemberInstructionTargetRecorded`
- To: `Destroyed`

### `RecordMemberInstructionTargetUnmintedRunning`
- From: `Running`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
  - `not_minted`
- To: `Running`

### `RecordMemberInstructionTargetUnmintedStopped`
- From: `Stopped`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
  - `not_minted`
- To: `Stopped`

### `RecordMemberInstructionTargetUnmintedCompleted`
- From: `Completed`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
  - `not_minted`
- To: `Completed`

### `RecordMemberInstructionTargetUnmintedDestroyed`
- From: `Destroyed`
- On: `RecordMemberInstructionTarget`(agent_identity, session_id, generation)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
  - `not_minted`
- To: `Destroyed`

### `RefuseMemberInstructionTargetNotOwedRunning`
- From: `Running`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `not_owed`
- To: `Running`

### `RefuseMemberInstructionTargetNotOwedStopped`
- From: `Stopped`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `not_owed`
- To: `Stopped`

### `RefuseMemberInstructionTargetNotOwedCompleted`
- From: `Completed`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `not_owed`
- To: `Completed`

### `RefuseMemberInstructionTargetNotOwedDestroyed`
- From: `Destroyed`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `not_owed`
- To: `Destroyed`

### `RefuseMemberInstructionTargetStaleSessionRunning`
- From: `Running`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_not_bound`
- To: `Running`

### `RefuseMemberInstructionTargetStaleSessionStopped`
- From: `Stopped`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_not_bound`
- To: `Stopped`

### `RefuseMemberInstructionTargetStaleSessionCompleted`
- From: `Completed`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_not_bound`
- To: `Completed`

### `RefuseMemberInstructionTargetStaleSessionDestroyed`
- From: `Destroyed`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_not_bound`
- To: `Destroyed`

### `RefuseMemberInstructionTargetSupersededRunning`
- From: `Running`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_bound`
  - `below_owed`
- To: `Running`

### `RefuseMemberInstructionTargetSupersededStopped`
- From: `Stopped`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_bound`
  - `below_owed`
- To: `Stopped`

### `RefuseMemberInstructionTargetSupersededCompleted`
- From: `Completed`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_bound`
  - `below_owed`
- To: `Completed`

### `RefuseMemberInstructionTargetSupersededDestroyed`
- From: `Destroyed`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_bound`
  - `below_owed`
- To: `Destroyed`

### `RefuseMemberInstructionTargetBlockedRunning`
- From: `Running`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
- Emits: `MemberInstructionTargetBlocked`
- To: `Running`

### `RefuseMemberInstructionTargetBlockedStopped`
- From: `Stopped`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
- Emits: `MemberInstructionTargetBlocked`
- To: `Stopped`

### `RefuseMemberInstructionTargetBlockedCompleted`
- From: `Completed`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
- Emits: `MemberInstructionTargetBlocked`
- To: `Completed`

### `RefuseMemberInstructionTargetBlockedDestroyed`
- From: `Destroyed`
- On: `RefuseMemberInstructionTarget`(agent_identity, session_id, generation, block)
- Guards:
  - `owed`
  - `session_bound`
  - `covers_owed`
- Emits: `MemberInstructionTargetBlocked`
- To: `Destroyed`

### `ResolveMemberInstructionReleaseAuthorizedRunning`
- From: `Running`
- On: `ResolveMemberInstructionRelease`(agent_identity, session_id, disposal)
- Guards:
  - `host_keeps_session`
  - `session_is_the_members`
  - `snapshot_held`
- Emits: `MemberInstructionReleaseAuthorized`
- To: `Running`

### `ResolveMemberInstructionReleaseAuthorizedStopped`
- From: `Stopped`
- On: `ResolveMemberInstructionRelease`(agent_identity, session_id, disposal)
- Guards:
  - `host_keeps_session`
  - `session_is_the_members`
  - `snapshot_held`
- Emits: `MemberInstructionReleaseAuthorized`
- To: `Stopped`

### `ResolveMemberInstructionReleaseAuthorizedCompleted`
- From: `Completed`
- On: `ResolveMemberInstructionRelease`(agent_identity, session_id, disposal)
- Guards:
  - `host_keeps_session`
  - `session_is_the_members`
  - `snapshot_held`
- Emits: `MemberInstructionReleaseAuthorized`
- To: `Completed`

### `ResolveMemberInstructionReleaseAuthorizedDestroyed`
- From: `Destroyed`
- On: `ResolveMemberInstructionRelease`(agent_identity, session_id, disposal)
- Guards:
  - `host_keeps_session`
  - `session_is_the_members`
  - `snapshot_held`
- Emits: `MemberInstructionReleaseAuthorized`
- To: `Destroyed`

### `ResolveMemberInstructionReleaseNotNeededRunning`
- From: `Running`
- On: `ResolveMemberInstructionRelease`(agent_identity, session_id, disposal)
- Guards:
  - `no_release`
- Emits: `MemberInstructionReleaseNotNeeded`
- To: `Running`

### `ResolveMemberInstructionReleaseNotNeededStopped`
- From: `Stopped`
- On: `ResolveMemberInstructionRelease`(agent_identity, session_id, disposal)
- Guards:
  - `no_release`
- Emits: `MemberInstructionReleaseNotNeeded`
- To: `Stopped`

### `ResolveMemberInstructionReleaseNotNeededCompleted`
- From: `Completed`
- On: `ResolveMemberInstructionRelease`(agent_identity, session_id, disposal)
- Guards:
  - `no_release`
- Emits: `MemberInstructionReleaseNotNeeded`
- To: `Completed`

### `ResolveMemberInstructionReleaseNotNeededDestroyed`
- From: `Destroyed`
- On: `ResolveMemberInstructionRelease`(agent_identity, session_id, disposal)
- Guards:
  - `no_release`
- Emits: `MemberInstructionReleaseNotNeeded`
- To: `Destroyed`

### `RecordMemberCustodyUnrestoredSeatedRunning`
- From: `Running`
- On: `RecordMemberCustodyUnrestored`(agent_identity, restore, cause)
- Guards:
  - `member_seated`
- To: `Running`

### `RecordMemberCustodyUnrestoredSeatedStopped`
- From: `Stopped`
- On: `RecordMemberCustodyUnrestored`(agent_identity, restore, cause)
- Guards:
  - `member_seated`
- To: `Stopped`

### `RecordMemberCustodyUnrestoredSeatedCompleted`
- From: `Completed`
- On: `RecordMemberCustodyUnrestored`(agent_identity, restore, cause)
- Guards:
  - `member_seated`
- To: `Completed`

### `RecordMemberCustodyUnrestoredNotSeatedRunning`
- From: `Running`
- On: `RecordMemberCustodyUnrestored`(agent_identity, restore, cause)
- Guards:
  - `member_not_seated`
- To: `Running`

### `RecordMemberCustodyUnrestoredNotSeatedStopped`
- From: `Stopped`
- On: `RecordMemberCustodyUnrestored`(agent_identity, restore, cause)
- Guards:
  - `member_not_seated`
- To: `Stopped`

### `RecordMemberCustodyUnrestoredNotSeatedCompleted`
- From: `Completed`
- On: `RecordMemberCustodyUnrestored`(agent_identity, restore, cause)
- Guards:
  - `member_not_seated`
- To: `Completed`

### `RecordMemberCustodyUnrestoredDestroyed`
- From: `Destroyed`
- On: `RecordMemberCustodyUnrestored`(agent_identity, restore, cause)
- To: `Destroyed`

### `ResolveMemberCustodyRestoredRecordedRunning`
- From: `Running`
- On: `ResolveMemberCustodyRestored`(agent_identity)
- Guards:
  - `custody_recorded`
- To: `Running`

### `ResolveMemberCustodyRestoredRecordedStopped`
- From: `Stopped`
- On: `ResolveMemberCustodyRestored`(agent_identity)
- Guards:
  - `custody_recorded`
- To: `Stopped`

### `ResolveMemberCustodyRestoredRecordedCompleted`
- From: `Completed`
- On: `ResolveMemberCustodyRestored`(agent_identity)
- Guards:
  - `custody_recorded`
- To: `Completed`

### `ResolveMemberCustodyRestoredUnrecordedRunning`
- From: `Running`
- On: `ResolveMemberCustodyRestored`(agent_identity)
- Guards:
  - `custody_not_recorded`
- To: `Running`

### `ResolveMemberCustodyRestoredUnrecordedStopped`
- From: `Stopped`
- On: `ResolveMemberCustodyRestored`(agent_identity)
- Guards:
  - `custody_not_recorded`
- To: `Stopped`

### `ResolveMemberCustodyRestoredUnrecordedCompleted`
- From: `Completed`
- On: `ResolveMemberCustodyRestored`(agent_identity)
- Guards:
  - `custody_not_recorded`
- To: `Completed`

### `ResolveMemberCustodyRestoredUnrecordedDestroyed`
- From: `Destroyed`
- On: `ResolveMemberCustodyRestored`(agent_identity)
- Guards:
  - `custody_not_recorded`
- To: `Destroyed`

### `ObserveMemberRetirementArchivedLiveHostAdopted`
- From: `Running`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `rotation_settled_or_destroying`
  - `host_preparation_settled_or_destroying`
  - `topology_preserved`
  - `host_adopted_entry`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `runtime_live`
  - `fence_token_matches`
  - `generation_matches`
  - `member_retiring`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `EmitMemberLifecycleNotice`, `RetractWakeRoute`
- To: `Running`

### `ObserveMemberRetirementArchivedRetiredHostAdopted`
- From: `Running`
- On: `ObserveMemberRetirementArchived`(agent_identity, agent_runtime_id, fence_token, generation, session_id, disposal, preserve_machine_topology)
- Guards:
  - `session_disposed`
  - `rotation_settled_or_destroying`
  - `host_preparation_settled_or_destroying`
  - `topology_preserved`
  - `host_adopted_entry`
  - `session_ingress_detach_closed`
  - `identity_binding_matches`
  - `placed_carrier_absent`
  - `runtime_not_live`
  - `member_retiring`
  - `generation_matches`
  - `fence_token_matches_history`
  - `retirement_session_matches`
  - `session_present`
  - `session_binding_matches_or_cleared`
  - `kickoff_quiesced`
- Emits: `AppendLifecycleJournal`, `RetractWakeRoute`
- To: `Running`

### `TakeOverIdentityEntryAdopting`
- From: `Running`
- On: `TakeOverIdentityEntry`(agent_identity)
- Guards:
  - `take_over_adopting`
- Emits: `IdentityEntryTakenOver`
- To: `Running`

### `TakeOverIdentityEntryEnded`
- From: `Running`
- On: `TakeOverIdentityEntry`(agent_identity)
- Guards:
  - `take_over_ended`
- Emits: `IdentityEntryTakenOver`
- To: `Running`

### `TakeOverIdentityEntryDeferred`
- From: `Running`
- On: `TakeOverIdentityEntry`(agent_identity)
- Guards:
  - `take_over_deferred`
- Emits: `IdentityEntryTakenOver`
- To: `Running`

### `TakeOverIdentityEntryNotADeclaredEntry`
- From: `Running`
- On: `TakeOverIdentityEntry`(agent_identity)
- Guards:
  - `take_over_not_a_declared_entry`
- Emits: `IdentityEntryTakenOver`
- To: `Running`

### `TakeOverIdentityEntryNonAuthoritative`
- From: `Running`
- On: `TakeOverIdentityEntry`(agent_identity)
- Guards:
  - `take_over_non_authoritative`
- Emits: `IdentityEntryTakenOver`
- To: `Running`

### `TakeOverIdentityEntryMobNotRunningStopped`
- From: `Stopped`
- On: `TakeOverIdentityEntry`(agent_identity)
- Emits: `IdentityEntryTakenOver`
- To: `Stopped`

### `TakeOverIdentityEntryMobNotRunningCompleted`
- From: `Completed`
- On: `TakeOverIdentityEntry`(agent_identity)
- Emits: `IdentityEntryTakenOver`
- To: `Completed`

### `TakeOverIdentityEntryMobNotRunningDestroyed`
- From: `Destroyed`
- On: `TakeOverIdentityEntry`(agent_identity)
- Emits: `IdentityEntryTakenOver`
- To: `Destroyed`

### `RecoverIdentityEntryAdoptingMarkedRunning`
- From: `Running`
- On: `RecoverIdentityEntryAdopting`(agent_identity, agent_runtime_id)
- Guards:
  - `replay_not_sealed`
  - `identity_runtime_matches`
  - `declared_entry`
- To: `Running`

### `RecoverIdentityEntryAdoptingStaleRunning`
- From: `Running`
- On: `RecoverIdentityEntryAdopting`(agent_identity, agent_runtime_id)
- Guards:
  - `replay_not_sealed`
  - `not_the_seated_declared_entry`
- To: `Running`

### `DeclareOwnedIdentityEdgeDeclared`
- From: `Running`
- On: `DeclareOwnedIdentityEdge`(edge, owner)
- Guards:
  - `owner_is_a_store_owned_end`
  - `edge_not_owned`
  - `peer_is_an_identity`
- Emits: `OwnedIdentityEdgeDeclared`
- To: `Running`

### `DeclareOwnedIdentityEdgeAlreadyOwned`
- From: `Running`
- On: `DeclareOwnedIdentityEdge`(edge, owner)
- Guards:
  - `owner_is_a_store_owned_end`
  - `edge_owned`
- Emits: `OwnedIdentityEdgeDeclared`
- To: `Running`

### `DeclareOwnedIdentityEdgePeerUnknown`
- From: `Running`
- On: `DeclareOwnedIdentityEdge`(edge, owner)
- Guards:
  - `owner_is_a_store_owned_end`
  - `edge_not_owned`
  - `peer_not_an_identity`
- Emits: `OwnedIdentityEdgeDeclared`
- To: `Running`

### `DeclareOwnedIdentityEdgeOwnerInvalid`
- From: `Running`
- On: `DeclareOwnedIdentityEdge`(edge, owner)
- Guards:
  - `owner_not_a_store_owned_end`
- Emits: `OwnedIdentityEdgeDeclared`
- To: `Running`

### `DeclareOwnedIdentityEdgeMobNotRunningStopped`
- From: `Stopped`
- On: `DeclareOwnedIdentityEdge`(edge, owner)
- Emits: `OwnedIdentityEdgeDeclared`
- To: `Stopped`

### `DeclareOwnedIdentityEdgeMobNotRunningCompleted`
- From: `Completed`
- On: `DeclareOwnedIdentityEdge`(edge, owner)
- Emits: `OwnedIdentityEdgeDeclared`
- To: `Completed`

### `DeclareOwnedIdentityEdgeMobNotRunningDestroyed`
- From: `Destroyed`
- On: `DeclareOwnedIdentityEdge`(edge, owner)
- Emits: `OwnedIdentityEdgeDeclared`
- To: `Destroyed`

### `EndOwnedIdentityEdgeEnded`
- From: `Running`
- On: `EndOwnedIdentityEdge`(edge, owner, cause)
- Guards:
  - `composition_authoritative`
  - `changes_not_held`
  - `owned_by_owner`
- Emits: `OwnedIdentityEdgeEnded`
- To: `Running`

### `EndOwnedIdentityEdgeNotOwner`
- From: `Running`
- On: `EndOwnedIdentityEdge`(edge, owner, cause)
- Guards:
  - `composition_authoritative`
  - `changes_not_held`
  - `owned_by_another`
- Emits: `OwnedIdentityEdgeEnded`
- To: `Running`

### `EndOwnedIdentityEdgeAbsent`
- From: `Running`
- On: `EndOwnedIdentityEdge`(edge, owner, cause)
- Guards:
  - `composition_authoritative`
  - `changes_not_held`
  - `edge_not_owned`
- Emits: `OwnedIdentityEdgeEnded`
- To: `Running`

### `EndOwnedIdentityEdgeNonAuthoritative`
- From: `Running`
- On: `EndOwnedIdentityEdge`(edge, owner, cause)
- Guards:
  - `composition_not_authoritative`
- Emits: `OwnedIdentityEdgeEnded`
- To: `Running`

### `EndOwnedIdentityEdgeChangesHeld`
- From: `Running`
- On: `EndOwnedIdentityEdge`(edge, owner, cause)
- Guards:
  - `composition_authoritative`
  - `changes_held`
- Emits: `OwnedIdentityEdgeEnded`
- To: `Running`

### `EndOwnedIdentityEdgeMobNotRunningStopped`
- From: `Stopped`
- On: `EndOwnedIdentityEdge`(edge, owner, cause)
- Emits: `OwnedIdentityEdgeEnded`
- To: `Stopped`

### `EndOwnedIdentityEdgeMobNotRunningCompleted`
- From: `Completed`
- On: `EndOwnedIdentityEdge`(edge, owner, cause)
- Emits: `OwnedIdentityEdgeEnded`
- To: `Completed`

### `EndOwnedIdentityEdgeMobNotRunningDestroyed`
- From: `Destroyed`
- On: `EndOwnedIdentityEdge`(edge, owner, cause)
- Emits: `OwnedIdentityEdgeEnded`
- To: `Destroyed`

### `AdmitMemberUnwireAdmittedRunning`
- From: `Running`
- On: `AdmitMemberUnwire`(edge)
- Guards:
  - `edge_not_in_force`
- Emits: `MemberUnwireAdmissionResolved`
- To: `Running`

### `AdmitMemberUnwireAdmittedStopped`
- From: `Stopped`
- On: `AdmitMemberUnwire`(edge)
- Guards:
  - `edge_not_in_force`
- Emits: `MemberUnwireAdmissionResolved`
- To: `Stopped`

### `AdmitMemberUnwireAdmittedCompleted`
- From: `Completed`
- On: `AdmitMemberUnwire`(edge)
- Guards:
  - `edge_not_in_force`
- Emits: `MemberUnwireAdmissionResolved`
- To: `Completed`

### `AdmitMemberUnwireAdmittedDestroyed`
- From: `Destroyed`
- On: `AdmitMemberUnwire`(edge)
- Guards:
  - `edge_not_in_force`
- Emits: `MemberUnwireAdmissionResolved`
- To: `Destroyed`

### `AdmitMemberUnwireOwnedEdgeRunning`
- From: `Running`
- On: `AdmitMemberUnwire`(edge)
- Guards:
  - `edge_in_force`
- Emits: `MemberUnwireAdmissionResolved`
- To: `Running`

### `AdmitMemberUnwireOwnedEdgeStopped`
- From: `Stopped`
- On: `AdmitMemberUnwire`(edge)
- Guards:
  - `edge_in_force`
- Emits: `MemberUnwireAdmissionResolved`
- To: `Stopped`

### `AdmitMemberUnwireOwnedEdgeCompleted`
- From: `Completed`
- On: `AdmitMemberUnwire`(edge)
- Guards:
  - `edge_in_force`
- Emits: `MemberUnwireAdmissionResolved`
- To: `Completed`

### `AdmitMemberUnwireOwnedEdgeDestroyed`
- From: `Destroyed`
- On: `AdmitMemberUnwire`(edge)
- Guards:
  - `edge_in_force`
- Emits: `MemberUnwireAdmissionResolved`
- To: `Destroyed`

### `RecoverOwnedIdentityEdgeRecoveredRunning`
- From: `Running`
- On: `RecoverOwnedIdentityEdge`(edge, owner)
- Guards:
  - `replay_not_sealed`
  - `owner_is_a_store_owned_end`
  - `edge_not_owned`
  - `ends_not_removed`
- To: `Running`

### `RecoverOwnedIdentityEdgeRecoveredStopped`
- From: `Stopped`
- On: `RecoverOwnedIdentityEdge`(edge, owner)
- Guards:
  - `replay_not_sealed`
  - `owner_is_a_store_owned_end`
  - `edge_not_owned`
  - `ends_not_removed`
- To: `Stopped`

### `RecoverOwnedIdentityEdgeSkippedRunning`
- From: `Running`
- On: `RecoverOwnedIdentityEdge`(edge, owner)
- Guards:
  - `replay_not_sealed`
  - `edge_not_recoverable`
- To: `Running`

### `RecoverOwnedIdentityEdgeSkippedStopped`
- From: `Stopped`
- On: `RecoverOwnedIdentityEdge`(edge, owner)
- Guards:
  - `replay_not_sealed`
  - `edge_not_recoverable`
- To: `Stopped`

### `AdmitOwnedEdgeRealizationRealizeRunning`
- From: `Running`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_in_force`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Running`

### `AdmitOwnedEdgeRealizationRealizeStopped`
- From: `Stopped`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_in_force`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Stopped`

### `AdmitOwnedEdgeRealizationRealizeCompleted`
- From: `Completed`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_in_force`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Completed`

### `AdmitOwnedEdgeRealizationRealizeDestroyed`
- From: `Destroyed`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_in_force`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Destroyed`

### `AdmitOwnedEdgeRealizationNotOwnedRunning`
- From: `Running`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_not_owned`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Running`

### `AdmitOwnedEdgeRealizationNotOwnedStopped`
- From: `Stopped`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_not_owned`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Stopped`

### `AdmitOwnedEdgeRealizationNotOwnedCompleted`
- From: `Completed`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_not_owned`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Completed`

### `AdmitOwnedEdgeRealizationNotOwnedDestroyed`
- From: `Destroyed`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_not_owned`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Destroyed`

### `AdmitOwnedEdgeRealizationEndNotAnIdentityRunning`
- From: `Running`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_owned`
  - `edge_not_in_force`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Running`

### `AdmitOwnedEdgeRealizationEndNotAnIdentityStopped`
- From: `Stopped`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_owned`
  - `edge_not_in_force`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Stopped`

### `AdmitOwnedEdgeRealizationEndNotAnIdentityCompleted`
- From: `Completed`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_owned`
  - `edge_not_in_force`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Completed`

### `AdmitOwnedEdgeRealizationEndNotAnIdentityDestroyed`
- From: `Destroyed`
- On: `AdmitOwnedEdgeRealization`(edge)
- Guards:
  - `edge_owned`
  - `edge_not_in_force`
- Emits: `OwnedEdgeRealizationResolved`
- To: `Destroyed`

### `RestoreOwnedIdentityEdgeRestored`
- From: `Running`
- On: `RestoreOwnedIdentityEdge`(edge, owner)
- Guards:
  - `owner_is_a_store_owned_end`
  - `edge_not_owned`
  - `ends_not_removed`
- Emits: `OwnedIdentityEdgeRestored`
- To: `Running`

### `RestoreOwnedIdentityEdgeSkipped`
- From: `Running`
- On: `RestoreOwnedIdentityEdge`(edge, owner)
- Guards:
  - `edge_not_restorable`
- Emits: `OwnedIdentityEdgeRestored`
- To: `Running`

### `RestoreOwnedIdentityEdgeMobNotRunningStopped`
- From: `Stopped`
- On: `RestoreOwnedIdentityEdge`(edge, owner)
- Emits: `OwnedIdentityEdgeRestored`
- To: `Stopped`

### `RestoreOwnedIdentityEdgeMobNotRunningCompleted`
- From: `Completed`
- On: `RestoreOwnedIdentityEdge`(edge, owner)
- Emits: `OwnedIdentityEdgeRestored`
- To: `Completed`

### `RestoreOwnedIdentityEdgeMobNotRunningDestroyed`
- From: `Destroyed`
- On: `RestoreOwnedIdentityEdge`(edge, owner)
- Emits: `OwnedIdentityEdgeRestored`
- To: `Destroyed`

### `AdoptIdentityIntoStoreAdopted`
- From: `Running`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Guards:
  - `verdict_adopted`
- Emits: `IdentityAdoptionResolved`
- To: `Running`

### `AdoptIdentityIntoStoreNotAdoptable`
- From: `Running`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Guards:
  - `verdict_not_adoptable`
- Emits: `IdentityAdoptionResolved`
- To: `Running`

### `AdoptIdentityIntoStorePredecessorMismatch`
- From: `Running`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Guards:
  - `verdict_predecessor_mismatch`
- Emits: `IdentityAdoptionResolved`
- To: `Running`

### `AdoptIdentityIntoStoreAdmissionUnsettled`
- From: `Running`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Guards:
  - `verdict_admission_unsettled`
- Emits: `IdentityAdoptionResolved`
- To: `Running`

### `AdoptIdentityIntoStoreDeclaredApplyOpen`
- From: `Running`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Guards:
  - `verdict_declared_apply_open`
- Emits: `IdentityAdoptionResolved`
- To: `Running`

### `AdoptIdentityIntoStoreNameUnreadable`
- From: `Running`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Guards:
  - `verdict_name_unreadable`
- Emits: `IdentityAdoptionResolved`
- To: `Running`

### `AdoptIdentityIntoStoreNameTombstoned`
- From: `Running`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Guards:
  - `verdict_name_tombstoned`
- Emits: `IdentityAdoptionResolved`
- To: `Running`

### `AdoptIdentityIntoStoreNonAuthoritative`
- From: `Running`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Guards:
  - `verdict_non_authoritative`
- Emits: `IdentityAdoptionResolved`
- To: `Running`

### `AdoptIdentityIntoStoreChangesHeld`
- From: `Running`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Guards:
  - `verdict_changes_held`
- Emits: `IdentityAdoptionResolved`
- To: `Running`

### `AdoptIdentityIntoStoreMobNotRunningStopped`
- From: `Stopped`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Emits: `IdentityAdoptionResolved`
- To: `Stopped`

### `AdoptIdentityIntoStoreMobNotRunningCompleted`
- From: `Completed`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Emits: `IdentityAdoptionResolved`
- To: `Completed`

### `AdoptIdentityIntoStoreMobNotRunningDestroyed`
- From: `Destroyed`
- On: `AdoptIdentityIntoStore`(agent_identity, source, generation, spawn_overridden)
- Emits: `IdentityAdoptionResolved`
- To: `Destroyed`

### `AdmitIdentityChangeRowsPurged`
- From: `Running`
- On: `AdmitIdentityChange`(receipt, consent, permit_binds, permit_admits, host_operator, grant_current, spec_current)
- Guards:
  - `admission_rows_purged`
- Emits: `IdentityChangeAdmissionResolved`
- To: `Running`

### `PurgeIdentityRowsPurged`
- From: `Running`
- On: `PurgeIdentityRows`(receipt, host_operator, rows_present)
- Guards:
  - `purge_purged`
- Emits: `IdentityRowsPurgeResolved`
- To: `Running`

### `PurgeIdentityRowsNonAuthoritative`
- From: `Running`
- On: `PurgeIdentityRows`(receipt, host_operator, rows_present)
- Guards:
  - `purge_non_authoritative`
- Emits: `IdentityRowsPurgeResolved`
- To: `Running`

### `PurgeIdentityRowsReplayed`
- From: `Running`
- On: `PurgeIdentityRows`(receipt, host_operator, rows_present)
- Guards:
  - `purge_replayed`
- Emits: `IdentityRowsPurgeResolved`
- To: `Running`

### `PurgeIdentityRowsOperationReused`
- From: `Running`
- On: `PurgeIdentityRows`(receipt, host_operator, rows_present)
- Guards:
  - `purge_operation_reused`
- Emits: `IdentityRowsPurgeResolved`
- To: `Running`

### `PurgeIdentityRowsRowsPurged`
- From: `Running`
- On: `PurgeIdentityRows`(receipt, host_operator, rows_present)
- Guards:
  - `purge_rows_purged`
- Emits: `IdentityRowsPurgeResolved`
- To: `Running`

### `PurgeIdentityRowsNotHostOperator`
- From: `Running`
- On: `PurgeIdentityRows`(receipt, host_operator, rows_present)
- Guards:
  - `purge_not_host_operator`
- Emits: `IdentityRowsPurgeResolved`
- To: `Running`

### `PurgeIdentityRowsChangesNotHeld`
- From: `Running`
- On: `PurgeIdentityRows`(receipt, host_operator, rows_present)
- Guards:
  - `purge_changes_not_held`
- Emits: `IdentityRowsPurgeResolved`
- To: `Running`

### `PurgeIdentityRowsNothingToPurge`
- From: `Running`
- On: `PurgeIdentityRows`(receipt, host_operator, rows_present)
- Guards:
  - `purge_nothing_to_purge`
- Emits: `IdentityRowsPurgeResolved`
- To: `Running`

### `PurgeIdentityRowsMobNotRunningStopped`
- From: `Stopped`
- On: `PurgeIdentityRows`(receipt, host_operator, rows_present)
- Emits: `IdentityRowsPurgeResolved`
- To: `Stopped`

### `PurgeIdentityRowsMobNotRunningCompleted`
- From: `Completed`
- On: `PurgeIdentityRows`(receipt, host_operator, rows_present)
- Emits: `IdentityRowsPurgeResolved`
- To: `Completed`

### `PurgeIdentityRowsMobNotRunningDestroyed`
- From: `Destroyed`
- On: `PurgeIdentityRows`(receipt, host_operator, rows_present)
- Emits: `IdentityRowsPurgeResolved`
- To: `Destroyed`

### `RecoverRowlessCreatedEntryReservedRunning`
- From: `Running`
- On: `RecoverRowlessCreatedEntry`(agent_identity)
- Guards:
  - `replay_not_sealed`
  - `created_entry`
  - `name_readable`
- To: `Running`

### `RecoverRowlessCreatedEntryReservedStopped`
- From: `Stopped`
- On: `RecoverRowlessCreatedEntry`(agent_identity)
- Guards:
  - `replay_not_sealed`
  - `created_entry`
  - `name_readable`
- To: `Stopped`

### `RecoverRowlessCreatedEntryKeptRunning`
- From: `Running`
- On: `RecoverRowlessCreatedEntry`(agent_identity)
- Guards:
  - `replay_not_sealed`
  - `not_a_readable_created_entry`
- To: `Running`

### `RecoverRowlessCreatedEntryKeptStopped`
- From: `Stopped`
- On: `RecoverRowlessCreatedEntry`(agent_identity)
- Guards:
  - `replay_not_sealed`
  - `not_a_readable_created_entry`
- To: `Stopped`

### `ImportIdentityRecordRestoredInPlace`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_restored_in_place`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordRestoredOwedSeat`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_restored_owed_seat`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordRestoredPending`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_restored_pending`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordRestoredArchived`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_restored_archived`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordRestoredTombstone`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_restored_tombstone`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordRestoredByAdoption`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_restored_by_adoption`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordUnchanged`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_unchanged`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordNameTakenMeanwhile`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_name_taken_meanwhile`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordUnsettled`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_unsettled`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordNonAuthoritative`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_non_authoritative`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordChangesHeld`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_changes_held`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordRowsPurged`
- From: `Running`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Guards:
  - `import_rows_purged`
- Emits: `IdentityRecordImportResolved`
- To: `Running`

### `ImportIdentityRecordMobNotRunningStopped`
- From: `Stopped`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Emits: `IdentityRecordImportResolved`
- To: `Stopped`

### `ImportIdentityRecordMobNotRunningCompleted`
- From: `Completed`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Emits: `IdentityRecordImportResolved`
- To: `Completed`

### `ImportIdentityRecordMobNotRunningDestroyed`
- From: `Destroyed`
- On: `ImportIdentityRecord`(agent_identity, kind, adopted_from_roster, row, last_session)
- Emits: `IdentityRecordImportResolved`
- To: `Destroyed`

### `ResolveMemberDispatchAdmissionAskHostRunning`
- From: `Running`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_may_carry_admission`
  - `host_not_asked`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Running`

### `ResolveMemberDispatchAdmissionAskHostStopped`
- From: `Stopped`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_may_carry_admission`
  - `host_not_asked`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Stopped`

### `ResolveMemberDispatchAdmissionAskHostCompleted`
- From: `Completed`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_may_carry_admission`
  - `host_not_asked`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Completed`

### `ResolveMemberDispatchAdmissionAskHostDestroyed`
- From: `Destroyed`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_may_carry_admission`
  - `host_not_asked`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Destroyed`

### `ResolveMemberDispatchAdmissionInheritRunning`
- From: `Running`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_may_carry_admission`
  - `host_derived_admission`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Running`

### `ResolveMemberDispatchAdmissionInheritStopped`
- From: `Stopped`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_may_carry_admission`
  - `host_derived_admission`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Stopped`

### `ResolveMemberDispatchAdmissionInheritCompleted`
- From: `Completed`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_may_carry_admission`
  - `host_derived_admission`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Completed`

### `ResolveMemberDispatchAdmissionInheritDestroyed`
- From: `Destroyed`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_may_carry_admission`
  - `host_derived_admission`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Destroyed`

### `ResolveMemberDispatchAdmissionRefusedRunning`
- From: `Running`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_carries_admission`
  - `host_derived_none`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Running`

### `ResolveMemberDispatchAdmissionRefusedStopped`
- From: `Stopped`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_carries_admission`
  - `host_derived_none`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Stopped`

### `ResolveMemberDispatchAdmissionRefusedCompleted`
- From: `Completed`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_carries_admission`
  - `host_derived_none`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Completed`

### `ResolveMemberDispatchAdmissionRefusedDestroyed`
- From: `Destroyed`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_carries_admission`
  - `host_derived_none`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Destroyed`

### `ResolveMemberDispatchAdmissionNoneRequiredRunning`
- From: `Running`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_not_recorded`
  - `lineage_needs_none`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Running`

### `ResolveMemberDispatchAdmissionNoneRequiredStopped`
- From: `Stopped`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_not_recorded`
  - `lineage_needs_none`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Stopped`

### `ResolveMemberDispatchAdmissionNoneRequiredCompleted`
- From: `Completed`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_not_recorded`
  - `lineage_needs_none`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Completed`

### `ResolveMemberDispatchAdmissionNoneRequiredDestroyed`
- From: `Destroyed`
- On: `ResolveMemberDispatchAdmission`(agent_identity, lineage, host_answer)
- Guards:
  - `lineage_not_recorded`
  - `lineage_needs_none`
- Emits: `MemberDispatchAdmissionResolved`
- To: `Destroyed`

### `RecordMemberDispatchAdmissionLineageRunning`
- From: `Running`
- On: `RecordMemberDispatchAdmissionLineage`(agent_identity, agent_runtime_id)
- Guards:
  - `identity_runtime_matches`
  - `member_local`
- To: `Running`

### `RecordMemberDispatchAdmissionLineageStopped`
- From: `Stopped`
- On: `RecordMemberDispatchAdmissionLineage`(agent_identity, agent_runtime_id)
- Guards:
  - `identity_runtime_matches`
  - `member_local`
- To: `Stopped`

### `RecordMemberInstructionLineageRunning`
- From: `Running`
- On: `RecordMemberInstructionLineage`(agent_identity, root_identity)
- Guards:
  - `member_seated`
  - `root_is_another_member`
  - `no_snapshot_recorded`
- To: `Running`

### `RecordMemberInstructionLineageStopped`
- From: `Stopped`
- On: `RecordMemberInstructionLineage`(agent_identity, root_identity)
- Guards:
  - `member_seated`
  - `root_is_another_member`
  - `no_snapshot_recorded`
- To: `Stopped`

### `EndIdentityLifeRunning`
- From: `Running`
- On: `EndIdentityLife`(agent_identity)
- To: `Running`

### `EndIdentityLifeStopped`
- From: `Stopped`
- On: `EndIdentityLife`(agent_identity)
- To: `Stopped`

### `EndIdentityLifeCompleted`
- From: `Completed`
- On: `EndIdentityLife`(agent_identity)
- To: `Completed`

### `EndIdentityLifeDestroyed`
- From: `Destroyed`
- On: `EndIdentityLife`(agent_identity)
- To: `Destroyed`

### `RecoverIdentityLifeResetsRunning`
- From: `Running`
- On: `RecoverIdentityLifeResets`(resets)
- Guards:
  - `highwater_recovery_open`
- To: `Running`

### `RecoverIdentityLifeResetsStopped`
- From: `Stopped`
- On: `RecoverIdentityLifeResets`(resets)
- Guards:
  - `highwater_recovery_open`
- To: `Stopped`

### `RecoverIdentityLifeResetsCompleted`
- From: `Completed`
- On: `RecoverIdentityLifeResets`(resets)
- Guards:
  - `highwater_recovery_open`
- To: `Completed`

### `RecoverIdentityLifeResetsDestroyed`
- From: `Destroyed`
- On: `RecoverIdentityLifeResets`(resets)
- Guards:
  - `highwater_recovery_open`
- To: `Destroyed`

### `ResolvePeerWakeAdmissionRunning`
- From: `Running`
- On: `ResolvePeerWakeAdmission`(agent_identity, signer_peer_id)
- Emits: `PeerWakeAdmissionResolved`
- To: `Running`

### `BeginMemberReleaseCloseRunning`
- From: `Running`
- On: `BeginMemberReleaseClose`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_binding_matches`
  - `fence_token_matches`
  - `member_is_local`
  - `member_live`
  - `member_release_not_closing`
- To: `Running`

### `BeginMemberReleaseCloseStopped`
- From: `Stopped`
- On: `BeginMemberReleaseClose`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_binding_matches`
  - `fence_token_matches`
  - `member_is_local`
  - `member_live`
  - `member_release_not_closing`
- To: `Stopped`

### `BeginMemberReleaseCloseCompleted`
- From: `Completed`
- On: `BeginMemberReleaseClose`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_binding_matches`
  - `fence_token_matches`
  - `member_is_local`
  - `member_live`
  - `member_release_not_closing`
- To: `Completed`

### `ResolveMemberReleaseClosedRunning`
- From: `Running`
- On: `ResolveMemberReleaseClosed`(agent_identity, agent_runtime_id)
- Guards:
  - `release_closing_marked`
- Emits: `MemberMaterializationReleased`, `OwedMemberWakesRecorded`
- To: `Running`

### `ResolveMemberReleaseClosedStopped`
- From: `Stopped`
- On: `ResolveMemberReleaseClosed`(agent_identity, agent_runtime_id)
- Guards:
  - `release_closing_marked`
- Emits: `MemberMaterializationReleased`, `OwedMemberWakesRecorded`
- To: `Stopped`

### `ResolveMemberReleaseClosedCompleted`
- From: `Completed`
- On: `ResolveMemberReleaseClosed`(agent_identity, agent_runtime_id)
- Guards:
  - `release_closing_marked`
- Emits: `MemberMaterializationReleased`, `OwedMemberWakesRecorded`
- To: `Completed`

### `ResolveMemberReleaseClosedStaleRunning`
- From: `Running`
- On: `ResolveMemberReleaseClosed`(agent_identity, agent_runtime_id)
- Guards:
  - `release_closing_not_marked`
- To: `Running`

### `ResolveMemberReleaseClosedStaleStopped`
- From: `Stopped`
- On: `ResolveMemberReleaseClosed`(agent_identity, agent_runtime_id)
- Guards:
  - `release_closing_not_marked`
- To: `Stopped`

### `ResolveMemberReleaseClosedStaleCompleted`
- From: `Completed`
- On: `ResolveMemberReleaseClosed`(agent_identity, agent_runtime_id)
- Guards:
  - `release_closing_not_marked`
- To: `Completed`

### `ResolveMemberReleaseClosedStaleDestroyed`
- From: `Destroyed`
- On: `ResolveMemberReleaseClosed`(agent_identity, agent_runtime_id)
- Guards:
  - `release_closing_not_marked`
- To: `Destroyed`

### `EndMemberReleaseCloseRunning`
- From: `Running`
- On: `EndMemberReleaseClose`(agent_identity, agent_runtime_id)
- To: `Running`

### `EndMemberReleaseCloseStopped`
- From: `Stopped`
- On: `EndMemberReleaseClose`(agent_identity, agent_runtime_id)
- To: `Stopped`

### `EndMemberReleaseCloseCompleted`
- From: `Completed`
- On: `EndMemberReleaseClose`(agent_identity, agent_runtime_id)
- To: `Completed`

### `EndMemberReleaseCloseDestroyed`
- From: `Destroyed`
- On: `EndMemberReleaseClose`(agent_identity, agent_runtime_id)
- To: `Destroyed`

### `ClearOwnerArchiveCleanupRunning`
- From: `Running`
- On: `ClearOwnerArchiveCleanup`()
- Guards:
  - `lifecycle_origin_open`
  - `owner_archive_cleanup_owed`
  - `not_implicit_delegation_mob`
- Emits: `OwnerArchiveCleanupCleared`
- To: `Running`

### `ClearOwnerArchiveCleanupNothingToClear`
- From: `Running`
- On: `ClearOwnerArchiveCleanup`()
- Guards:
  - `nothing_to_clear`
- To: `Running`

### `RecoverOwnerArchiveCleanupClearedRunning`
- From: `Running`
- On: `RecoverOwnerArchiveCleanupCleared`()
- Guards:
  - `replay_not_sealed`
  - `owner_archive_cleanup_bound`
  - `not_implicit_delegation_mob`
- To: `Running`

### `ClearOwnerArchiveCleanupLifecycleQuiescing`
- From: `Running`
- On: `ClearOwnerArchiveCleanup`()
- Guards:
  - `lifecycle_origin_closed`
  - `owner_archive_cleanup_owed`
  - `not_implicit_delegation_mob`
- To: `Running`

### `MarkMemberOperationOwnerEndedRunning`
- From: `Running`
- On: `MarkMemberOperationOwnerEnded`(agent_identity)
- Guards:
  - `member_seated`
  - `not_released_from_owner`
  - `not_marked`
- Emits: `MemberOperationOwnerEndedMarked`
- To: `Running`

### `MarkMemberOperationOwnerEndedNoChange`
- From: `Running`
- On: `MarkMemberOperationOwnerEnded`(agent_identity)
- Guards:
  - `not_seated_or_released_or_marked`
- To: `Running`

### `UnmarkMemberOperationOwnerEndedRunning`
- From: `Running`
- On: `UnmarkMemberOperationOwnerEnded`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `marked`
  - `scope_current`
- Emits: `MemberOperationOwnerEndedUnmarked`
- To: `Running`

### `UnmarkMemberOperationOwnerEndedNoChange`
- From: `Running`
- On: `UnmarkMemberOperationOwnerEnded`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `not_marked_or_scope_not_current`
- To: `Running`

### `ReleaseMemberOperationOwnerRecorded`
- From: `Running`
- On: `ReleaseMemberOperationOwner`(agent_identity, conditioned, closed_live_registration, reports_to_owner, agent_runtime_id, fence_token, session_id)
- Guards:
  - `session_binding_present`
  - `release_applies`
  - `scope_current`
  - `something_to_record`
- Emits: `MemberReleasedFromOperationOwner`
- To: `Running`

### `ReleaseMemberOperationOwnerNothingRecorded`
- From: `Running`
- On: `ReleaseMemberOperationOwner`(agent_identity, conditioned, closed_live_registration, reports_to_owner, agent_runtime_id, fence_token, session_id)
- Guards:
  - `nothing_to_record`
- To: `Running`

### `RecoverMemberOperationOwnerEndedRunning`
- From: `Running`
- On: `RecoverMemberOperationOwnerEnded`(agent_identity)
- Guards:
  - `replay_not_sealed`
- To: `Running`

### `RecoverMemberReleasedFromOperationOwnerRunning`
- From: `Running`
- On: `RecoverMemberReleasedFromOperationOwner`(agent_identity)
- Guards:
  - `replay_not_sealed`
- To: `Running`

### `RecoverMemberOperationOwnerEndNotAppliedRunning`
- From: `Running`
- On: `RecoverMemberOperationOwnerEndNotApplied`(agent_identity)
- Guards:
  - `replay_not_sealed`
- To: `Running`

### `RecoverMemberSessionBindingFreshOwnerEndedRunning`
- From: `Running`
- On: `RecoverMemberSessionBinding`(agent_identity, agent_runtime_id, bridge_session_id, replacing)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `no_prior_session_binding`
  - `replacing_absent`
  - `endpoint_present_after_seal`
  - `operation_owner_ended`
- Emits: `MemberSessionBindingChanged`, `SessionProvisionOperationOwnerEnded`, `PublishWakeRoute`
- To: `Running`

### `RecoverMemberSessionBindingReplacingOwnerEndedRunning`
- From: `Running`
- On: `RecoverMemberSessionBinding`(agent_identity, agent_runtime_id, bridge_session_id, replacing)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `prior_session_binding_present`
  - `replacing_present`
  - `replacing_matches_current`
  - `replacement_changes_binding`
  - `operation_owner_ended`
- Emits: `MemberSessionBindingChanged`, `SessionProvisionOperationOwnerEnded`, `PublishWakeRoute`
- To: `Running`

### `RecoverMemberSessionBindingAlreadyCurrentOwnerEndedRunning`
- From: `Running`
- On: `RecoverMemberSessionBinding`(agent_identity, agent_runtime_id, bridge_session_id, replacing)
- Guards:
  - `identity_runtime_matches`
  - `runtime_recovered`
  - `prior_session_binding_present`
  - `binding_already_current`
  - `replacing_absent_or_current`
  - `operation_owner_ended`
- Emits: `SessionProvisionOperationOwnerEnded`
- To: `Running`

### `RecoverMemberSeatBeganRunning`
- From: `Running`
- On: `RecoverMemberSeatBegan`(agent_identity)
- Guards:
  - `replay_not_sealed`
- To: `Running`

### `ClassifyMemberLiveMaterializationOperationOwnerEndedRunning`
- From: `Running`
- On: `ClassifyMemberLiveMaterialization`(agent_identity, observation, reason)
- Guards:
  - `lifecycle_origin_open`
  - `identity_present`
  - `session_binding_present`
  - `member_live`
  - `no_explicit_resume_work`
  - `composition_authoritative`
  - `endpoint_present_after_seal`
  - `durable_snapshot_present`
  - `operation_owner_ended`
- Emits: `MemberLiveMaterializationOperationOwnerEnded`
- To: `Running`

### `WakeMemberOperationOwnerEndedRunning`
- From: `Running`
- On: `WakeMember`(agent_identity, cause, observed_missing, input_class, sender_waking)
- Guards:
  - `no_released_refusal`
  - `marked_and_not_released`
- Emits: `MemberWakeRefusedOperationOwnerEnded`
- To: `Running`

### `MarkMemberOperationOwnerEndedStopped`
- From: `Stopped`
- On: `MarkMemberOperationOwnerEnded`(agent_identity)
- Guards:
  - `member_seated`
  - `not_released_from_owner`
  - `not_marked`
- Emits: `MemberOperationOwnerEndedMarked`
- To: `Stopped`

### `MarkMemberOperationOwnerEndedNoChangeStopped`
- From: `Stopped`
- On: `MarkMemberOperationOwnerEnded`(agent_identity)
- Guards:
  - `not_seated_or_released_or_marked`
- To: `Stopped`

### `UnmarkMemberOperationOwnerEndedStopped`
- From: `Stopped`
- On: `UnmarkMemberOperationOwnerEnded`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `marked`
  - `scope_current`
- Emits: `MemberOperationOwnerEndedUnmarked`
- To: `Stopped`

### `UnmarkMemberOperationOwnerEndedNoChangeStopped`
- From: `Stopped`
- On: `UnmarkMemberOperationOwnerEnded`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `not_marked_or_scope_not_current`
- To: `Stopped`

### `ReleaseMemberOperationOwnerRecordedStopped`
- From: `Stopped`
- On: `ReleaseMemberOperationOwner`(agent_identity, conditioned, closed_live_registration, reports_to_owner, agent_runtime_id, fence_token, session_id)
- Guards:
  - `session_binding_present`
  - `release_applies`
  - `scope_current`
  - `something_to_record`
- Emits: `MemberReleasedFromOperationOwner`
- To: `Stopped`

### `ReleaseMemberOperationOwnerNothingRecordedStopped`
- From: `Stopped`
- On: `ReleaseMemberOperationOwner`(agent_identity, conditioned, closed_live_registration, reports_to_owner, agent_runtime_id, fence_token, session_id)
- Guards:
  - `nothing_to_record`
- To: `Stopped`

### `MarkMemberOperationOwnerEndedCompleted`
- From: `Completed`
- On: `MarkMemberOperationOwnerEnded`(agent_identity)
- Guards:
  - `member_seated`
  - `not_released_from_owner`
  - `not_marked`
- Emits: `MemberOperationOwnerEndedMarked`
- To: `Completed`

### `MarkMemberOperationOwnerEndedNoChangeCompleted`
- From: `Completed`
- On: `MarkMemberOperationOwnerEnded`(agent_identity)
- Guards:
  - `not_seated_or_released_or_marked`
- To: `Completed`

### `UnmarkMemberOperationOwnerEndedCompleted`
- From: `Completed`
- On: `UnmarkMemberOperationOwnerEnded`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `marked`
  - `scope_current`
- Emits: `MemberOperationOwnerEndedUnmarked`
- To: `Completed`

### `UnmarkMemberOperationOwnerEndedNoChangeCompleted`
- From: `Completed`
- On: `UnmarkMemberOperationOwnerEnded`(agent_identity, agent_runtime_id, fence_token, session_id)
- Guards:
  - `not_marked_or_scope_not_current`
- To: `Completed`

### `ReleaseMemberOperationOwnerRecordedCompleted`
- From: `Completed`
- On: `ReleaseMemberOperationOwner`(agent_identity, conditioned, closed_live_registration, reports_to_owner, agent_runtime_id, fence_token, session_id)
- Guards:
  - `session_binding_present`
  - `release_applies`
  - `scope_current`
  - `something_to_record`
- Emits: `MemberReleasedFromOperationOwner`
- To: `Completed`

### `ReleaseMemberOperationOwnerNothingRecordedCompleted`
- From: `Completed`
- On: `ReleaseMemberOperationOwner`(agent_identity, conditioned, closed_live_registration, reports_to_owner, agent_runtime_id, fence_token, session_id)
- Guards:
  - `nothing_to_record`
- To: `Completed`

### `RecoverMemberOperationOwnerEndedCompleted`
- From: `Completed`
- On: `RecoverMemberOperationOwnerEnded`(agent_identity)
- Guards:
  - `replay_not_sealed`
- To: `Completed`

### `RecoverMemberReleasedFromOperationOwnerCompleted`
- From: `Completed`
- On: `RecoverMemberReleasedFromOperationOwner`(agent_identity)
- Guards:
  - `replay_not_sealed`
- To: `Completed`

### `RecoverMemberOperationOwnerEndNotAppliedCompleted`
- From: `Completed`
- On: `RecoverMemberOperationOwnerEndNotApplied`(agent_identity)
- Guards:
  - `replay_not_sealed`
- To: `Completed`

### `AuthorizeExplicitResumeMemberOperationOwnerEndedRunning`
- From: `Running`
- On: `AuthorizeExplicitResumeMember`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `member_work_not_pending`
  - `host_preparation_settled`
  - `operation_owner_ended`
  - `member_dormant_live_or_waking`
- Emits: `ExplicitResumeMemberOperationOwnerEnded`
- To: `Running`

### `AuthorizeExplicitResumeMemberOperationOwnerEndedStopped`
- From: `Stopped`
- On: `AuthorizeExplicitResumeMember`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `member_work_not_pending`
  - `host_preparation_settled`
  - `operation_owner_ended`
  - `member_dormant_live_or_waking`
- Emits: `ExplicitResumeMemberOperationOwnerEnded`
- To: `Stopped`

### `RecoverMemberSeatBeganCompleted`
- From: `Completed`
- On: `RecoverMemberSeatBegan`(agent_identity)
- Guards:
  - `replay_not_sealed`
- To: `Completed`

### `RecordExplicitResumeMemberOperationOwnerEndedDormantRunning`
- From: `Running`
- On: `RecordExplicitResumeMemberOperationOwnerEndedDormant`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `member_work_not_pending`
  - `host_preparation_settled`
  - `operation_owner_ended`
  - `not_released_from_owner`
  - `member_local`
  - `member_live`
  - `current_definition`
  - `current_runtime`
  - `current_fence`
  - `current_session`
- Emits: `ExplicitResumeMemberOperationOwnerEnded`
- To: `Running`

### `RecordExplicitResumeMemberOperationOwnerEndedDormantNoChangeRunning`
- From: `Running`
- On: `RecordExplicitResumeMemberOperationOwnerEndedDormant`(attempt, agent_identity, binding)
- Guards:
  - `nothing_to_record`
- To: `Running`

### `RecordExplicitResumeMemberOperationOwnerEndedDormantStopped`
- From: `Stopped`
- On: `RecordExplicitResumeMemberOperationOwnerEndedDormant`(attempt, agent_identity, binding)
- Guards:
  - `exact_resume_attempt`
  - `resume_not_cancelled`
  - `member_work_not_pending`
  - `host_preparation_settled`
  - `operation_owner_ended`
  - `not_released_from_owner`
  - `member_local`
  - `member_live`
  - `current_definition`
  - `current_runtime`
  - `current_fence`
  - `current_session`
- Emits: `ExplicitResumeMemberOperationOwnerEnded`
- To: `Stopped`

### `RecordExplicitResumeMemberOperationOwnerEndedDormantNoChangeStopped`
- From: `Stopped`
- On: `RecordExplicitResumeMemberOperationOwnerEndedDormant`(attempt, agent_identity, binding)
- Guards:
  - `nothing_to_record`
- To: `Stopped`

### `BeginPlacedMemberRetirementQuiesceRunning`
- From: `Running`
- On: `BeginPlacedMemberRetirementQuiesce`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_binding_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `member_host_owned`
- To: `Running`

### `BeginPlacedMemberRetirementQuiesceStopped`
- From: `Stopped`
- On: `BeginPlacedMemberRetirementQuiesce`(agent_identity, agent_runtime_id, fence_token)
- Guards:
  - `identity_binding_matches`
  - `fence_token_matches`
  - `member_retiring`
  - `member_host_owned`
- To: `Stopped`

### `ResolvePlacedMemberRetirementQuiesceRunning`
- From: `Running`
- On: `ResolvePlacedMemberRetirementQuiesce`(agent_identity, agent_runtime_id, outcome)
- Guards:
  - `identity_binding_matches`
  - `quiesce_requested`
  - `outcome_resolves`
- To: `Running`

### `ResolvePlacedMemberRetirementQuiesceStopped`
- From: `Stopped`
- On: `ResolvePlacedMemberRetirementQuiesce`(agent_identity, agent_runtime_id, outcome)
- Guards:
  - `identity_binding_matches`
  - `quiesce_requested`
  - `outcome_resolves`
- To: `Stopped`

## Coverage
### Code Anchors
- `mob_scheduled_flow_recovery` (machine `MobMachine`): `crates/meerkat-mob/src/run.rs` — Resolve a scheduled Flow against its exact run and the replay policy, deferring when the observation is uncertain
- `mob_instruction_attempt_feedback` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/actor/operator_instructions.rs` — Bind the delivery attempt to the current member and consume the generated verdict on its feedback before applying a receipt or block
- `mob_handle_surface` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/handle.rs` — identity-first public MobMachine handle surface for ensure member, reconcile, and member command routing
- `mob_actor_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/actor.rs` — MobMachine actor authority and command execution for wire, unwire, spawn, ensure member, reconcile, observe runtime, submit work, retire, recover durable incarnations, complete, mark completed, stop/stopped, resume, force cancel, subscribe events, shutdown, classify exact autonomous shutdown interruption versus terminal retirement anchors and kept durable runs, destroy, terminalized member, record operator action provenance, flow, run, create frame seed, create loop seed, project frame phase, project loop state, orchestrator, coordinator, cleanup, append failure ledger, escalate supervisor, peer, progress, notices, kickoff pending/replay and resolve started/callback pending/failed/clear, wiring graph, and session binding
- `mob_owner_bridge_cleanup_authority` (machine `MobMachine`): `crates/meerkat-mob-mcp/src/lib.rs` — MobMachine owner bridge session cleanup authority for owner bridge cleanup requires owner, implicit delegation requires owner and owner archive cleanup cleared requires owed cleanup invariants, and for the host's clear owner archive cleanup
- `mob_coordination_board_authority` (machine `MobMachine`): `crates/meerkat-mob/src/coordination.rs` — MobMachine coordination board authority: record work intent, record resource claim, update coordination work intent status planned active blocked completed cancelled, update coordination resource claim status active released expired cancelled, observe coordination resource claim overlap, and the recorded/status-changed/overlap-observed coordination effects
- `mob_operator_admission_authority` (machine `MobMachine`): `crates/meerkat-mob-mcp/src/agent_tools.rs` — MobMachine operator-admission authority for the mob tool surface: resolve create mob admission from the create-mobs capability observation and resolve profile mutation admission from the mutate-profiles capability observation, emitting the create-mob and profile-mutation admission resolved verdicts the surface mirrors (denied -> access denied)
- `mob_membership_classifier_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/actor.rs` — MobMachine membership and runtime-incarnation classifiers owned by the actor: probe member admission duplicate, admitted or refused as an identity entry's name without entry custody from machine-owned binding, pending-spawn and entry state; compute respawn generation successor; reconcile desired workers to spawn retain or retire against current bindings, never an identity entry, emitting member spawn required, member retain required, and member retire required; set and observe external member rebind capability available or unavailable; classify turn timeout disposition detached canceled or retryable; and seed orphan budget once at startup, emitting the member admission probed, respawn generation computed, external member rebind capability, and turn timeout disposition classified effects
- `mob_identity_entry_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/actor/identity_entry_admission.rs` — MobMachine identity entries realized by the actor: refuse an agent-lane member command addressed to an identity entry from the resolved agent lane member admission, and adopt a legacy member as an identity entry from the shell's observation of its spawn row, journaling the adoption before it commits; the entry is seated or unseated with a typed cause, spared by the worker reconcile, and its custody belongs to an open spawn ladder, placed only for an entry hosted on its first use, emitting the agent lane member admission resolved and legacy identity entry adoption resolved effects
- `mob_declared_apply_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/actor/declared_apply.rs` — MobMachine declared apply realized by the actor: decide one verdict per declared identity from the declaration and member facts and realize it (a Dormant seat, on the entry's archived session when it has one, a same-session restamp, a rotation, a role hold or a typed refusal), refusing every identity of a candidate composition; seal a complete declared roster, marking every unlisted Declared entry whose member is seated and refusing the seal while an unseated one remains, which the one-entry unlist ends first on the seal's own step (each end named by the identity ended effect), leaving one whose spawn is in flight to a later seal, and retire each marked member with the cause Unlisted, whose start row records the mark for replay; unlist one roster-owned identity alone the same way, reading and changing no other entry, and leave it to a later unlist while a spawn, retirement, removal or held construction of it is in flight; answer a store-owned update of an archived identity, or of one awaiting its host's preparation, record only; take a Declared entry over for a host's adoption before the identity reconciler acts on its member, marking it while its member is seated so that the end of the member's retirement, whose start row records the cause HostAdopted for replay, ends the entry, ending an unseated one at once, and leaving it to the reconciler's next pass while a member step of it is in flight, and seal no entry whose identity a host's intent row names (it neither marks one nor refuses the seal for one); let an archived session record go when the session is lost or the host asked for a fresh life; an unseated cause belongs to an entry no member holds, an unlisted mark to a seated Declared entry whose member has no spawn in flight, a takeover mark to a seated Declared entry, an archived session record to an identity no member holds, and an entry awaiting its held creation was never created, emitting the identity entry declared, declared roster sealed, declared roster seal refused, identity entry unlisted, identity ended, identity entry taken over and archived session forgotten effects
- `mob_created_identity_entry_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/created_identity.rs` — MobMachine created identity entries realized by the shell at a start: recover each created entry row of the identity store from its presence and the replayed journal after the replay and before the boot plan (a present row of a seated local member records it a Created entry, a present row whose member the journal shows retired records the entry owed its seat with its member's last session as its revival record, a row pending its host's preparation records it unseated for that preparation unless the replay seats the published construction of a `constructed` one, a removed row reserves the name as a tombstone, and an unreadable row, a row the replay contradicts or a member row whose origin token this build does not know reserves the name as unreadable), then seat a created entry owed its seat again, Dormant, on its archived session under created custody, and settle the row of a published construction; no spawn takes a reserved name or the entry of another origin, a tombstoned name is never an entry or a member, and created custody belongs to an open ladder of a Created entry, never beside entry custody
- `mob_identity_change_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/identity_change.rs` — MobMachine identity changes realized by the store-owned writer: a change's commit step decides its admission on its prepared authority from the facts the shell observed there (the store's receipt of the operation, the consent's form, whether a decision's permit binds the change and admits a commit now, whether the requester is the host operator, whether an agent requester's grant is current through its prepared check at this final sink, and whether a store-owned update's expected spec is its identity's current one), records each new store-owned entry (origin Created, unseated with the cause MobMachine derives from the request's facts: its host preparation pending, hosted on its first use, held for its host's creation or its seat owed) or refuses its name typed (an unlisted roster-owned identity's archived session record holds it), and only then stages the seats and writes the change's one store transaction; a refusal anywhere leaves the prepared authority unapplied and writes nothing; one identity's removal ends a held construction of it in the same step, and its archive is refused while it awaits its host's preparation; and the host holds or releases the mob's changes
- `mob_owned_identity_edge_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/owned_edges.rs` — MobMachine owned edges realized by the shell: a store-owned identity's change declares the edges its peers list (each owned by the declaring identity, its other end an identity of either custody; an edge an identity owns already gives no second custody) and ends the edges its owner's change removes, in the change's own step, whose store transaction writes the owner's row; the host's policy reload ends an edge its peer rules now deny, naming its owner; the removal of either end ends the identity's edges in the removal's own step, whose store transaction writes the owners' rows with the tombstone; the mob's reset and destroy end every one; an owned edge is in force while both its ends are identity entries, and only an edge in force is realized by a seat, a spawn or a realization pass and refused a plain unwire, so a worker that takes an unlisted end's free name is no end of it; an archive or an unlisting of an end leaves the edge declared and unrealized, and a seat or a re-listing realizes it again; and the boot recovers each owned edge from its owner's row, as an import restores the edges of the rows it restores
- `mob_identity_adoption_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/adoption.rs` — MobMachine adoption into store custody realized by the shell: one identity change moves a roster-owned identity (seated on a local member bound to a session, or owed its seat) or a worker member (seated, local, bound to a session, spawned with no profile or model override, at the generation its host observed) into store custody as a Created entry, its member's runtime, generation and session untouched; the change's store transaction writes the identity's row (the spec, provenance adopted with its former spawner, and the owned edges the step declares from the member's current edges to identities), the member's binding row with the Created origin, whose fold makes the member a host root, and the receipt; a member step in flight, an open declared apply, a changes hold and a candidate composition adopt nothing, and any other shape is not adoptable, with its reason
- `mob_identity_downgrade_cycle_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/created_set.rs` — MobMachine downgrade cycle realized by the shell: the host operator's purge, under held identity changes, of a mob whose scan reads rows, removes the mob's rows of schema version 2 and later in one store transaction only when their digest is the export's, and never a session or a journal row, after which every identity change is refused until the mob restarts; a start whose scan reads no row of a Created entry's name reserves the name as unreadable and rowless, so nothing acts on it and no seat binds it; and the host operator's import restores each exported record (a seated local member in place, a plain one only on the session the record names, an entry owed its seat on its archived session, a pending or archived record as recorded, a tombstone, and a roster's adopted identity by the adoption's step), writing the rows, the binding rows and the receipt in one store transaction and reporting a name another holder keeps
- `mob_identity_preparation_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/identity_preparation.rs` — MobMachine host preparation realized by the shell: an identity never seated whose host's rule requires its preparation is unseated for it (a roster-owned one by the declared apply, derived again at each apply, a store-owned one by its create, from its row at a start), and a delivery to it is refused retryable; a settle without a construction commits its receipt and its row and leaves the entry owed its seat, which the shell seats Dormant from its spec or embodies for an owed kickoff, and a `constructed` preparation refuses that settle; a host asks for a held construction of the identity, an attempt the mob owns whose spawn ladder alone may open for the entry, and a settle naming that attempt, decided before its deadline and binding the identity's spec, accepts its activation, journaled by the settle's receipt; from then on no abort, expiry or newer attempt replaces it, and only the membership commit that publishes the construction or its failed publication ends it; an abort, the deadline or a refused construction ends a held attempt with the entry still pending, and an identity holds at most one attempt, emitting the construction resolved, settle resolved and construction ended effects
- `mob_identity_entry_respawn_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/actor.rs` — MobMachine refuses a fresh-life respawn of an identity entry's member in every phase an entry lives in, realized by the actor: the respawn routes on that verdict, respawning an entry's member on its own session, and the retire-then-spawn admission answers the refusal typed, emitting the respawn refused effect
- `mob_rotation_target_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/actor/dormant_seat.rs` — MobMachine rotation targets realized by the actor: a same-session successor starts its retirement archive-only on the member's kept binding with its rotation recorded in one step, and its terminal seats the next incarnation Dormant on the same session after the shell released the runtime and kept the session; a restart records a rotation again from its retirement's start row and re-drives it; the intent and its target are recorded together, and a same-session rotation keeps its binding
- `mob_build_delivery_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/actor/member_wake.rs` — MobMachine fences new deliveries to the exact live registration that owes release after a build edit
- `mob_scoped_release_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/actor/member_wake.rs` — MobMachine scoped member release realized by the actor: a release scoped to a member incarnation that is not the current one on its session is classified stale and releases nothing
- `mob_member_release_close_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/actor/member_wake.rs` — MobMachine member release close realized by the actor: the incarnation whose registration a release closes is marked as closing in the step that starts the close, no runtime retire is routed to it while the mark stands, and the close's commit reports its end, a closed registration making the member dormant whatever a release of that registration would be answered by then and a close that closed nothing ending the mark alone
- `mob_placed_retirement_quiesce_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/actor/retirement_io.rs` — MobMachine placed member retirement quiesce realized by the actor: the retiring incarnation of a host-owned member is marked as requested in the step that starts the stage that asks its host to quiesce it, the step that ends the stage records how the quiesce ended, and the arms that authorize that member's trust cleanups require the recorded outcome
- `mob_flow_fault_topology_escalation_authority` (machine `MobMachine`): `crates/meerkat-mob/src/runtime/flow.rs` — MobMachine flow-step fault, topology-edge, and supervisor-escalation classifiers owned by the flow engine: classify step output fault retry or terminal malformed json into a step fault disposition; evaluate topology edge rule allow deny or default into a policy decision verdict; and escalate to supervisor target found with a real supervisor identity or no eligible target, emitting the step output fault classified, topology edge verdict resolved, supervisor escalation requested, and supervisor escalation failed effects

### Scenarios
- `coordination-board-records-and-overlap` — record coordination work intent and resource claim, update coordination work intent and resource claim status across planned active blocked completed cancelled released expired, and observe coordination resource claim overlap with recomputed revision and event sequence
- `spawn-work-terminal` — member spawn, ensure member, reconcile, runtime-ready observation, work submission, and terminal work closure
- `retire-recover-destroy` — member retires, the retire of an absent identity is answered in every phase, durable incarnation recovery preserves monotone identity history, stops/stopped, resumes, shuts down, and destroys cleanly
- `explicit-resume-records-held-member-dormant` — In a running or stopped mob, a resume that finds a marked live member without a session records it dormant and emits the owner-ended effect. Repeating the input leaves the state unchanged and emits nothing (meerkat-mob test a_marked_live_member_the_resume_found_without_a_session_is_recorded_dormant_and_stays_held).
- `member-custody-degraded` — a mob start that cannot restore a seated member's custody for a cause of the member's own records the member degraded (the restore and its cause) in every live phase, a later record replaces the cause, a re-attempt that restores it resolves the record, a record for an unseated identity or in a destroyed mob changes nothing, and an ended seat or a destroy takes the record (crates/meerkat-machine-schema/tests/mob_machine_member_custody_region.rs)
- `placed-spawn-member-work-orders` — a placed spawn that requires member work orders is refused on a host that did not declare them, after the refusals of the capabilities before it and before the checks that follow it, and admitted on a host that declared them; the admitted spawn records the member, a placed spawn that requires nothing forgets it, and a host cannot drop its declaration while such a member is placed there (meerkat-machine-kernels test target mob_host_member_work_orders)
- `wiring-and-session-binding` — wire and unwire members, enforce known identity for session bindings, expose pending spawn, member session binding changed, and wiring lifecycle notices
- `flow-and-run-lifecycle` — run flow, start flow, create run, create frame seed, create loop seed, project frame phase, project loop state, start run, complete flow, finish run, mark completed, kickoff resolve started or failed, kickoff clear, flow terminalized, and force cancel running work
- `event-subscriptions-and-notices` — subscribe agent, all agent, and mob events; emit member, run, flow, progress, terminal, and wiring notices
- `orchestrator-coordinator-cleanup` — initialize, stop, resume, and destroy orchestrator; bind or unbind coordinator; begin and finish cleanup; notify coordinator and escalate supervisor
- `owner-bridge-cleanup` — bind owner bridge session, owner bridge cleanup requires owner, implicit delegation requires owner, and recover owner bridge session authority for archive cleanup; clear owner archive cleanup by the host, owner archive cleanup cleared requires owed cleanup, and recover owner archive cleanup cleared
- `operator-provenance-and-peer-input` — record operator action provenance, trust operation peer, admit peer input, append failure ledger, surface peer-exposed member inputs, and resolve operator create mob admission and profile mutation admission verdicts the tool surface mirrors
- `membership-admission-respawn-reconcile-rebind-timeout` — probe member admission duplicate or admitted, compute respawn generation, reconcile desired members to spawn retain or retire emitting member spawn required member retain required and member retire required, set and observe external member rebind capability available or unavailable, classify turn timeout disposition detached canceled or retryable, and seed orphan budget
- `flow-fault-topology-supervisor-escalation` — classify step output fault retry or terminal malformed json into a step fault disposition, evaluate topology edge rule allow deny or default into a policy decision verdict resolved, and escalate to supervisor target found with eligible supervisor identity or no eligible target emitting supervisor escalation requested or failed
