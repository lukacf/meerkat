#![allow(clippy::expect_used)]

use std::collections::BTreeSet;

use meerkat_machine_codegen::{
    GENERATED_COVERAGE_END, GENERATED_COVERAGE_START, MachineKernelRenderError,
    merge_mapping_document, render_composition_ci_cfg, render_composition_driver,
    render_composition_mapping_coverage, render_composition_module,
    render_composition_semantic_model, render_composition_witness_cfg, render_generated_kernel_mod,
    render_machine_ci_cfg, render_machine_contract_markdown,
    render_machine_kernel_module as try_render_machine_kernel_module,
    render_machine_mapping_coverage, render_machine_module, render_machine_semantic_model,
};
use meerkat_machine_schema::catalog::dsl::{
    dsl_auth_machine as auth_machine, dsl_durable_decision_machine as durable_decision_machine,
    dsl_meerkat_machine as meerkat_machine, dsl_mob_machine as mob_machine,
    dsl_occurrence_lifecycle_machine as occurrence_lifecycle,
    dsl_schedule_lifecycle_machine as schedule_lifecycle,
    dsl_session_document_machine as session_document_machine,
    dsl_tool_grant_lifecycle_machine as tool_grant_lifecycle_machine,
    dsl_workgraph_lifecycle_machine as workgraph_lifecycle,
};
use meerkat_machine_schema::catalog::{
    adaptive_mob_bundle_composition, canonical_composition_coverage_manifests,
    canonical_machine_coverage_manifests, meerkat_mob_seam_composition,
    schedule_bundle_composition, schedule_runtime_bundle_composition,
};
use meerkat_machine_schema::identity::{EnumVariantId, RustTypeAtom};
use meerkat_machine_schema::{
    CompositionDriver, CompositionDriverRustBinding, DriverDispatchRoute, Expr, MachineSchema,
    RouteTargetKind, TriggerMatch, Update, WatchedEffect, canonical_machine_schemas,
};

fn render_machine_kernel_module(schema: &MachineSchema) -> String {
    try_render_machine_kernel_module(schema).expect("machine kernel rendering must succeed")
}

#[test]
fn renders_canonical_meerkat_machine_fixture_with_stable_sections() {
    let rendered = render_machine_module(&meerkat_machine());

    assert!(rendered.starts_with("---- MODULE Machine_MeerkatMachine ----"));
    assert!(rendered.contains(
        "STATE\n  phase : {\"Initializing\", \"Idle\", \"Attached\", \"Running\", \"Retired\", \"Stopped\", \"Destroyed\"}"
    ));
    assert!(rendered.contains("INPUTS\n  MeerkatMachineInput = {"));
    assert!(rendered.contains("SIGNALS\n  MeerkatMachineSignal = {"));
    for required in [
        "\"RegisterSession\"",
        "\"UnregisterSession\"",
        "\"PrepareBindings\"",
        "\"InterruptCurrentRun\"",
        "\"CancelAfterBoundary\"",
        "\"PublishCommittedVisibleSet\"",
        "\"SetPeerIngressContext\"",
        "\"AcceptWithCompletion\"",
        "\"AcceptWithoutWake\"",
        "\"StagePersistentFilter\"",
        "\"RequestDeferredTools\"",
        "\"AbortAll\"",
        "\"Wait\"",
        "\"Prepare\"",
        "\"Commit\"",
        "\"Fail\"",
    ] {
        assert!(
            rendered.contains(required),
            "rendered MeerkatMachine module should include input {required}"
        );
    }
    let required = "\"Initialize\"";
    assert!(
        rendered.contains(required),
        "rendered MeerkatMachine module should include signal {required}"
    );
    assert!(rendered.contains("TRANSITIONS\n  Initialize"));
    assert!(rendered.contains("PrepareBindings"));
    assert!(rendered.ends_with("====\n"));
}

#[test]
fn tla_renderer_abstracts_u64_max_literals_for_tlc() {
    let model =
        render_machine_semantic_model(&meerkat_machine()).expect("render machine semantic model");
    let cfg = render_machine_ci_cfg(&meerkat_machine(), false).expect("valid CI CFG");

    assert!(
        !model.contains("18446744073709551615"),
        "TLC rejects u64::MAX-sized literals in the model body"
    );
    assert!(
        !model.contains("2147483647"),
        "the model must use the explicit RustU64Max boundary, not a hidden literal rewrite"
    );
    assert!(model.contains("CONSTANTS"));
    assert!(model.contains("RustU64Max"));
    assert!(model.contains("RustU64Max - now_ms"));
    assert!(
        cfg.contains("RustU64Max = 2147483647"),
        "TLC-safe finite value belongs in cfg, not in expression rendering"
    );
}

#[test]
fn renders_canonical_mob_machine_fixture_with_identity_native_inputs() {
    let rendered = render_machine_module(&mob_machine());

    assert!(rendered.starts_with("---- MODULE Machine_MobMachine ----"));
    assert!(
        rendered
            .contains("STATE\n  phase : {\"Running\", \"Stopped\", \"Completed\", \"Destroyed\"}")
    );
    assert!(rendered.contains("INPUTS\n  MobMachineInput = {"));
    assert!(rendered.contains("SIGNALS\n  MobMachineSignal = {"));
    for required in [
        // `Spawn` was decomposed into the machine-driven spawn-exec ladder.
        "\"BeginSpawnExec\"",
        "\"CommitSpawnMembership\"",
        "\"SubmitWork\"",
        "\"RunFlow\"",
        "\"ForceCancel\"",
    ] {
        assert!(rendered.contains(required));
    }
    for required in ["\"ObserveRuntimeReady\"", "\"StartRun\"", "\"FinishRun\""] {
        assert!(rendered.contains(required));
    }
    assert!(rendered.contains("AgentIdentity"));
    assert!(!rendered.contains("MeerkatId"));
}

#[test]
fn renders_the_ci_profile_samples_in_contract_markdown() {
    let contract = |schema: &MachineSchema| {
        let coverage = canonical_machine_coverage_manifests()
            .into_iter()
            .find(|coverage| coverage.machine == schema.machine)
            .expect("machine coverage manifest");
        render_machine_contract_markdown(schema, &coverage)
    };
    let rendered = contract(&durable_decision_machine());
    let expected = "\n## CI Profile Samples\nThe CI profile samples `Decide`.`carried_audience` as \
         `{Some(\"alpha\")}`, `Decide`.`carried_digest` as `{Some(\"alpha\")}`, \
         `Decide`.`carried_complete` as `{FALSE}` and `Decide`.`carried_link_served_digest` as \
         `{Some(\"alpha\")}`; the Deep profile and every composition explore each field's whole \
         domain.\n\n## Signals\n";
    assert!(
        rendered.contains(expected),
        "DurableDecisionMachine's contract states its CI samples after its inputs:\n{rendered}"
    );
    assert!(
        !contract(&session_document_machine()).contains("## CI Profile Samples"),
        "a machine with no CiSamples declaration renders no such section"
    );
}

#[test]
fn renders_mob_spawn_command_plan_in_contract_markdown() {
    let schema = mob_machine();
    let coverage = canonical_machine_coverage_manifests()
        .into_iter()
        .find(|coverage| coverage.machine == schema.machine)
        .expect("mob machine coverage manifest");
    let rendered = render_machine_contract_markdown(&schema, &coverage);

    for required in [
        "### `AuthorizedMobSpawnStart`",
        "- Authority: `PendingSpawnOperationOwnerAuthorized`",
        "- Source Inputs: `CancelPendingSpawn`",
        "- Source Signals: `StageSpawn`, `CompleteSpawn`",
        "- Command Effects: `PendingSpawnOperationOwnerAuthorized`, `ExposePendingSpawn`, `EmitMemberLifecycleNotice`",
        "`PendingSpawnOperationOwnerAuthorized` via `PendingSpawnOperationOwnerAuthorized` (LocalPendingSpawnOwner) states: `Authorized`, `Attempted`, `Realized`, `Failed`, `Cancelled`, `Abandoned`",
        "`EmitMemberLifecycleNotice` via `CompleteSpawn` (LocalSpawnCompletion) states: `Authorized`, `Attempted`, `Realized`, `Failed`, `Cancelled`, `Abandoned`",
        "### `CanStartSpawn`",
        "- Authority: `CanStartSpawn`",
        "### `SpawnStarted`",
        "- Authority: `SpawnStarted`",
        "### `SpawnEffect`",
        "- Authority: `SpawnEffect`",
        "### `FailSpawn`",
        "- Authority: `FailSpawn`",
    ] {
        assert!(
            rendered.contains(required),
            "MobMachine contract markdown must expose `{required}`:\n{rendered}"
        );
    }
}

#[test]
fn mob_native_tla_helpers_escape_state_field_parameter_names() {
    let rendered =
        render_machine_semantic_model(&mob_machine()).expect("render machine semantic model");

    assert!(rendered.contains(
        "mob_machine_identity_has_session_binding(arg_member_session_bindings, agent_identity) =="
    ));
    assert!(rendered.contains("agent_identity \\in DOMAIN arg_member_session_bindings"));
    assert!(rendered.contains(
        "mob_machine_session_bound_live_runtime_ids_match(arg_identity_to_runtime, arg_member_session_bindings, arg_live_runtime_ids, expected_runtime_ids) =="
    ));
    assert!(
        rendered
            .contains("LET eligible_ids == { candidate \\in DOMAIN arg_member_session_bindings :")
    );
    assert!(rendered.contains(
        "IN expected_runtime_ids = { arg_identity_to_runtime[id] : id \\in eligible_ids }"
    ));
    assert!(rendered.contains(
        "mob_machine_member_peer_overlay(arg_wiring_edges, arg_member_peer_endpoints, arg_external_peer_edges, agent_identity) =="
    ));
    assert!(rendered.contains("LET outgoing_edges == { edge \\in arg_wiring_edges :"));
    assert!(!rendered.contains(
        "mob_machine_identity_has_session_binding(member_session_bindings, agent_identity) =="
    ));
    assert!(!rendered.contains(
        "mob_machine_member_peer_overlay(wiring_edges, member_peer_endpoints, external_peer_edges, agent_identity) =="
    ));
    assert!(!rendered.contains(": edge \\in arg_wiring_edges /\\"));
}

#[test]
fn seam_tla_renders_mob_external_peer_native_projection_helpers() {
    let rendered = render_composition_semantic_model(&meerkat_mob_seam_composition())
        .expect("render composition semantic model");
    let cfg = render_composition_ci_cfg(&meerkat_mob_seam_composition(), false);

    assert!(
        rendered
            .contains("mob__mob_machine_external_peer_edge_peer_id(edge) == edge.endpoint.peer_id")
    );
    assert!(rendered.contains(
        "mob__entry_packet__mob_machine_external_peer_edge_peer_id(edge) == edge.endpoint.peer_id"
    ));
    assert!(
        rendered.contains("RustU64Max") && cfg.contains("RustU64Max = 2147483647"),
        "composition model and cfg should carry the explicit u64::MAX TLC boundary"
    );
}

#[test]
fn renders_kernel_seam_composition_with_routes() {
    let rendered = render_composition_module(&meerkat_mob_seam_composition());

    assert!(rendered.starts_with("---- MODULE Composition_meerkat_mob_seam ----"));
    assert!(rendered.contains(
        "binding_request_reaches_meerkat == mob.RequestRuntimeBinding -> meerkat.PrepareBindings (Input) [Immediate]"
    ));
    assert!(rendered.contains("ROUTES"));
    assert!(rendered.ends_with("====\n"));
}

#[test]
fn renders_kernel_seam_composition_with_namespaced_mob_native_helpers() {
    let rendered = render_composition_semantic_model(&meerkat_mob_seam_composition())
        .expect("render composition semantic model");

    for helper in [
        "mob__mob_machine_external_peer_edge_has_matching_key(edges_by_key, edge) ==",
        "mob__mob_machine_external_peer_key_matches_edge(key, edge) ==",
        "mob__entry_packet__mob_machine_external_peer_key_matches_edge(key, edge) ==",
        "mob__mob_machine_external_peer_identity_absent(edges, agent_identity) ==",
        "mob__mob_machine_identity_has_session_binding(arg_member_session_bindings, agent_identity) ==",
        "mob__mob_machine_remote_turn_custody_admits(pending, committed, resolved, candidate) ==",
        "mob__entry_packet__mob_machine_remote_turn_custody_admits(pending, committed, resolved, candidate) ==",
        "mob__mob_machine_member_peer_endpoint_peer_id(endpoint) ==",
        "mob__mob_machine_placed_cleanup_absent_for_identity(arg_obligations, arg_agent_identity) ==",
        "mob__mob_machine_placed_cleanup_obligation(arg_agent_identity, arg_spawn_id, arg_generation, arg_fence_token, arg_provision_operation_id, arg_operation_owner_session_id, arg_expected_phase) ==",
        "mob__entry_packet__mob_machine_placed_cleanup_absent_for_identity(arg_obligations, arg_agent_identity) ==",
        "mob__entry_packet__mob_machine_placed_cleanup_obligation(arg_agent_identity, arg_spawn_id, arg_generation, arg_fence_token, arg_provision_operation_id, arg_operation_owner_session_id, arg_expected_phase) ==",
        "mob__mob_machine_run_step_status_after_set(",
        "mob__mob_machine_run_step_status_after_cancel_unfinished(",
        "mob__mob_machine_run_step_bool_after_set(",
        "mob__mob_machine_run_step_condition_result_after_set(",
        "mob__mob_machine_run_step_u64_after_set(",
        "mob__mob_machine_run_step_u64_after_increment(",
        "mob__mob_machine_run_retry_count_after_increment(",
        "mob__mob_machine_frame_node_bool_after_set(",
        "mob__mob_machine_node_terminal(status) ==",
        "mob__mob_machine_step_status_from_frame_node_status(status) ==",
        "mob__mob_machine_frame_node_status_after_admit(",
        "mob__mob_machine_frame_ready_queue_after_admit(",
        "mob__mob_machine_frame_node_status_after_terminal_branch(",
        "mob__mob_machine_frame_node_status_after_terminal_dependencies(",
        "mob__mob_machine_frame_node_status_after_terminal(",
        "mob__mob_machine_frame_ready_queue_after_terminal(",
    ] {
        assert!(
            rendered.contains(helper),
            "composition model must define namespaced MobMachine native helper `{helper}`"
        );
    }

    assert!(
        rendered.contains(
            "Cardinality(pending) + Cardinality(committed) + Cardinality(resolved) < 4096"
        ) && rendered.contains("same_member_host_count < 256")
            && rendered.contains("row.dispatch_sequence # candidate.dispatch_sequence")
            && rendered.contains(
                "\\lnot (/\\ row.agent_identity = candidate.agent_identity /\\ row.host_id = candidate.host_id /\\ row.generation = candidate.generation /\\ row.fence_token = candidate.fence_token /\\ row.input_id = candidate.input_id)"
            ),
        "composition model must preserve the Rust remote-turn custody admission limits and uniqueness check"
    );
    assert!(
        rendered.contains("provision_operation_id |-> arg_provision_operation_id")
            && rendered.contains("operation_owner_session_id |-> arg_operation_owner_session_id"),
        "placed-cleanup TLA records must retain the full durable operation tuple"
    );
}

#[test]
fn adaptive_bundle_scopes_obligations_by_producer_instance() {
    let rendered = render_composition_semantic_model(&adaptive_mob_bundle_composition())
        .expect("render adaptive composition semantic model");

    for symbol in [
        "obligation_control_mob_mob_destroying_session_ingress",
        "obligation_layer_mob_mob_destroying_session_ingress",
        "NoOpenObligationsOnTerminal_control_mob_mob_destroying_session_ingress ==",
        "NoOpenObligationsOnTerminal_layer_mob_mob_destroying_session_ingress ==",
        "OwnerFeedback_control_mob_mob_destroying_session_ingress_SessionIngressDetachedForMobDestroy ==",
        "OwnerFeedback_control_mob_mob_destroying_session_ingress_SessionIngressDetachFailedForMobDestroy ==",
        "OwnerFeedback_layer_mob_mob_destroying_session_ingress_SessionIngressDetachedForMobDestroy ==",
        "OwnerFeedback_layer_mob_mob_destroying_session_ingress_SessionIngressDetachFailedForMobDestroy ==",
    ] {
        assert!(
            rendered.contains(symbol),
            "adaptive composition model must scope obligation symbol `{symbol}` by producer instance"
        );
    }

    for stale_symbol in [
        "obligation_mob_destroying_session_ingress",
        "NoOpenObligationsOnTerminal_mob_destroying_session_ingress ==",
        "OwnerFeedback_mob_destroying_session_ingress_",
    ] {
        assert!(
            !rendered.contains(stale_symbol),
            "adaptive composition model must not render unscoped obligation symbol `{stale_symbol}`"
        );
    }
}

#[test]
fn renders_composition_witness_fairness_in_tlc_safe_chunks() {
    let rendered = render_composition_semantic_model(&meerkat_mob_seam_composition())
        .expect("render composition semantic model");

    assert!(!rendered.contains("WitnessFairness_basic_round_trip_1 =="));
    assert!(!rendered.contains("    /\\ WitnessFairness_basic_round_trip_1"));
    assert!(rendered.contains("WitnessScriptComplete_basic_round_trip =="));
    let basic_completion = rendered
        .split("WitnessScriptComplete_basic_round_trip ==")
        .nth(1)
        .and_then(|tail| {
            tail.split("WitnessNoPrematureStutter_basic_round_trip ==")
                .next()
        })
        .expect("basic completion section");
    assert!(
        basic_completion.contains("Len(witness_remaining_script_inputs) = 0")
            && basic_completion
                .contains("~(witness_current_script_input \\in SeqElements(pending_inputs))")
            && basic_completion.contains("Len(pending_routes) = 0")
            && basic_completion
                .contains("\\E packet \\in delivered_routes : packet.route = \"runtime_bound_reaches_mob\"")
            && basic_completion.contains(
                "\\E packet \\in observed_transitions : /\\ packet.machine = \"meerkat\" /\\ packet.transition = \"IngestAttached\""
            )
            && !basic_completion.contains("Len(pending_inputs) = 0"),
        "completion should prove the scripted inputs and routes are drained without requiring terminal routed inputs to be consumed:\n{basic_completion}"
    );
    assert!(rendered.contains(
        "WitnessNoPrematureStutter_basic_round_trip ==\n    \\/ WitnessScriptComplete_basic_round_trip\n    \\/ model_step_count' # model_step_count"
    ));
    assert!(rendered.contains(
        "WitnessSpec_basic_round_trip ==\n    /\\ WitnessInit_basic_round_trip\n    /\\ [] [WitnessNext_basic_round_trip]_vars"
    ));
    assert!(rendered.contains(
        "WitnessSatisfiedStutter_basic_round_trip ==\n    /\\ WitnessScriptComplete_basic_round_trip"
    ));
    assert!(rendered.contains(
        "WitnessRouteObserved_basic_round_trip_binding_request_reaches_meerkat == WitnessScriptComplete_basic_round_trip => (RouteObserved_binding_request_reaches_meerkat)"
    ));
    let seam = meerkat_mob_seam_composition();
    let basic_witness = seam
        .witnesses
        .iter()
        .find(|witness| witness.name.as_str() == "basic_round_trip")
        .expect("basic round trip witness");
    let basic_cfg = render_composition_witness_cfg(&seam, basic_witness);
    assert!(
        basic_cfg.contains("INVARIANTS")
            && basic_cfg.contains(
                "  WitnessRouteObserved_basic_round_trip_binding_request_reaches_meerkat"
            )
            && basic_cfg.contains("ACTION_CONSTRAINTS")
            && basic_cfg.contains("  WitnessNoPrematureStutter_basic_round_trip")
            && !basic_cfg.contains("PROPERTIES"),
        "explicit seam witness cfg should check observations as guarded invariants and reject pre-completion stutter via an action constraint:\n{basic_cfg}"
    );
    let seam_witness_next = rendered
        .split("WitnessNext_basic_round_trip ==")
        .nth(1)
        .and_then(|tail| tail.split("WitnessNext_retire_runtime_path ==").next())
        .expect("seam basic witness next section");
    assert!(
        !seam_witness_next.contains("CoreNext")
            && seam_witness_next.contains("meerkat_RegisterSessionIdle")
            && seam_witness_next.contains("mob_AuthorizeSpawnProfileRunning")
            && seam_witness_next.contains("mob_BeginSpawnExecFresh")
            && seam_witness_next.contains("mob_CommitSpawnMembershipFresh")
            && seam_witness_next.contains("meerkat_PrepareBindingsIdle")
            && seam_witness_next.contains("mob_SubmitWorkRunningExternal")
            && seam_witness_next.contains("meerkat_IngestAttached")
            && seam_witness_next.contains("WitnessSatisfiedStutter_basic_round_trip"),
        "meerkat_mob_seam witness must be scripted through concrete seam transitions, not CoreNext:\n{seam_witness_next}"
    );
    // MeerkatMachine starts in Initializing, so the script first delivers the
    // Initialize signal, then ordinary session registration (never a
    // phase-shaped recovery input).
    assert!(
        rendered.contains(
            "WitnessInit_basic_round_trip ==\n    /\\ BaseInit\n    /\\ pending_inputs = <<[machine |-> \"meerkat\", variant |-> \"Initialize\""
        ) && rendered.contains(
            "/\\ witness_remaining_script_inputs = <<[machine |-> \"meerkat\", variant |-> \"RegisterSession\""
        ),
        "seam witness must initialize the meerkat machine, then preload ordinary session registration rather than phase-shaped recovery"
    );
    let seam_destroy_witness_next = rendered
        .split("WitnessNext_destroy_runtime_path ==")
        .nth(1)
        .and_then(|tail| tail.split("CiStateConstraint ==").next())
        .expect("seam destroy witness next section");
    assert!(
        !seam_destroy_witness_next.contains("CoreNext")
            && seam_destroy_witness_next.contains("mob_DestroyMob")
            && seam_destroy_witness_next.contains("meerkat_Destroy")
            && !seam_destroy_witness_next.contains("mob_ObserveRuntimeDestroyed"),
        "destroy seam witness must use the signal transition that emits RequestRuntimeDestroy; RuntimeDestroyed is a delivered terminal route, not a consumable post-destroy mob transition:\n{seam_destroy_witness_next}"
    );

    let adaptive = render_composition_semantic_model(&adaptive_mob_bundle_composition())
        .expect("render adaptive composition semantic model");
    let witness_next = adaptive
        .split("WitnessNext_layer_terminal_feedback ==")
        .nth(1)
        .and_then(|tail| tail.split("CiStateConstraint ==").next())
        .expect("adaptive witness next section");
    assert!(
        !witness_next.contains("CoreNext"),
        "witness specs must use a bounded transition relation instead of the full composition CoreNext"
    );
    assert!(
        witness_next.contains("DeliverQueuedRoute")
            && witness_next.contains("layer_mob_ClassifyFlowRunPublicResultSuccessRunning")
            && !witness_next.contains("QuiescentStutter")
            && witness_next.contains("WitnessSatisfiedStutter_layer_terminal_feedback"),
        "adaptive witness next must include route delivery, expected source transition, and terminal witness stutter without a pre-satisfaction quiescent loop:\n{witness_next}"
    );
    assert!(
        adaptive.contains(
            "RouteObserved_layer_terminal_reaches_adaptive_kernel == \\E packet \\in delivered_routes : packet.route = \"layer_terminal_reaches_adaptive_kernel\""
        ),
        "witness route observation must require delivered route state, not merely declared coverage"
    );
    assert!(
        !adaptive.contains("WitnessFairness_layer_terminal_feedback_1 =="),
        "adaptive witness fairness should stay bounded to the scripted route proof"
    );
    assert!(adaptive.contains(
        "WitnessNoPrematureStutter_layer_terminal_feedback ==\n    \\/ WitnessScriptComplete_layer_terminal_feedback\n    \\/ model_step_count' # model_step_count"
    ));

    let schedule = render_composition_semantic_model(&schedule_bundle_composition())
        .expect("render schedule composition semantic model");
    let route_only_witness = schedule
        .split("WitnessNext_revision_supersede_route ==")
        .nth(1)
        .and_then(|tail| {
            tail.split("WitnessNext_occurrence_supersede_ack_route ==")
                .next()
        })
        .expect("schedule revision supersede witness next section");
    assert!(
        !route_only_witness.contains("CoreNext")
            && route_only_witness.contains("schedule_ReviseActive")
            && route_only_witness.contains("WitnessSatisfiedStutter_revision_supersede_route"),
        "schedule route witnesses must be scripted through the producer transition, not the full composition CoreNext:\n{route_only_witness}"
    );
    assert!(
        schedule.contains(
            "WitnessInit_revision_supersede_route ==\n    /\\ BaseInit\n    /\\ pending_inputs = <<[machine |-> \"schedule\", variant |-> \"Revise\""
        ),
        "revision supersede witness must preload the schedule Revise input that produces its expected route"
    );
}

#[test]
fn renders_machine_mapping_coverage_with_named_items() {
    let coverage = canonical_machine_coverage_manifests()
        .into_iter()
        .find(|item| item.machine.as_str() == "MeerkatMachine")
        .expect("meerkat coverage");
    let rendered = render_machine_mapping_coverage(&meerkat_machine(), &coverage);

    assert!(rendered.contains("## Generated Coverage"));
    assert!(rendered.contains("### Code Anchors"));
    assert!(rendered.contains("### Scenarios"));
    assert!(rendered.contains("### Transitions"));
    assert!(rendered.contains("- `PrepareBindingsInitializing`"));
    assert!(rendered.contains("- `bind-run-boundary-terminal`"));
}

#[test]
fn renders_composition_mapping_coverage_with_routes() {
    let coverage = canonical_composition_coverage_manifests()
        .into_iter()
        .find(|item| item.composition.as_str() == "meerkat_mob_seam")
        .expect("kernel seam coverage");
    let rendered = render_composition_mapping_coverage(&meerkat_mob_seam_composition(), &coverage);

    assert!(rendered.contains("### Code Anchors"));
    assert!(rendered.contains("### Scenarios"));
    assert!(rendered.contains("### Routes"));
    assert!(rendered.contains("- `binding_request_reaches_meerkat`"));
    assert!(rendered.contains("- `work_request_reaches_meerkat`"));
}

#[test]
fn merges_mapping_document_by_appending_and_replacing_generated_block() {
    let coverage = canonical_machine_coverage_manifests()
        .into_iter()
        .find(|item| item.machine.as_str() == "MeerkatMachine")
        .expect("meerkat coverage");
    let generated = render_machine_mapping_coverage(&meerkat_machine(), &coverage);

    let appended = merge_mapping_document(
        Some("# MeerkatMachine Mapping Note\n\nManual text."),
        "MeerkatMachine",
        &generated,
    );
    assert!(appended.contains("Manual text."));
    assert!(appended.contains(GENERATED_COVERAGE_START));
    assert!(appended.contains("- `PrepareBindingsInitializing`"));
    assert!(appended.contains(GENERATED_COVERAGE_END));

    let existing = format!(
        "# MeerkatMachine Mapping Note\n\nManual text.\n\n{GENERATED_COVERAGE_START}\nold block\n{GENERATED_COVERAGE_END}\n"
    );
    let replaced = merge_mapping_document(Some(&existing), "MeerkatMachine", &generated);
    assert!(!replaced.contains("old block"));
    assert!(replaced.contains("Manual text."));
    assert!(replaced.contains("- `PrepareBindingsInitializing`"));
}

#[test]
fn typed_kernel_module_contract_rejects_legacy_kernel_surface() {
    let rendered = render_machine_kernel_module(&meerkat_machine());

    for forbidden in [
        "KernelState",
        "KernelInput",
        "KernelSignal",
        "KernelEffect",
        "KernelValue",
        "TransitionOutcome",
        "evaluate_helper(",
        "GeneratedMachineKernel::new",
        "pub fn transition<C: Context>(",
        "pub fn transition_signal<C: Context>(",
    ] {
        assert!(
            !rendered.contains(forbidden),
            "typed kernel module contract should not mention `{forbidden}`:\n{rendered}"
        );
    }

    for required in [
        "pub struct State",
        "pub enum Phase",
        "pub enum Input",
        "pub enum InputKind",
        "pub enum Signal",
        "pub enum SignalKind",
        "pub enum Effect",
        "pub enum EffectKind",
        "pub enum TransitionId",
        "pub enum GuardId",
        "pub enum HelperId",
        "pub struct Outcome",
        "pub enum TransitionError",
        "pub enum TransitionRefusal",
        "pub enum KernelError",
        "pub trait Context",
        "pub struct EmptyContext",
        "pub fn initial_state() -> State",
        "pub mod helpers",
    ] {
        assert!(
            rendered.contains(required),
            "typed kernel module contract should contain `{required}`:\n{rendered}"
        );
    }
}

#[test]
fn generated_meerkat_transition_enum_order_is_decoupled_from_dispatch_order() {
    let schema = meerkat_machine();
    let draining_dispatch_index = schema
        .transitions
        .iter()
        .position(|transition| {
            transition.name.as_ref() == "RegisterSessionRefusedUnregisterDrainingIdle"
        })
        .expect("draining registration transition must exist");
    let later_registration_dispatch_index = schema
        .transitions
        .iter()
        .position(|transition| transition.name.as_ref() == "RegisterSessionResumesStopped")
        .expect("stopped registration transition must exist");
    assert!(
        draining_dispatch_index < later_registration_dispatch_index,
        "schema transition order must retain first-match dispatch semantics"
    );

    let rendered = render_machine_kernel_module(&schema);
    let old_final = rendered
        .find("    ResolveTurnSurfaceResultStructuredOutputValidationFailedHardFailureIdle,")
        .expect("old final TransitionId must be rendered");
    let appended = rendered
        .find("    RegisterSessionRefusedUnregisterDrainingIdle,")
        .expect("appended TransitionId must be rendered");
    assert!(
        old_final < appended,
        "new TransitionId variants must be emitted after every pre-0.8.24 variant"
    );
}

/// SessionDocumentMachine's `TransitionId` variants as 0.9.8 published them,
/// in order (`ClassifyDurableTailContinuable` last, at index 116).
const SESSION_DOCUMENT_TRANSITIONS_0_9_8: [&str; 117] = [
    "MarkSessionInitialTurnPendingInactiveOrPending",
    "MarkSessionInitialTurnPendingConsumed",
    "StartSessionInitialTurnPending",
    "StartSessionInitialTurnInactive",
    "StartSessionInitialTurnConsumed",
    "ResolveSessionFirstTurnOverridesAllowed",
    "ResolveSessionFirstTurnOverridesDenied",
    "StageSessionInitialPromptStore",
    "StageSessionInitialPromptClear",
    "StageSessionToolResults",
    "ConsumeSessionDeferredInputsPending",
    "ConsumeSessionDeferredInputsInactive",
    "ConsumeSessionDeferredInputsConsumed",
    "RestoreSessionConsumedInputs",
    "RestoreSessionConsumedInputsNoPhaseRollback",
    "RecoverSessionFirstTurnPhase",
    "ResolveRealtimeItemObservedDiscardedAssistant",
    "ResolveRealtimeItemObservedPresent",
    "ResolveRealtimeItemSkipped",
    "ResolveRealtimeUserTranscriptFinalEmpty",
    "ResolveRealtimeUserTranscriptFinalStore",
    "ResolveRealtimeUserTranscriptFinalReplayOrConflict",
    "ResolveRealtimeUserContentIdentityInvalid",
    "ResolveRealtimeUserContentIdentityUnmaterializedPredecessor",
    "ResolveRealtimeUserContentIdentityConflict",
    "ResolveRealtimeUserContentIdentityReplay",
    "ResolveRealtimeUserContentIdentityCommitNew",
    "ResolveRealtimeUserContentBlobStageNew",
    "ResolveRealtimeUserContentBlobStageReuseExact",
    "ResolveRealtimeUserContentBlobStageRejectOccupied",
    "ResolveRealtimeUserContentBlobRecoveryNone",
    "ResolveRealtimeUserContentBlobRecoveryExact",
    "ResolveRealtimeUserContentBlobRecoveryCommitVerified",
    "ResolveRealtimeUserContentBlobRecoveryClearInvalid",
    "ResolveRealtimeUserContentBlobFinalizeNone",
    "ResolveRealtimeUserContentBlobFinalizeClearCommitted",
    "ResolveRealtimeUserContentBlobFinalizeRejectMismatch",
    "ResolveRealtimeUserContentFinalEmpty",
    "ResolveRealtimeUserContentFinalStore",
    "ResolveRealtimeUserContentFinalReplayOrConflict",
    "ResolveRealtimeAssistantDeltaInvalidOrDuplicate",
    "ResolveRealtimeAssistantDeltaDiscarded",
    "ResolveRealtimeAssistantDeltaLaneConflict",
    "ResolveRealtimeAssistantDeltaAccepted",
    "ResolveRealtimeAssistantReplacementInvalid",
    "ResolveRealtimeAssistantReplacementDiscarded",
    "ResolveRealtimeAssistantReplacementLocked",
    "ResolveRealtimeAssistantReplacementLaneConflict",
    "ResolveRealtimeAssistantReplacementAccepted",
    "ResolveRealtimeAssistantTurnCompletedInvalid",
    "ResolveRealtimeAssistantTurnCompletedDiscard",
    "ResolveRealtimeAssistantTurnCompletedToolUse",
    "ResolveRealtimeAssistantTurnCompletedRecord",
    "ResolveRealtimeAssistantPlaybackSnapshot",
    "ResolveRealtimeAssistantTurnInterruptedInvalid",
    "ResolveRealtimeAssistantTurnInterruptedValid",
    "ResolveRealtimeMaterializeAlreadyDone",
    "ResolveRealtimeMaterializeWaitForPredecessor",
    "ResolveRealtimeMaterializeSkipped",
    "ResolveRealtimeMaterializeWaitForReadyText",
    "ResolveRealtimeMaterializeUser",
    "ResolveRealtimeMaterializeAssistant",
    "ResolveRealtimeMaterializeAssistantMissingCompletion",
    "AuthorizeRestoreRealtimeTranscriptState",
    "AdmitLiveInteractionTranscript",
    "StageLiveProvisionalUserTranscript",
    "ReconcileLiveFinalUserTranscript",
    "CompleteLiveInteractionTranscript",
    "AdmitLiveAssistantPlaybackTarget",
    "RecoverLiveAssistantPlaybackTarget",
    "ResolveLiveAssistantPlaybackOnChannelClose",
    "ObserveLiveAssistantPlaybackSnapshot",
    "ObserveLiveAssistantPlaybackFinalPendingTerminal",
    "RecoverLiveAssistantPlaybackFinal",
    "ObserveLiveAssistantPlaybackTerminalPendingFinal",
    "RecoverLiveAssistantPlaybackTerminal",
    "ObserveLiveAssistantPlaybackFinalJoinsComplete",
    "ObserveLiveAssistantPlaybackFinalJoinsPrefix",
    "ObserveLiveAssistantPlaybackTerminalJoinsComplete",
    "ObserveLiveAssistantPlaybackTerminalJoinsPrefix",
    "ObserveLiveAssistantPlaybackUnmeasured",
    "ClassifyLiveContextCommittedRow",
    "AuthorizeSessionMetadataPersist",
    "AuthorizeSessionBuildStatePersist",
    "RestoreSessionBuildState",
    "ResolvePendingContinuationWithBoundary",
    "ResolvePendingContinuationWithoutBoundary",
    "AuthorizeSessionResumeOverridesRejectProviderRequiresModel",
    "AuthorizeSessionResumeOverridesRejectBuildOnlyAfterFirstTurn",
    "AuthorizeSessionResumeOverridesAcceptRecomputeProvider",
    "AuthorizeSessionResumeOverridesAcceptRecomputeProviderWithSelfHostedOverride",
    "AuthorizeSessionResumeOverridesAcceptUseOverride",
    "AuthorizeSessionResumeOverridesAcceptUseOverrideWithSelfHostedOverride",
    "AuthorizeSessionResumeOverridesAcceptRetainStored",
    "AuthorizeSessionResumeOverridesAcceptRetainStoredWithSelfHostedOverride",
    "ClassifyLiveSessionAuthorityLive",
    "ClassifyLiveSessionAuthorityDurableArchived",
    "ClassifyLiveSessionAuthorityDurableUncommitted",
    "ClassifyLiveSessionAuthorityDurableRevision",
    "RecoverSessionFromStoreAuthorized",
    "RecoverSessionFromStoreUnrecoverable",
    "ClassifyDurableTailCompleted",
    "ClassifyDurableTailRepairable",
    "ClassifyDurableTailAmbiguous",
    "ResolveRuntimeCheckpointProjectionActive",
    "ResolveRuntimeCheckpointProjectionArchived",
    "ResolveSessionDocumentLifecycleMergeArchivedAbsorbing",
    "ResolveSessionDocumentLifecycleMergeAuthority",
    "ApplyPendingToolResults",
    "TranscriptEditFork",
    "TranscriptEditRewrite",
    "RecoverSessionLifecycleTerminal",
    "ReviveArchivedSessionDocument",
    "ArchiveSessionDocumentActive",
    "ArchiveSessionDocumentAlreadyArchived",
    "ArchiveSessionDocumentCompleteRetire",
    "ClassifyDurableTailContinuable",
];

/// The variants of a rendered kernel's `pub enum TransitionId`, in order.
fn transition_id_variants(rendered: &str) -> Vec<String> {
    let head = "pub enum TransitionId {";
    let start = rendered
        .find(head)
        .expect("the kernel renders its TransitionId enum")
        + head.len();
    let body = &rendered[start..];
    let end = body.find("\n}").expect("the TransitionId enum closes");
    body[..end]
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("//"))
        .map(|line| line.trim_end_matches(',').to_owned())
        .collect()
}

/// SessionDocumentMachine's public `TransitionId` order keeps 0.9.8's as its
/// prefix: the operator-instruction arms sit on the machine's late tail after
/// `ClassifyDurableTailContinuable`, the variant 0.9.8 published last, so no
/// published variant moves when an arm is added beside its siblings.
#[test]
fn session_document_transition_enum_keeps_the_published_order() {
    let rendered = render_machine_kernel_module(&session_document_machine());
    let variants = transition_id_variants(&rendered);
    let published = variants
        .iter()
        .take(SESSION_DOCUMENT_TRANSITIONS_0_9_8.len())
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        published,
        SESSION_DOCUMENT_TRANSITIONS_0_9_8.to_vec(),
        "0.9.8's TransitionId order must stay a prefix of the rendered order"
    );
}

/// ToolGrantLifecycleMachine's `TransitionId` variants as 0.9.10 published
/// them, in order.
const TOOL_GRANT_LIFECYCLE_TRANSITIONS_0_9_10: [&str; 17] = [
    "Issue",
    "IssueRefusedWindow",
    "IssueRefusedIssuedActive",
    "IssueRefusedIssuedExpired",
    "IssueRefusedIssuedRevoked",
    "ExpireDue",
    "ExpireNotDue",
    "ExpireSettledExpired",
    "ExpireSettledRevoked",
    "RevokeActive",
    "RevokeAfterDeadline",
    "RevokeSettledExpired",
    "RevokeSettledRevoked",
    "AdmitLive",
    "AdmitDue",
    "AdmitEndedExpired",
    "AdmitEndedRevoked",
];

/// The variants of a rendered kernel's `pub enum NAME`, in order, each
/// without its fields.
fn enum_variants(rendered: &str, name: &str) -> Vec<String> {
    let head = format!("pub enum {name} {{");
    let start = rendered
        .find(&head)
        .expect("the kernel renders the named enum")
        + head.len();
    let body = &rendered[start..];
    let end = body.find("\n}").expect("the enum closes");
    body[..end]
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("//"))
        .filter_map(|line| line.split(['(', ',', ' ']).next())
        .map(str::to_owned)
        .collect()
}

/// ToolGrantLifecycleMachine's public `TransitionId` keeps 0.9.10's order as
/// its prefix, then the run-scope arms in catalog order, then the machine's
/// late tail: the arms of a grant's end with its subject, and last the end
/// with its subject of a grant whose run ended.
#[test]
fn tool_grant_lifecycle_transition_enum_keeps_the_published_order() {
    let rendered = render_machine_kernel_module(&tool_grant_lifecycle_machine());
    let expected: Vec<&str> = TOOL_GRANT_LIFECYCLE_TRANSITIONS_0_9_10
        .into_iter()
        .chain([
            "AdmitEndedRunEnded",
            "AdmitOtherRun",
            "AdmitOutsideRun",
            "EndRunMatching",
            "EndRunAfterDeadline",
            "EndRunOther",
            "EndRunSettledExpired",
            "EndRunSettledRevoked",
            "EndRunSettledRunEnded",
            "IssueRefusedIssuedRunEnded",
            "ExpireSettledRunEnded",
            "RevokeSettledRunEnded",
            "EndWithSubjectActive",
            "EndWithSubjectAfterDeadline",
            "EndWithSubjectSettledExpired",
            "EndWithSubjectSettledRevoked",
            "AdmitEndedWithSubject",
            "EndWithSubjectSettledRunEnded",
        ])
        .collect();
    assert_eq!(
        transition_id_variants(&rendered),
        expected,
        "0.9.10's TransitionId order stays a prefix, the run scope's arms follow it, \
         and the end with its subject is the late tail"
    );
}

/// ToolGrantLifecycleMachine's vocabularies keep 0.9.10's variants first,
/// then the run scope's, then the end with its subject's.
#[test]
fn tool_grant_lifecycle_vocabularies_keep_the_published_order() {
    let rendered = render_machine_kernel_module(&tool_grant_lifecycle_machine());
    let expected: [(&str, &[&str]); 5] = [
        (
            "ToolGrantEndReason",
            &["Deadline", "Revoked", "RunEnded", "SubjectEnded"],
        ),
        (
            "ToolGrantUseRefusal",
            &[
                "Expired",
                "Revoked",
                "RunEnded",
                "OutsideRun",
                "SubjectEnded",
            ],
        ),
        (
            "Phase",
            &["Unissued", "Active", "Expired", "Revoked", "RunEnded"],
        ),
        (
            "InputKind",
            &[
                "Issue",
                "Expire",
                "Revoke",
                "AdmitUse",
                "EndRun",
                "EndWithSubject",
            ],
        ),
        (
            "EffectKind",
            &[
                "Issued",
                "Expired",
                "Revoked",
                "UseAdmitted",
                "UseRefused",
                "IssueRefused",
                "RunEnded",
            ],
        ),
    ];
    for (name, variants) in expected {
        assert_eq!(enum_variants(&rendered, name), variants, "{name}");
    }
}

/// An input appended after the appended-input section
/// (`MEERKAT_APPENDED_INPUT_SECTION_LAST`) would emit its transitions ahead of
/// the late tail and move that tail's published `TransitionId` variants, so
/// such a transition renders only when the late tail lists it. An unlisted one
/// is refused with a structured error that names it.
#[test]
fn an_unlisted_transition_of_an_input_appended_after_the_appended_section_is_refused() {
    let mut schema = meerkat_machine();
    let mut appended = schema
        .transitions
        .first()
        .expect("initial transition")
        .clone();
    appended.name = meerkat_machine_schema::identity::TransitionId::parse("OrdinalAppendProbe")
        .expect("transition identity");
    appended.on = TriggerMatch::Input {
        variant: meerkat_machine_schema::identity::InputVariantId::parse("OrdinalAppendProbe")
            .expect("input identity"),
        bindings: Vec::new(),
    };
    schema
        .inputs
        .variants
        .push(meerkat_machine_schema::VariantSchema {
            name: EnumVariantId::parse("OrdinalAppendProbe").expect("enum variant"),
            fields: Vec::new(),
        });
    schema.transitions.push(appended);

    let error = try_render_machine_kernel_module(&schema)
        .expect_err("an unlisted transition of a later input would move the late tail");
    assert!(
        matches!(
            &error,
            MachineKernelRenderError::UnlistedLateTransition { transition }
                if transition == "OrdinalAppendProbe"
        ),
        "{error:?}"
    );
}

#[test]
fn generated_meerkat_transition_tail_missing_name_is_a_structured_error() {
    let mut schema = meerkat_machine();
    schema.transitions.retain(|transition| {
        transition.name.as_ref() != "RegisterSessionRefusedUnregisterDrainingIdle"
    });

    let error = try_render_machine_kernel_module(&schema)
        .expect_err("missing public transition tail name must fail rendering");
    assert!(matches!(
        error,
        MachineKernelRenderError::MissingPublicTransitionTail { transition }
            if transition == "RegisterSessionRefusedUnregisterDrainingIdle"
    ));
}

/// MeerkatMachine's transcript-unsupported routing arms (0.9.9) are declared
/// ahead of their siblings in the catalog, for first-match dispatch, and are
/// emitted on the late tail after every variant 0.9.8 published, so no
/// published `TransitionId` discriminant moves:
/// `RequestFiniteSwitchTurnApprovalUnavailableIdle` keeps 0.9.8's index 107
/// and `ClaimCompositionResidencyStopped`, the variant 0.9.8 published last,
/// keeps index 2707.
#[test]
fn meerkat_transcript_unsupported_arms_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    assert_eq!(index("RequestFiniteSwitchTurnApprovalUnavailableIdle"), 107);
    assert_eq!(index("ClaimCompositionResidencyStopped"), 2707);
    for arm in [
        "RequestFiniteSwitchTurnTranscriptUnsupportedIdle",
        "RequestFiniteSwitchTurnTranscriptUnsupportedAttached",
        "RequestFiniteSwitchTurnTranscriptUnsupportedRunning",
        "RequestUntilChangedSwitchTurnTranscriptUnsupportedIdle",
        "RequestUntilChangedSwitchTurnTranscriptUnsupportedAttached",
        "RequestUntilChangedSwitchTurnTranscriptUnsupportedRunning",
    ] {
        assert!(
            index(arm) > 2707,
            "`{arm}` must follow every variant 0.9.8 published"
        );
    }
}

/// MobMachine's arms of a host's adoption over a declared identity entry
/// (0.9.11: the archive terminals that end the entry, the takeover's
/// verdicts and the replay of its mark) are emitted on the machine's late
/// tail after the legacy adoption's arms. 0.9.11 removes the two arms that
/// blocked a placed member's instruction delivery
/// (`PrepareMemberInstructionDeliveryPlacedRunning` and
/// `PrepareMemberInstructionDeliveryPlacedStopped`, declared Breaking),
/// which moves every later 0.9.10 `TransitionId` variant down by two:
/// `UnlistIdentityEntryMobNotRunningDestroyed`, 0.9.10's last variant, is
/// at index 1900, and this pin guards that order from here on. The build
/// preparation retry's arms follow them directly
/// (`mob_build_preparation_retry_arms_precede_the_seal_refusal`).
#[test]
fn mob_host_adoption_arms_follow_every_earlier_variant() {
    let rendered = render_machine_kernel_module(&mob_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    assert_eq!(index("UnlistIdentityEntryMobNotRunningDestroyed"), 1900);
    let host_adoption_arms = [
        "ObserveMemberRetirementArchivedLiveHostAdopted",
        "ObserveMemberRetirementArchivedRetiredHostAdopted",
        "TakeOverIdentityEntryAdopting",
        "TakeOverIdentityEntryEnded",
        "TakeOverIdentityEntryDeferred",
        "TakeOverIdentityEntryNotADeclaredEntry",
        "TakeOverIdentityEntryNonAuthoritative",
        "TakeOverIdentityEntryMobNotRunningStopped",
        "TakeOverIdentityEntryMobNotRunningCompleted",
        "TakeOverIdentityEntryMobNotRunningDestroyed",
        "RecoverIdentityEntryAdoptingMarkedRunning",
        "RecoverIdentityEntryAdoptingStaleRunning",
    ];
    for arm in host_adoption_arms {
        assert!(
            index(arm) > 1900,
            "{arm} follows every variant 0.9.10 renders"
        );
    }
    let end = index(MOB_BUILD_PREPARATION_RETRY_ARMS[0]);
    assert_eq!(
        variants[end - host_adoption_arms.len()..end].to_vec(),
        host_adoption_arms.to_vec(),
        "the host adoption's arms are the TransitionId variants directly before the build preparation retry's"
    );
    // The refusals of external work to an identity entry (0.9.11) directly
    // follow the last arm of the identity's life marker. They are pinned by
    // that neighbour, not by the end of the enum, which later arms extend.
    let refusals = index("RecoverIdentityLifeResetsDestroyed") + 1;
    assert_eq!(
        variants[refusals..refusals + MOB_IDENTITY_MEMBER_REFUSAL_ARMS.len()].to_vec(),
        MOB_IDENTITY_MEMBER_REFUSAL_ARMS.to_vec(),
        "the identity member refusals of external work directly follow the identity life marker's arms"
    );
    assert!(
        index("AdoptLegacyIdentityEntryRetireUnadopted") > 1900,
        "the legacy adoption's arms follow every variant 0.9.10 renders"
    );
}

/// MobMachine's arms of a build preparation the host asked to retry
/// (0.9.11: the wake feedback that records the cause, and the host's
/// resolve in each phase), appended on the machine's late tail right after
/// the host adoption's arms, so no earlier variant's discriminant moves.
const MOB_BUILD_PREPARATION_RETRY_ARMS: [&str; 4] = [
    "ResolveMemberRevivalRetryableBuildPreparationRunning",
    "ResolveMemberBuildPreparationRunning",
    "ResolveMemberBuildPreparationStopped",
    "ResolveMemberBuildPreparationCompleted",
];

/// MobMachine's refusals of external work to an identity entry and to a
/// name reserved unreadable (0.9.11): the last `TransitionId` variants
/// 0.9.13 published.
const MOB_IDENTITY_MEMBER_REFUSAL_ARMS: [&str; 2] = [
    "ResolveSubmitWorkRejectionIdentityMember",
    "ResolveSubmitWorkRejectionIdentityMemberUnreadableName",
];

/// MobMachine's refusal of a higher revision that would move an operator
/// instruction record into a full member snapshot (0.9.15), in the two
/// phases that write records.
const MOB_INSTRUCTION_SNAPSHOT_REFUSAL_ARMS: [&str; 2] = [
    "SetOperatorInstructionAdvanceSlotLimitExceededRunning",
    "SetOperatorInstructionAdvanceSlotLimitExceededStopped",
];

/// The refusal of an operator instruction move into a full member snapshot
/// (0.9.15) is declared beside the other write arms in the catalog, where
/// first-match dispatch needs it, and emitted on the machine's late tail:
/// its two variants directly follow
/// `ResolveSubmitWorkRejectionIdentityMemberUnreadableName`, the last
/// variant 0.9.13 published, so no published variant's discriminant moves
/// (`UnlistIdentityEntryMobNotRunningDestroyed` stays at index 1900 and the
/// 0.9.13 enum, 2036 variants, is a prefix of this one).
#[test]
fn mob_instruction_snapshot_refusal_arms_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&mob_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    assert_eq!(index("UnlistIdentityEntryMobNotRunningDestroyed"), 1900);
    // The last TransitionId variant 0.9.13 published.
    let published_last = index("ResolveSubmitWorkRejectionIdentityMemberUnreadableName");
    assert_eq!(published_last, 2035);
    assert_eq!(
        variants
            [published_last + 1..published_last + 1 + MOB_INSTRUCTION_SNAPSHOT_REFUSAL_ARMS.len()]
            .to_vec(),
        MOB_INSTRUCTION_SNAPSHOT_REFUSAL_ARMS.to_vec(),
        "the snapshot refusal's arms directly follow the last variant 0.9.13 published"
    );
    // The record of a fork-derived member's lineage root (0.9.15) directly
    // follows them.
    let lineage = published_last + 1 + MOB_INSTRUCTION_SNAPSHOT_REFUSAL_ARMS.len();
    assert_eq!(
        variants[lineage..lineage + 2].to_vec(),
        vec![
            "RecordMemberInstructionLineageRunning".to_string(),
            "RecordMemberInstructionLineageStopped".to_string(),
        ],
        "the lineage record's arms directly follow the snapshot refusal's"
    );
}

/// The build preparation retry's arms are contiguous, after every variant
/// 0.9.10 renders, and the seal's refusal (`SealDeclaredRosterRefused`,
/// 0.9.11) is appended after them: the tail pins each arm group by its
/// neighbours, not by the end of the enum, which later groups extend. Every
/// arm it names follows `UnlistIdentityEntryMobNotRunningDestroyed`, the
/// last variant 0.9.10 published, which is at index 1900.
#[test]
fn mob_build_preparation_retry_arms_precede_the_seal_refusal() {
    let rendered = render_machine_kernel_module(&mob_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    assert_eq!(index("UnlistIdentityEntryMobNotRunningDestroyed"), 1900);
    for arm in MOB_BUILD_PREPARATION_RETRY_ARMS
        .into_iter()
        .chain(["SealDeclaredRosterRefused"])
    {
        assert!(
            index(arm) > 1900,
            "{arm} follows every variant 0.9.10 renders"
        );
    }
    let first = index(MOB_BUILD_PREPARATION_RETRY_ARMS[0]);
    let after = first + MOB_BUILD_PREPARATION_RETRY_ARMS.len();
    assert_eq!(
        variants[first..after].to_vec(),
        MOB_BUILD_PREPARATION_RETRY_ARMS.to_vec(),
        "the build preparation retry's arms are contiguous"
    );
    assert!(
        index("SealDeclaredRosterRefused") >= after,
        "the seal's refusal follows the build preparation retry's arms"
    );
}

#[test]
fn meerkat_switch_turn_settlement_arms_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    // The last TransitionId variant 0.9.9 published.
    assert_eq!(index("StopCurrentRunForRunResumableAttached"), 2742);
    for arm in [
        "AbortUntilChangedSwitchTurnReconfigureIdle",
        "AbortUntilChangedSwitchTurnReconfigureAttached",
        "AbortUntilChangedSwitchTurnReconfigureRunning",
        "AbortUntilChangedSwitchTurnReconfigureRetired",
        "AbortUntilChangedSwitchTurnReconfigureStopped",
        "RequestUntilChangedSwitchTurnPendingConflictIdle",
        "RequestUntilChangedSwitchTurnPendingConflictAttached",
        "RequestUntilChangedSwitchTurnPendingConflictRunning",
        "CompleteUntilChangedSwitchTurnReconfigureRetired",
        "CompleteUntilChangedSwitchTurnReconfigureStopped",
    ] {
        assert!(
            index(arm) > 2742,
            "`{arm}` must follow every variant 0.9.9 published"
        );
    }
}

/// MeerkatMachine's recovery verdict that keeps a consumed ephemeral input
/// whose terminal carrier is pending (0.9.17) is declared beside its sibling
/// verdicts in the catalog and emitted on the late tail: its six arms
/// directly follow `DeferInputBehindBacklogEndedWithRefusedRunStopped`, the
/// last variant 0.9.16 published, which keeps index 2878, so no published
/// `TransitionId` discriminant moves.
#[test]
fn meerkat_recovered_pending_carrier_arms_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    // The last TransitionId variant 0.9.16 published.
    let published_last = index("DeferInputBehindBacklogEndedWithRefusedRunStopped");
    assert_eq!(published_last, 2878);
    let arms = [
        "Initializing",
        "Idle",
        "Attached",
        "Running",
        "Retired",
        "Stopped",
    ]
    .map(|phase| {
        format!("ClassifyRecoveredInputDurabilityRetainEphemeralPendingTerminalCarrier{phase}")
    });
    assert_eq!(
        variants[published_last + 1..published_last + 1 + arms.len()].to_vec(),
        arms.to_vec(),
        "the pending carrier verdict's arms directly follow the last variant 0.9.16 published"
    );
}

/// MeerkatMachine's denial of a switch onto a target that refuses the
/// reasoning effort level the session holds is declared beside its
/// sibling arms in the catalog and emitted on the late tail: its six arms
/// directly follow
/// `ClassifyRecoveredInputDurabilityRetainEphemeralPendingTerminalCarrierStopped`,
/// the last variant 0.9.17 published, which keeps index 2884, so no
/// published `TransitionId` discriminant moves. Both switch inputs are
/// declared before the appended-input section, so rendering does not refuse
/// an arm of theirs that the late tail leaves out: this row does.
#[test]
fn meerkat_reasoning_effort_refusal_arms_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    // The last TransitionId variant 0.9.17 published.
    let published_last =
        index("ClassifyRecoveredInputDurabilityRetainEphemeralPendingTerminalCarrierStopped");
    assert_eq!(published_last, 2884);
    let arms = [
        "RequestFiniteSwitchTurnReasoningEffortRefusedIdle",
        "RequestFiniteSwitchTurnReasoningEffortRefusedAttached",
        "RequestFiniteSwitchTurnReasoningEffortRefusedRunning",
        "RequestUntilChangedSwitchTurnReasoningEffortRefusedIdle",
        "RequestUntilChangedSwitchTurnReasoningEffortRefusedAttached",
        "RequestUntilChangedSwitchTurnReasoningEffortRefusedRunning",
    ]
    .map(str::to_owned);
    assert_eq!(
        variants[published_last + 1..published_last + 1 + arms.len()].to_vec(),
        arms.to_vec(),
        "the refusal's arms directly follow the last variant 0.9.17 published"
    );
}

/// MeerkatMachine's defer-sweep no-op for an input its staged rollback
/// resolution ended is declared beside the other arms of
/// `DeferInputBehindBacklog` in the catalog and emitted on the late tail:
/// its five arms directly follow
/// `RequestUntilChangedSwitchTurnReasoningEffortRefusedRunning`, the last
/// variant 0.9.19 published, which keeps index 2890, so no published
/// `TransitionId` discriminant moves. The input is declared before the
/// appended-input section, so rendering does not refuse an arm of its that
/// the late tail leaves out: this row does.
#[test]
fn meerkat_defer_sweep_staged_rollback_arms_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    // The last TransitionId variant 0.9.19 published.
    let published_last = index("RequestUntilChangedSwitchTurnReasoningEffortRefusedRunning");
    assert_eq!(published_last, 2890);
    let arms = ["Idle", "Attached", "Running", "Retired", "Stopped"]
        .map(|phase| format!("DeferInputBehindBacklogEndedByStagedRollback{phase}"));
    assert_eq!(
        variants[published_last + 1..published_last + 1 + arms.len()].to_vec(),
        arms.to_vec(),
        "the no-op's arms directly follow the last variant 0.9.19 published"
    );
}

// The last effect published in 0.9.19 was at index 266. The 0.9.29
// compaction change removed CheckCompaction (71) from the effect list.
// The input and transition lists have no corresponding deletion.
const QUEUED_INPUT_ABANDON_RESOLVED_INDEX: usize = 266 - 1;

#[test]
fn meerkat_compaction_removes_one_effect_before_the_published_tail() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    for name in ["Effect", "EffectKind"] {
        let variants = enum_variant_names(&rendered, name);
        assert!(!variants.iter().any(|v| v == "CheckCompaction"), "{name}");
        assert_eq!(
            &variants[70..=71],
            ["SilentIntentApplied", "RecordTerminalOutcome"],
            "{name} at the removed effect"
        );
        // The last 0.9.28 effect and the first two additions in 0.9.29.
        assert_eq!(
            &variants[279..=281],
            [
                "LiveHeldProviderTurnAbandoned",
                "TurnBoundaryCompletionPlanned",
                "TurnExtractionEntered",
            ],
            "{name} at the 0.9.28 boundary"
        );
    }
}

/// Live close replay follows the last input and effect published in 0.9.19,
/// accounting for the subsequent removal of CheckCompaction. Its two inputs
/// and two effects come after AbandonQueuedInput and QueuedInputAbandonResolved, next
/// to each other and in their declared order, in `Input`, `InputKind`,
/// `Effect` and `EffectKind` alike. Its fifteen arms are on the late tail:
/// `RequestUntilChangedSwitchTurnReasoningEffortRefusedRunning`, the last
/// `TransitionId` variant 0.9.19 published, keeps index 2890, the last of
/// the defer sweep's five arms sits five places after it (the sweep's own
/// row pins those arms), and the replay's arms come after that arm, next
/// to each other and in their declared order. Which unpublished members sit
/// before or after the replay's is not pinned here: a member that landed
/// earlier sits before them and one that lands later is appended after
/// them. An input or effect declared among the published members, or an arm
/// left off the late tail, moves one of these pins.
#[test]
fn meerkat_live_close_replay_members_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    let input = (
        "AbandonQueuedInput",
        427,
        ["BeginLiveCloseReplay", "EndLiveCloseReplay"],
    );
    let effect = (
        "QueuedInputAbandonResolved",
        QUEUED_INPUT_ABANDON_RESOLVED_INDEX,
        ["LiveCloseReplayBegun", "LiveCloseReplayEnded"],
    );
    for (name, (published_last, published_index, appended)) in [
        ("Input", input),
        ("InputKind", input),
        ("Effect", effect),
        ("EffectKind", effect),
    ] {
        let variants = enum_variant_names(&rendered, name);
        assert_eq!(
            variants
                .iter()
                .position(|variant| variant == published_last),
            Some(published_index),
            "`{name}::{published_last}`, the last variant 0.9.19 published, is at its expected index"
        );
        let first = variants
            .iter()
            .position(|variant| variant == appended[0])
            .expect("the replay's first member is a rendered variant");
        assert!(
            first > published_index,
            "the replay's `{name}` members come after the last variant 0.9.19 published"
        );
        assert_eq!(
            variants
                .iter()
                .skip(first)
                .take(appended.len())
                .cloned()
                .collect::<Vec<_>>(),
            appended.map(str::to_owned).to_vec(),
            "the replay's `{name}` members sit next to each other in their declared order"
        );
    }

    let variants = transition_id_variants(&rendered);
    let published_last = variants
        .iter()
        .position(|variant| variant == "RequestUntilChangedSwitchTurnReasoningEffortRefusedRunning")
        .expect("the named variant is a rendered TransitionId variant");
    assert_eq!(published_last, 2890);
    // The last of the defer sweep's five arms sits five places after the
    // last published one.
    let sweep_last = variants
        .iter()
        .position(|variant| variant == "DeferInputBehindBacklogEndedByStagedRollbackStopped")
        .expect("the named variant is a rendered TransitionId variant");
    assert_eq!(sweep_last, published_last + 5);
    let arms = [
        "BeginLiveCloseReplayIdle",
        "BeginLiveCloseReplayAttached",
        "BeginLiveCloseReplayRunning",
        "BeginLiveCloseReplayRetired",
        "BeginLiveCloseReplayStopped",
        "EndLiveCloseReplayChannelGoneIdle",
        "EndLiveCloseReplayChannelGoneAttached",
        "EndLiveCloseReplayChannelGoneRunning",
        "EndLiveCloseReplayChannelGoneRetired",
        "EndLiveCloseReplayChannelGoneStopped",
        "EndLiveCloseReplayChannelStillBoundIdle",
        "EndLiveCloseReplayChannelStillBoundAttached",
        "EndLiveCloseReplayChannelStillBoundRunning",
        "EndLiveCloseReplayChannelStillBoundRetired",
        "EndLiveCloseReplayChannelStillBoundStopped",
    ]
    .map(str::to_owned);
    let first = variants
        .iter()
        .position(|variant| *variant == arms[0])
        .expect("the replay's first arm is a rendered TransitionId variant");
    assert!(
        first > sweep_last,
        "the replay's arms come after the defer sweep's, on the late tail"
    );
    assert_eq!(
        variants
            .iter()
            .skip(first)
            .take(arms.len())
            .cloned()
            .collect::<Vec<_>>(),
        arms.to_vec(),
        "the replay's arms sit next to each other in their declared order"
    );
}

/// `published_last` stands at `published_index` in `variants`, and the
/// `appended` members stand behind it in this order. Other members may stand
/// between them and after them.
fn assert_behind_the_published_list_in_order<V: AsRef<str>>(
    list: &str,
    variants: &[V],
    published_last: &str,
    published_index: usize,
    appended: &[&str],
) {
    assert_eq!(
        variants.get(published_index).map(AsRef::as_ref),
        Some(published_last),
        "the last member 0.9.19 published in `{list}` is at the wrong index"
    );
    let mut behind = published_index;
    for member in appended {
        let at = variants
            .iter()
            .position(|variant| variant.as_ref() == *member);
        assert!(
            at.is_some_and(|at| at > behind),
            "`{member}` stands at {at:?} in `{list}` (None: it is no member): not behind index {behind}, where the published list or the member declared before it stands"
        );
        behind = at.unwrap_or(behind);
    }
}

/// MeerkatMachine's carry of job ends (the told-through classification, the
/// carry, the commit that takes, the outstanding classification and the
/// empty resume's keep input for a carried end) is appended behind the lists
/// 0.9.19 published. In `Input`, `InputKind`, `Effect`, `EffectKind` and
/// `TransitionId` the last member that release published is at its expected
/// index after the 0.9.29 effect removal. Five inputs, three effects and nine
/// arms in five phases each follow in declaration order. The row
/// does not hold which other appended member stands between or after
/// this line's.
#[test]
fn meerkat_completion_carry_members_stand_behind_the_published_lists_in_their_order() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    let inputs = [
        "ClassifyAgentCompletionToldThrough",
        "CarryAgentCompletionCursor",
        "CommitAgentCarriedCompletions",
        "ClassifyAgentCompletionCarryOutstanding",
        "KeepEmptyResumeForCarriedJobEnd",
    ];
    let effects = [
        "AgentCompletionToldThrough",
        "AgentCompletionCursorCarried",
        "AgentCompletionCarryOutstandingClassified",
    ];
    for (list, appended, published_last, published_index) in [
        ("Input", &inputs[..], "AbandonQueuedInput", 427),
        ("InputKind", &inputs[..], "AbandonQueuedInput", 427),
        (
            "Effect",
            &effects[..],
            "QueuedInputAbandonResolved",
            QUEUED_INPUT_ABANDON_RESOLVED_INDEX,
        ),
        (
            "EffectKind",
            &effects[..],
            "QueuedInputAbandonResolved",
            QUEUED_INPUT_ABANDON_RESOLVED_INDEX,
        ),
    ] {
        let variants = enum_variant_names(&rendered, list);
        assert_behind_the_published_list_in_order(
            list,
            &variants,
            published_last,
            published_index,
            appended,
        );
    }

    let variants = transition_id_variants(&rendered);
    let arms: Vec<String> = [
        "ClassifyAgentCompletionToldThroughCarriedByThisRun",
        "ClassifyAgentCompletionToldThroughNotCarriedByThisRun",
        "CarryAgentCompletionCursorSameRun",
        "CarryAgentCompletionCursorNewRun",
        "CommitAgentCarriedCompletionsCarried",
        "CommitAgentCarriedCompletionsNothingCarried",
        "ClassifyAgentCompletionCarryOutstandingOwed",
        "ClassifyAgentCompletionCarryOutstandingSettled",
        "KeepEmptyResumeForCarriedJobEnd",
    ]
    .iter()
    .flat_map(|arm| {
        ["Idle", "Attached", "Running", "Retired", "Stopped"].map(|phase| format!("{arm}{phase}"))
    })
    .collect();
    let arms: Vec<&str> = arms.iter().map(String::as_str).collect();
    assert_behind_the_published_list_in_order(
        "TransitionId",
        &variants,
        "RequestUntilChangedSwitchTurnReasoningEffortRefusedRunning",
        2890,
        &arms,
    );
}

/// MeerkatMachine's record of a stored cursor input that a registration's
/// recovery discarded is appended after every published member. Its input
/// stands after `AbandonQueuedInput`, the last input 0.9.19 published, which
/// keeps index 427 in `Input` and `InputKind`. Its three arms stand after
/// `RequestUntilChangedSwitchTurnReasoningEffortRefusedRunning`, the last
/// `TransitionId` variant 0.9.19 published, which keeps index 2890, next to
/// each other and in declared order. So no published discriminant moves.
/// The row names no member that is not published: such members may stand
/// between the published ones and these.
#[test]
fn meerkat_recovery_discarded_cursor_input_members_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    for list in ["Input", "InputKind"] {
        let inputs = enum_variant_names(&rendered, list);
        // The last input 0.9.19 published.
        let published_last = inputs
            .iter()
            .position(|variant| variant == "AbandonQueuedInput")
            .expect("the last published input is a rendered variant");
        assert_eq!(
            published_last, 427,
            "the last input 0.9.19 published keeps its index in `{list}`"
        );
        let record = inputs
            .iter()
            .position(|variant| variant == "RecordRecoveryDiscardedCursorInput")
            .expect("the record's input is a rendered variant");
        assert!(
            record > published_last,
            "the record's input stands after the last input 0.9.19 published in `{list}`"
        );
    }
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    // The last TransitionId variant 0.9.19 published.
    let published_last = index("RequestUntilChangedSwitchTurnReasoningEffortRefusedRunning");
    assert_eq!(published_last, 2890);
    let arms = ["Initializing", "Idle", "Attached"]
        .map(|phase| format!("RecordRecoveryDiscardedCursorInput{phase}"));
    let first = index(&arms[0]);
    assert!(
        first > published_last,
        "the record's arms stand after the last variant 0.9.19 published"
    );
    assert_eq!(
        variants[first..first + arms.len()].to_vec(),
        arms.to_vec(),
        "the record's arms stand next to each other, in declared order"
    );
}

/// MeerkatMachine's record of an operation that the reload of its owner's
/// registration left behind is appended after every published member. Its
/// input stands after `RecordRecoveryDiscardedCursorInput`, the last input
/// 0.9.23 published, which keeps index 464 in `Input` and `InputKind`. Its
/// five arms stand after `ObserveLiveProviderTurnStartedOverHeldTurnRunning`,
/// the last `TransitionId` variant 0.9.23 published, which keeps index 3275,
/// next to each other and in declared order. So no published discriminant
/// moves. The row names no member that is not published: such members may
/// stand between the published ones and these.
#[test]
fn meerkat_operation_left_at_owner_reload_members_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    for list in ["Input", "InputKind"] {
        let inputs = enum_variant_names(&rendered, list);
        // The last input 0.9.23 published.
        let published_last = inputs
            .iter()
            .position(|variant| variant == "RecordRecoveryDiscardedCursorInput")
            .expect("the last published input is a rendered variant");
        assert_eq!(
            published_last, 464,
            "the last input 0.9.23 published keeps its index in `{list}`"
        );
        let record = inputs
            .iter()
            .position(|variant| variant == "RecordOperationLeftAtOwnerReload")
            .expect("the left operation's input is a rendered variant");
        assert!(
            record > published_last,
            "the left operation's input stands after the last input 0.9.23 published in `{list}`"
        );
    }
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    // The last TransitionId variant 0.9.23 published.
    let published_last = index("ObserveLiveProviderTurnStartedOverHeldTurnRunning");
    assert_eq!(published_last, 3275);
    let arms = ["Idle", "Attached", "Running", "Retired", "Stopped"]
        .map(|phase| format!("RecordOperationLeftAtOwnerReload{phase}"));
    let first = index(&arms[0]);
    assert!(
        first > published_last,
        "the left operation's arms stand after the last variant 0.9.23 published"
    );
    assert_eq!(
        variants[first..first + arms.len()].to_vec(),
        arms.to_vec(),
        "the left operation's arms stand next to each other, in declared order"
    );
}

/// The evidence a switch request carries about its target and the reasoning
/// effort level the session holds has exactly these five values, in this
/// order: `Refused` denies, the other four admit. The switch arms name the
/// refusing one, so a value added later would be admitted by them: adding
/// one changes this row, and is a decision about the arms.
#[test]
fn meerkat_target_reasoning_effort_verdict_has_exactly_its_five_values() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    assert_eq!(
        enum_variant_names(&rendered, "TargetReasoningEffortVerdict"),
        [
            "NoHeldEffort",
            "HeldEffortAccepted",
            "LegacyUnverified",
            "Refused",
            "LevelsUnreadable"
        ]
    );
}

/// MobMachine's stale respawn abandonment arm (0.9.11) is declared beside
/// its siblings in the catalog and emitted on the late tail, after every
/// variant 0.9.10 published and after the arms 0.9.11 appended before it:
/// `UnlistIdentityEntryMobNotRunningDestroyed`, the variant 0.9.10 published
/// last, is at index 1900.
#[test]
fn mob_stale_abandonment_arm_follows_every_published_variant() {
    let rendered = render_machine_kernel_module(&mob_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    assert_eq!(index("UnlistIdentityEntryMobNotRunningDestroyed"), 1900);
    let stale = index("ObserveRespawnTopologyAbandonedStaleEndedSuccessor");
    for earlier in [
        "UnlistIdentityEntryMobNotRunningDestroyed",
        "AdoptLegacyIdentityEntryAdoptedUnlisted",
        "AdoptLegacyIdentityEntryRetireUnadopted",
        "SealDeclaredRosterRefused",
    ] {
        assert!(
            stale > index(earlier),
            "the stale abandonment arm must follow `{earlier}`"
        );
    }
}
/// MobMachine's member dispatch admission arms (0.9.11) sit on the machine's
/// late tail after every variant 0.9.10 published:
/// `UnlistIdentityEntryMobNotRunningDestroyed`, the variant 0.9.10 published
/// last, is at index 1900. The arms are
/// rendered as one block, each verdict in every phase, in this order, and
/// the record of a member incarnation's lineage follows them.
#[test]
fn mob_dispatch_admission_arms_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&mob_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    // The last TransitionId variant 0.9.10 published.
    assert_eq!(index("UnlistIdentityEntryMobNotRunningDestroyed"), 1900);
    let arms = ["AskHost", "Inherit", "Refused", "NoneRequired"]
        .into_iter()
        .flat_map(|verdict| {
            ["Running", "Stopped", "Completed", "Destroyed"]
                .into_iter()
                .map(move |phase| format!("ResolveMemberDispatchAdmission{verdict}{phase}"))
        })
        .chain(
            ["Running", "Stopped"]
                .into_iter()
                .map(|phase| format!("RecordMemberDispatchAdmissionLineage{phase}")),
        )
        .collect::<Vec<_>>();
    let first = index(&arms[0]);
    assert!(
        first > 1900,
        "`{}` must follow every variant 0.9.10 published",
        arms[0]
    );
    for (offset, arm) in arms.iter().enumerate() {
        assert_eq!(
            index(arm),
            first + offset,
            "`{arm}` keeps its place in the dispatch admission block"
        );
    }
}

/// MobMachine's removal twin of the reciprocal trust request (0.9.17) is
/// declared beside the request in the catalog and emitted on the late tail:
/// its two arms directly follow `RecordMemberInstructionLineageStopped`, the
/// last variant 0.9.16 published, which keeps index 2039, so no published
/// `TransitionId` discriminant moves.
#[test]
fn mob_reciprocal_trust_removal_arms_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&mob_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    assert_eq!(index("UnlistIdentityEntryMobNotRunningDestroyed"), 1900);
    // The last TransitionId variant 0.9.16 published.
    let published_last = index("RecordMemberInstructionLineageStopped");
    assert_eq!(published_last, 2039);
    assert_eq!(
        variants[published_last + 1..published_last + 3].to_vec(),
        vec![
            "AuthorizeExternalPeerReciprocalTrustRemovalRunning".to_string(),
            "AuthorizeExternalPeerReciprocalTrustRemovalStopped".to_string(),
        ],
        "the reciprocal trust removal's arms directly follow the last variant 0.9.16 published"
    );
}

/// The variants of a rendered kernel's `pub enum <name>`, in order, without
/// their payloads.
fn enum_variant_names(rendered: &str, name: &str) -> Vec<String> {
    let head = format!("pub enum {name} {{");
    let start = rendered
        .find(&head)
        .expect("the kernel renders the named enum")
        + head.len();
    let body = &rendered[start..];
    let end = body.find("\n}").expect("the named enum closes");
    body[..end]
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with(|first: char| first.is_ascii_uppercase()))
        .map(|line| {
            line.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect()
        })
        .collect()
}

/// MobMachine's `Input`, `InputKind`, `Effect` and `EffectKind` follow the
/// catalog's declaration order, so a new input or effect is declared last.
/// `RecordMemberInstructionLineage` and `MemberDispatchAdmissionResolved`,
/// the last input and the last effect 0.9.16 published, keep their indexes
/// (258 and 204), and the input and the effect of the reciprocal trust
/// removal (0.9.17) directly follow them. An input or effect declared
/// mid-list moves one of these pins.
#[test]
fn mob_input_and_effect_enums_keep_the_published_order() {
    let rendered = render_machine_kernel_module(&mob_machine());
    let input = (
        "RecordMemberInstructionLineage",
        258,
        "AuthorizeExternalPeerReciprocalTrustRemoval",
    );
    let effect = (
        "MemberDispatchAdmissionResolved",
        204,
        "ExternalPeerReciprocalTrustRemovalRequested",
    );
    for (name, (published_last, published_index, appended)) in [
        ("Input", input),
        ("InputKind", input),
        ("Effect", effect),
        ("EffectKind", effect),
    ] {
        let variants = enum_variant_names(&rendered, name);
        assert_eq!(
            variants
                .iter()
                .position(|variant| variant == published_last),
            Some(published_index),
            "`{name}::{published_last}`, the last variant 0.9.16 published, keeps its index"
        );
        assert_eq!(
            variants.get(published_index + 1).map(String::as_str),
            Some(appended),
            "`{name}::{appended}` directly follows the last variant 0.9.16 published"
        );
    }
}

/// The peer wake ask's verdict is appended to MobMachine: its input,
/// its effect and its one arm directly follow the last members 0.9.19
/// published (the reciprocal trust removal's), in `Input`, `InputKind`,
/// `Effect`, `EffectKind` and `TransitionId`. A member declared before them
/// moves one of these pins.
#[test]
fn mob_peer_wake_admission_members_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&mob_machine());
    for (name, published_last, appended) in [
        (
            "Input",
            "AuthorizeExternalPeerReciprocalTrustRemoval",
            "ResolvePeerWakeAdmission",
        ),
        (
            "InputKind",
            "AuthorizeExternalPeerReciprocalTrustRemoval",
            "ResolvePeerWakeAdmission",
        ),
        (
            "Effect",
            "ExternalPeerReciprocalTrustRemovalRequested",
            "PeerWakeAdmissionResolved",
        ),
        (
            "EffectKind",
            "ExternalPeerReciprocalTrustRemovalRequested",
            "PeerWakeAdmissionResolved",
        ),
        (
            "TransitionId",
            "AuthorizeExternalPeerReciprocalTrustRemovalStopped",
            "ResolvePeerWakeAdmissionRunning",
        ),
    ] {
        let variants = enum_variant_names(&rendered, name);
        let published = variants
            .iter()
            .position(|variant| variant == published_last);
        assert!(
            published.is_some(),
            "`{name}::{published_last}` is rendered"
        );
        assert_eq!(
            published
                .and_then(|published| variants.get(published + 1))
                .map(String::as_str),
            Some(appended),
            "`{name}::{appended}` directly follows `{published_last}`"
        );
    }
}

#[test]
fn generated_meerkat_operation_status_is_closed_enum() {
    let rendered = render_machine_kernel_module(&meerkat_machine());

    assert!(
        rendered.contains("pub enum OperationStatus"),
        "OperationStatus must be generated as a closed enum:\n{rendered}"
    );
    for variant in [
        "Absent",
        "Provisioning",
        "Running",
        "Retiring",
        "Completed",
        "Failed",
        "Aborted",
        "Cancelled",
        "Retired",
        "Terminated",
    ] {
        assert!(
            rendered.contains(&format!("    {variant},")),
            "OperationStatus must include variant `{variant}`:\n{rendered}"
        );
    }
    assert!(
        !rendered.contains("pub struct OperationStatus(pub String);"),
        "OperationStatus must not accept arbitrary strings:\n{rendered}"
    );
    assert!(
        !rendered.contains("impl From<&str> for OperationStatus"),
        "OperationStatus must not expose unchecked string construction:\n{rendered}"
    );
}

#[test]
fn generated_meerkat_operation_kind_uses_string_enum_binding() {
    let rendered = render_machine_kernel_module(&meerkat_machine());

    assert!(
        rendered.contains("pub enum OperationKind"),
        "OperationKind must be generated as a closed enum:\n{rendered}"
    );
    assert!(
        rendered.contains("impl std::convert::TryFrom<&str> for OperationKind"),
        "OperationKind must expose checked string parsing from the authoritative binding:\n{rendered}"
    );
    for variant in ["MobMemberChild", "BackgroundToolOp"] {
        assert!(
            rendered.contains(&format!(
                "    #[serde(rename = \"{variant}\")]\n    {variant},"
            )),
            "OperationKind serde must preserve raw value `{variant}`:\n{rendered}"
        );
    }
}

#[test]
fn generated_meerkat_schema_content_shape_binding_is_closed() -> Result<(), String> {
    use meerkat_core::turn_execution_authority::ContentShape;

    let schema = meerkat_machine();
    let binding = schema
        .named_types
        .iter()
        .find(|binding| binding.name.as_str() == ContentShape::SCHEMA_TYPE_NAME)
        .expect("ContentShape binding");

    let RustTypeAtom::StringEnum { variants } = &binding.rust else {
        return Err("ContentShape binding must be a closed StringEnum".to_string());
    };
    let variants = variants
        .iter()
        .map(EnumVariantId::as_str)
        .collect::<Vec<_>>();

    assert_eq!(
        variants.as_slice(),
        ContentShape::SCHEMA_VARIANTS.as_slice()
    );
    Ok(())
}

#[test]
fn generated_meerkat_immediate_starts_derive_content_shape() -> Result<(), String> {
    use meerkat_core::turn_execution_authority::ContentShape;

    let schema = meerkat_machine();
    let input_name = "StartImmediateAppend";
    let input = schema
        .inputs
        .variant_named(input_name)
        .expect("immediate start input");
    assert!(
        input.field_named("admitted_content_shape").is_err(),
        "{input_name} must derive its content shape instead of accepting caller-supplied shape"
    );

    for (input_name, expected_shape) in [("StartImmediateAppend", ContentShape::ImmediateAppend)] {
        for phase in ["Initializing", "Attached", "Running"] {
            let transition_name = format!("{input_name}{phase}");
            let transition = schema
                .transitions
                .iter()
                .find(|transition| transition.name.as_str() == transition_name)
                .expect("immediate start transition");

            let TriggerMatch::Input { variant, bindings } = &transition.on else {
                return Err(format!("{transition_name} must trigger on an input"));
            };
            assert_eq!(variant.as_str(), input_name);
            assert!(
                !bindings
                    .iter()
                    .any(|binding| binding.as_str() == "admitted_content_shape"),
                "{transition_name} must not bind caller-supplied content shape"
            );

            let assigned_shape = transition
                .updates
                .iter()
                .find_map(|update| match update {
                    Update::Assign { field, expr }
                        if field.as_str() == "admitted_content_shape" =>
                    {
                        Some(expr)
                    }
                    _ => None,
                })
                .expect("admitted_content_shape assignment");

            let Expr::Some(inner) = assigned_shape else {
                return Err(format!(
                    "{transition_name} must assign Some(ContentShape::...)"
                ));
            };
            let Expr::NamedVariant { enum_name, variant } = inner.as_ref() else {
                return Err(format!(
                    "{transition_name} must assign a typed ContentShape variant"
                ));
            };
            assert_eq!(enum_name.as_str(), ContentShape::SCHEMA_TYPE_NAME);
            assert_eq!(variant.as_str(), expected_shape.schema_variant());
        }
    }

    for phase in ["Initializing", "Attached", "Running"] {
        let transition_name = format!("StartConversationRun{phase}");
        let transition = schema
            .transitions
            .iter()
            .find(|transition| transition.name.as_str() == transition_name)
            .expect("conversation start transition");
        assert!(
            transition
                .guards
                .iter()
                .any(|guard| guard.name == "conversation_shape_matches_primitive"),
            "{transition_name} must reject immediate-only shapes on conversation starts"
        );
    }
    Ok(())
}

#[test]
fn generated_meerkat_kernel_content_shape_routes_wire_labels_through_core() {
    use meerkat_core::turn_execution_authority::ContentShape;

    let rendered = render_machine_kernel_module(&meerkat_machine());
    for (variant, core_shape) in [
        ("Conversation", ContentShape::Conversation),
        ("Empty", ContentShape::Empty),
        ("ImmediateAppend", ContentShape::ImmediateAppend),
    ] {
        let rename = format!("    #[serde(rename = \"{}\")]", core_shape.as_str());
        assert!(
            rendered.contains(&rename),
            "generated ContentShape::{variant} must serialize as the core wire label:\n{rendered}"
        );

        let match_arm = format!(
            "Self::{variant} => meerkat_core::turn_execution_authority::ContentShape::{variant}.as_str(),"
        );
        assert!(
            rendered.contains(&match_arm),
            "generated ContentShape::{variant} as_str must route through the core contract:\n{rendered}"
        );
    }
}

#[test]
fn generated_meerkat_terminal_failures_derive_typed_cause_from_source() {
    let rendered = render_machine_kernel_module(&meerkat_machine());

    assert!(
        rendered.contains("pub enum TurnTerminalCauseKind"),
        "generated kernel must expose a closed terminal-cause enum:\n{rendered}"
    );
    assert!(
        !rendered.contains("pub struct FatalFailure {\n        pub error: String,\n    }"),
        "FatalFailure must not remain constructible as a string-only semantic cause path:\n{rendered}"
    );
    assert!(
        rendered.contains("pub terminal_failure_source: RunFailureSourceKind,"),
        "FatalFailure input must carry a typed raw failure source beside display text:\n{rendered}"
    );
    assert!(
        !rendered.contains(
            "pub struct FatalFailure {\n        pub run_id: RunId,\n        pub terminal_cause_kind: TurnTerminalCauseKind,"
        ),
        "FatalFailure input must not accept caller-supplied terminal cause beside display text:\n{rendered}"
    );
    assert!(
        rendered.contains("pub terminal_cause_kind: TurnTerminalCauseKind,"),
        "TurnRunFailed effect must carry the generated typed cause payload:\n{rendered}"
    );
    assert!(
        rendered.contains("pub struct TurnRunFailed")
            && rendered.contains("TurnRunFailed(effects::TurnRunFailed)"),
        "TurnRunFailed must remain emitted with the typed cause payload:\n{rendered}"
    );
}

#[test]
fn generated_meerkat_closed_dsl_domains_use_string_enum_bindings() {
    let rendered = render_machine_kernel_module(&meerkat_machine());

    for (domain, variants) in [
        (
            "TurnPhase",
            &[
                "Ready",
                "ApplyingPrimitive",
                "CallingLlm",
                "WaitingForOps",
                "DrainingBoundary",
                "Extracting",
                "ErrorRecovery",
                "Cancelling",
                "Completed",
                "Failed",
                "Cancelled",
            ][..],
        ),
        (
            "DrainPhase",
            &["Inactive", "Running", "Stopped", "ExitedRespawnable"],
        ),
        ("DrainMode", &["Timed", "AttachedSession", "PersistentHost"]),
        (
            "McpServerState",
            &["PendingConnect", "Connected", "Failed", "Disconnected"],
        ),
        (
            "OperationTerminalOutcomeKind",
            &[
                "Completed",
                "Failed",
                "Aborted",
                "Cancelled",
                "Retired",
                "Terminated",
            ],
        ),
        (
            "TurnTerminalCauseKind",
            &[
                "Unknown",
                "HookDenied",
                "HookFailure",
                "LlmFailure",
                "ToolFailure",
                "StructuredOutputValidationFailed",
                "BudgetExhausted",
                "TimeBudgetExceeded",
                "TurnLimitReached",
                "RuntimeApplyFailure",
                "FatalFailure",
            ],
        ),
    ] {
        assert!(
            rendered.contains(&format!("pub enum {domain}")),
            "{domain} must be generated as a closed enum:\n{rendered}"
        );
        assert!(
            rendered.contains(&format!("impl std::convert::TryFrom<&str> for {domain}")),
            "{domain} must expose checked string parsing from its binding:\n{rendered}"
        );
        assert!(
            !rendered.contains(&format!("pub struct {domain}(pub String);")),
            "{domain} must not accept arbitrary strings:\n{rendered}"
        );
        assert!(
            !rendered.contains(&format!("impl From<&str> for {domain}")),
            "{domain} must not expose unchecked string construction:\n{rendered}"
        );
        for variant in variants {
            assert!(
                rendered.contains(&format!(
                    "    #[serde(rename = \"{variant}\")]\n    {variant},"
                )),
                "{domain} must preserve raw variant `{variant}` through serde:\n{rendered}"
            );
        }
    }
}

#[test]
fn generated_catalog_lifecycle_domains_use_string_enum_bindings() {
    for (rendered, domains) in [
        (
            render_machine_kernel_module(&auth_machine()),
            vec![(
                "AuthLifecyclePhase",
                vec![
                    "Valid",
                    "Expiring",
                    "Refreshing",
                    "ReauthRequired",
                    "Released",
                ],
            )],
        ),
        (
            render_machine_kernel_module(&mob_machine()),
            vec![
                (
                    "KickoffPhase",
                    vec![
                        "Pending",
                        "Starting",
                        "CallbackPending",
                        "Started",
                        "Failed",
                        "Cancelled",
                    ],
                ),
                ("MobMemberState", vec!["Active", "Retiring"]),
                ("WorkOrigin", vec!["External", "Internal", "Ingest"]),
            ],
        ),
        (
            render_machine_kernel_module(&workgraph_lifecycle()),
            vec![(
                "WorkLifecycleState",
                vec![
                    "Absent",
                    "Open",
                    "InProgress",
                    "Blocked",
                    "Completed",
                    "Cancelled",
                    "Failed",
                ],
            )],
        ),
        (
            render_machine_kernel_module(&schedule_lifecycle()),
            vec![(
                "ScheduleLifecycleState",
                vec!["Active", "Paused", "Deleted"],
            )],
        ),
        (
            render_machine_kernel_module(&occurrence_lifecycle()),
            vec![
                (
                    "OccurrenceFailureClass",
                    vec![
                        "TargetMaterializationFailed",
                        "TargetMissing",
                        "TargetBusy",
                        "RuntimeRejected",
                        "MobRejected",
                        "LeaseLost",
                        "TransportError",
                        "InternalError",
                    ],
                ),
                (
                    "OccurrenceLifecycleState",
                    vec![
                        "Pending",
                        "Claimed",
                        "Dispatching",
                        "AwaitingCompletion",
                        "Completed",
                        "Skipped",
                        "Misfired",
                        "Superseded",
                        "DeliveryFailed",
                    ],
                ),
            ],
        ),
    ] {
        for (domain, variants) in domains {
            assert!(
                rendered.contains(&format!("pub enum {domain}")),
                "{domain} must be generated as a closed enum:\n{rendered}"
            );
            assert!(
                rendered.contains(&format!("impl std::convert::TryFrom<&str> for {domain}")),
                "{domain} must expose checked string parsing from its binding:\n{rendered}"
            );
            assert!(
                !rendered.contains(&format!("pub struct {domain}(pub String);")),
                "{domain} must not accept arbitrary strings:\n{rendered}"
            );
            assert!(
                !rendered.contains(&format!("impl From<&str> for {domain}")),
                "{domain} must not expose unchecked string construction:\n{rendered}"
            );
            for variant in variants {
                assert!(
                    rendered.contains(&format!(
                        "    #[serde(rename = \"{variant}\")]\n    {variant},"
                    )),
                    "{domain} must preserve raw variant `{variant}` through serde:\n{rendered}"
                );
            }
        }
    }
}

#[test]
fn generated_meerkat_operation_kind_rejects_string_enum_ident_collisions() {
    let mut schema = meerkat_machine();
    let binding = schema
        .named_types
        .iter_mut()
        .find(|binding| binding.name.as_str() == "OperationKind")
        .expect("OperationKind binding");
    binding.rust = RustTypeAtom::StringEnum {
        variants: vec![
            EnumVariantId::parse("mob-member").expect("variant slug"),
            EnumVariantId::parse("mob_member").expect("variant slug"),
        ],
    };

    let rendered = render_machine_kernel_module(&schema);
    assert!(
        rendered.contains(
            "compile_error!(\"string enum OperationKind variants `mob-member` and `mob_member` sanitize to duplicate Rust identifier `mob_member`\");"
        ),
        "OperationKind must use named-type binding collision checks:\n{rendered}"
    );
}

#[test]
fn generated_kernel_inventory_contract_lists_all_typed_machine_modules() {
    let schemas = canonical_machine_schemas();
    let rendered = render_generated_kernel_mod(&schemas);

    for slug in [
        "meerkat",
        "mob",
        "schedule_lifecycle",
        "occurrence_lifecycle",
        "auth",
    ] {
        assert!(
            rendered.contains(&format!("pub mod {slug};")),
            "expected generated inventory to include `{slug}`:\n{rendered}"
        );
    }

    for hidden_slug in ["flow_run", "flow_frame", "loop_iteration"] {
        assert!(
            !rendered.contains(&format!("pub mod {hidden_slug};")),
            "canonical generated kernel inventory should not export hidden compat module `{hidden_slug}`:\n{rendered}"
        );
    }

    assert!(
        !rendered.contains("GeneratedMachineKernel"),
        "typed generated inventory should not expose the legacy GeneratedMachineKernel wrapper:\n{rendered}"
    );
}

#[test]
fn canonical_kernel_modules_are_rendered_from_catalog_schema_not_production_sources() {
    for schema in canonical_machine_schemas() {
        let rendered = render_machine_kernel_module(&schema);

        assert!(
            rendered
                .starts_with("// @generated — Generated by `cargo xtask machine-codegen --all`."),
            "{} kernel module should be generated output",
            schema.machine.as_str()
        );
        for forbidden in [
            "mod source {",
            "include_str!",
            "read_to_string",
            "crates/meerkat-mob/src/machines/mob_machine.rs",
            "crates/meerkat-runtime/src/auth_machine/dsl.rs",
            "crates/meerkat-schedule/src/machines/schedule_lifecycle.rs",
            "crates/meerkat-schedule/src/machines/occurrence_lifecycle.rs",
            "meerkat_machine_schema::mob_catalog_machine_dsl!",
            "meerkat_machine_schema::auth_catalog_machine_dsl!",
        ] {
            assert!(
                !rendered.contains(forbidden),
                "{} kernel module must be catalog/schema-fed, but rendered `{forbidden}`:\n{rendered}",
                schema.machine.as_str()
            );
        }
    }
}

#[test]
fn production_machine_bridges_do_not_own_option_value_helper_semantics() {
    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("repo root");

    for rel in [
        "crates/meerkat-mob/src/machines/mob_machine.rs",
        "crates/meerkat-runtime/src/meerkat_machine/dsl.rs",
    ] {
        let source = std::fs::read_to_string(repo_root.join(rel)).expect("read production bridge");
        assert!(
            !source.contains("trait OptionValueExt"),
            "{rel} must import catalog-owned OptionValueExt semantics instead of defining them"
        );
        assert!(
            source.contains("use meerkat_machine_schema::catalog::dsl::OptionValueExt;"),
            "{rel} must keep the catalog-owned OptionValueExt trait in scope for DSL expansion"
        );
    }
}

#[test]
fn mob_flow_projection_kernel_audit_classifies_helpers_as_non_canonical() {
    let canonical_machine_names = canonical_machine_schemas()
        .into_iter()
        .map(|schema| schema.machine.as_str().to_owned())
        .collect::<Vec<_>>();
    let mob_schema = mob_machine();
    let mob_inputs = mob_schema
        .inputs
        .variants
        .iter()
        .map(|variant| variant.name.as_str())
        .collect::<Vec<_>>();
    let audit = meerkat_mob::run::flow_projection_kernel_audit();

    assert_eq!(
        audit.iter().map(|entry| entry.module).collect::<Vec<_>>(),
        vec!["flow_run", "flow_frame", "loop_iteration"],
        "the helper-kernel audit must name every carried-forward flow projection"
    );

    for entry in audit {
        assert_eq!(entry.canonical_owner, "MobMachine");
        assert_eq!(
            entry.role,
            meerkat_mob::run::FlowProjectionKernelRole::MobMachineOwnedFailClosedProjection
        );
        assert!(!entry.canonical_machine);
        assert!(
            !canonical_machine_names
                .iter()
                .any(|machine| machine == entry.module)
        );
        for owning_input in entry.owning_inputs {
            let owning_input_name = owning_input.as_str();
            assert!(
                mob_inputs.contains(&owning_input_name),
                "{} owning input `{owning_input_name}` must exist on canonical MobMachine",
                entry.module
            );
        }
    }
}

// --------------------------------------------------------------------------
// Composition module codegen (Track-B, wave-b V2).
//
// These tests pin the typed per-composition module emission: a seam-effect
// enum wrapping each participant machine's `Effect` type and a
// `route_to_input` function resolving producer effects to typed consumer
// inputs via the composition's route table. Stringly tables
// (`(&str, &str, &str, &str)`) are dogma violations and no longer emitted.
// --------------------------------------------------------------------------

use meerkat_machine_schema::RouteVariantId;
use meerkat_machine_schema::identity::{
    CompositionDriverId, CompositionId, EffectVariantId, InputVariantId, MachineInstanceId, RouteId,
};

fn sample_driver() -> CompositionDriver {
    CompositionDriver {
        name: CompositionDriverId::parse("noop_driver").expect("driver slug"),
        rust: CompositionDriverRustBinding {
            module_path: "crates/meerkat-runtime/src/generated/meerkat_mob_seam.rs".into(),
            driver_type: "NoopDriver".into(),
            store_plan_type: "NoopStorePlan".into(),
            work_type: "NoopWork".into(),
            decision_type: "NoopDecision".into(),
            required_imports: vec!["use meerkat_runtime::composition_dispatch::*;".into()],
        },
        watched_effects: vec![WatchedEffect {
            producer_instance: MachineInstanceId::parse("mob").expect("instance slug"),
            effect_variant: EffectVariantId::parse("RequestRuntimeBinding").expect("effect slug"),
        }],
        dispatch_routes: vec![DriverDispatchRoute {
            name: RouteId::parse("noop_dispatch").expect("route slug"),
            target_instance: MachineInstanceId::parse("meerkat").expect("instance slug"),
            target_kind: RouteTargetKind::Input,
            input_variant: RouteVariantId::Input(
                InputVariantId::parse("PrepareBindings").expect("input slug"),
            ),
        }],
        refusal_closures: vec![],
    }
}

#[test]
fn render_composition_driver_returns_none_for_driverless_composition() {
    // The emitter is driver-gated: xtask's composition-driver output path
    // derives from `CompositionDriver.rust.module_path`, so without a
    // driver descriptor there is nowhere to write the module.
    let composition = schedule_runtime_bundle_composition();
    assert!(composition.driver.is_none());
    assert!(
        render_composition_driver(&composition).is_none(),
        "driverless composition must not produce module output"
    );
}

#[test]
fn render_composition_driver_emits_generated_route_facts() {
    let mut composition = meerkat_mob_seam_composition();
    composition.driver = Some(sample_driver());

    let rendered =
        render_composition_driver(&composition).expect("driver-bearing composition emits");

    // Typed identity imports + route descriptors are present; no stringly
    // tuple tables or generated-shape effect mirrors survive.
    assert!(
        rendered.contains(
            "use meerkat_machine_schema::identity::{CompositionId, EffectVariantId, FieldId, InputVariantId, MachineId, MachineInstanceId, RouteId, SignalVariantId};"
        ),
        "rendered module must import typed identity newtypes:\n{rendered}"
    );
    assert!(
        rendered.contains("pub struct TypedRoutedInput"),
        "rendered module must declare TypedRoutedInput:\n{rendered}"
    );
    assert!(
        rendered.contains("pub struct TypedRoutedSignal"),
        "rendered module must declare TypedRoutedSignal:\n{rendered}"
    );
    assert!(
        rendered.contains("pub struct NoopStorePlan"),
        "rendered module must declare the catalog-named store plan:\n{rendered}"
    );
    assert!(
        rendered.contains("pub struct NoopWork"),
        "rendered module must declare the catalog-named work packet:\n{rendered}"
    );
    assert!(
        rendered.contains("pub enum NoopDecision"),
        "rendered module must declare the catalog-named decision enum:\n{rendered}"
    );
    assert!(
        rendered.contains("pub struct NoopDriver"),
        "rendered module must declare the catalog-named driver:\n{rendered}"
    );
    assert!(
        rendered.contains("pub fn decide(work: &NoopWork) -> NoopDecision"),
        "rendered driver must expose generated production dispatch:\n{rendered}"
    );
    assert!(
        rendered.contains("pub fn store_plan(decision: NoopDecision) -> Option<NoopStorePlan>"),
        "rendered driver must expose generated store-plan conversion:\n{rendered}"
    );
    for forbidden in [
        "pub const WATCHED_EFFECTS",
        "pub const DISPATCH_ROUTES",
        "(&str, &str, &str, &str)",
        "(&str, &str)",
        "pub const DRIVER_TYPE",
        "pub enum MeerkatMobSeamEffect",
        "crate::generated::mob::Effect",
        "crate::generated::meerkat::Effect",
    ] {
        assert!(
            !rendered.contains(forbidden),
            "stringly/legacy shape `{forbidden}` must not survive:\n{rendered}"
        );
    }

    // Generated producer, variant, target, and field facts are available
    // without depending on generated-shape payload enums.
    assert!(
        rendered.contains("pub struct ProducerFacts"),
        "rendered module must declare producer facts:\n{rendered}"
    );
    assert!(
        rendered.contains("pub fn composition_id() -> CompositionId"),
        "rendered module must declare composition_id:\n{rendered}"
    );
    assert!(
        rendered.contains("pub mod producers"),
        "rendered module must declare producer facts module:\n{rendered}"
    );
    assert!(
        rendered.contains("pub mod effects"),
        "rendered module must declare effect variant facts module:\n{rendered}"
    );
    assert!(
        rendered.contains("pub mod fields"),
        "rendered module must declare field facts module:\n{rendered}"
    );

    // route_to_input signature and a sample Input-route fact.
    assert!(
        rendered.contains("pub fn route_to_input("),
        "rendered module must declare route_to_input:\n{rendered}"
    );
    assert!(
        rendered.contains("pub fn route_binding_request_reaches_meerkat() -> TypedRoutedInput"),
        "rendered module must expose the binding route fact:\n{rendered}"
    );
    assert!(
        rendered.contains("effects::mob::request_runtime_binding()"),
        "route_to_input must resolve the generated mob RequestRuntimeBinding variant fact:\n{rendered}"
    );

    // Signal-kind routes are emitted through the generated signal surface.
    assert!(
        rendered.contains("pub fn route_to_signal("),
        "rendered module must declare route_to_signal:\n{rendered}"
    );
    assert!(
        rendered.contains("pub fn route_runtime_bound_reaches_mob() -> TypedRoutedSignal"),
        "rendered module must expose the runtime-bound signal route fact:\n{rendered}"
    );

    assert!(
        rendered.contains("@generated"),
        "rendered module must carry the @generated marker:\n{rendered}"
    );
}

#[test]
fn meerkat_mob_driver_generates_typed_consumer_refusal_closures() {
    let rendered = render_composition_driver(&meerkat_mob_seam_composition())
        .expect("canonical mob seam has a generated driver");

    for required in [
        "pub struct TypedDispatchRefusalClosure",
        "pub enum GeneratedRefusalFieldSource",
        "pub fn refusal_closure_binding_request_reaches_meerkat()",
        "pub fn refusal_closure_work_request_reaches_meerkat()",
        "pub fn refusal_closure_retire_request_reaches_meerkat()",
        "pub fn refusal_closure_for_route(",
        "GeneratedRefusalFieldSource::ConsumerErrorCode",
        "GeneratedRefusalFieldSource::ConsumerErrorMessage",
        "InputVariantId::parse(\"ResolveRuntimeBindingRefusal\")",
        "InputVariantId::parse(\"ResolveRuntimeIngressRefusal\")",
        "InputVariantId::parse(\"ResolveRuntimeRetireRefusal\")",
    ] {
        assert!(
            rendered.contains(required),
            "generated refusal closure is missing `{required}`:\n{rendered}"
        );
    }
    assert!(
        !rendered.contains("refusal_closure_destroy_request_reaches_meerkat"),
        "destroy keeps the explicit incomplete-destroy retry contract rather than an ordinary refusal closure"
    );
}

#[test]
fn render_composition_driver_emission_is_composition_name_agnostic() {
    // The framework must work for any composition: the header and
    // composition_id follow the composition slug, while the generated fact
    // resolvers remain available.
    let mut composition = meerkat_mob_seam_composition();
    composition.name = CompositionId::parse("arbitrary_composition").expect("composition slug");
    composition.driver = Some(sample_driver());

    let rendered =
        render_composition_driver(&composition).expect("driver-bearing composition emits");
    assert!(
        rendered.contains("composition module for `arbitrary_composition`"),
        "codegen must use the composition name in the header:\n{rendered}"
    );
    assert!(
        rendered.contains("CompositionId::parse(\"arbitrary_composition\")"),
        "composition_id must use the renamed composition slug:\n{rendered}"
    );
    assert!(
        rendered.contains("pub fn route_to_input("),
        "route_to_input must stay available for renamed compositions:\n{rendered}"
    );
}

#[test]
fn render_adaptive_mob_bundle_driver_emits_layer_terminal_route() {
    let rendered = render_composition_driver(&adaptive_mob_bundle_composition())
        .expect("adaptive mob bundle emits driver facts");

    assert!(
        rendered
            .contains("pub fn route_layer_terminal_reaches_adaptive_kernel() -> TypedRoutedInput"),
        "adaptive bundle must emit its canonical layer-terminal route fact:\n{rendered}"
    );
    assert!(
        rendered.contains("effects::layer_mob::flow_run_public_result_classified()"),
        "adaptive route_to_input must resolve the watched layer-mob terminal effect:\n{rendered}"
    );
    assert!(
        rendered.contains("pub struct AdaptiveMobBundleDriver"),
        "adaptive bundle must emit its catalog-named driver type:\n{rendered}"
    );
    assert!(
        rendered
            .contains("pub fn decide(work: &AdaptiveMobBundleWork) -> AdaptiveMobBundleDecision"),
        "adaptive bundle must emit generated driver dispatch:\n{rendered}"
    );
    assert!(
        rendered.contains(
            "pub fn store_plan(decision: AdaptiveMobBundleDecision) -> Option<AdaptiveMobBundleStorePlan>"
        ),
        "adaptive bundle must emit generated store-plan conversion:\n{rendered}"
    );
    assert!(
        rendered.contains("InputVariantId::parse(\"IngestLayerTerminal\")"),
        "adaptive route must target control_mob.IngestLayerTerminal:\n{rendered}"
    );
    assert!(
        rendered.contains("(FieldId::parse(\"result\").expect(\"route producer field slug\"), FieldId::parse(\"result_class\").expect(\"route consumer field slug\")),"),
        "adaptive route must carry the producer result into result_class while owner-provided context stays driver-owned:\n{rendered}"
    );
}

/// Facts about one rendered TLA module's UNCHANGED frames.
struct FrameAudit {
    /// Frame operator name -> body, in emission order.
    definitions: Vec<(String, String)>,
    /// Every `<indent>/\ UnchangedFrame_...` conjunct, in emission order.
    references: Vec<String>,
    /// Lines that expand a frame tuple somewhere other than a definition.
    inline_expansions: Vec<String>,
    /// `UNCHANGED vars` conjuncts, which are already short and stay inline.
    whole_state_frames: usize,
}

fn audit_unchanged_frames(rendered: &str) -> FrameAudit {
    let mut audit = FrameAudit {
        definitions: Vec::new(),
        references: Vec::new(),
        inline_expansions: Vec::new(),
        whole_state_frames: 0,
    };
    for line in rendered.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("UnchangedFrame_")
            && let Some((suffix, body)) = rest.split_once(" == ")
        {
            assert_eq!(
                suffix.len(),
                16,
                "frame operator name must carry a 16-hex content hash: {line}"
            );
            assert!(
                suffix
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                "frame operator name must carry a lowercase hex content hash: {line}"
            );
            assert!(
                !line.starts_with(' '),
                "frame definitions must sit at column 0: {line}"
            );
            audit
                .definitions
                .push((format!("UnchangedFrame_{suffix}"), body.to_owned()));
            continue;
        }
        if let Some(name) = trimmed.strip_prefix("/\\ UnchangedFrame_") {
            audit.references.push(format!("UnchangedFrame_{name}"));
            continue;
        }
        if trimmed == "/\\ UNCHANGED vars" {
            audit.whole_state_frames += 1;
            continue;
        }
        if line.contains("UNCHANGED <<") {
            audit.inline_expansions.push(line.to_owned());
        }
    }
    audit
}

/// The renderer used to expand a full `UNCHANGED << ... >>` tuple at every
/// action. On `meerkat_mob_seam` that was 32,850 expansions of 650 distinct
/// frames and ~85% of the emitted bytes. Pins the frame-reuse contract:
/// every distinct frame is defined exactly once and referenced by name, and no
/// action carries an expanded tuple.
#[test]
fn tla_models_emit_each_unchanged_frame_once_and_reference_it_by_name() {
    let machine =
        render_machine_semantic_model(&meerkat_machine()).expect("render machine semantic model");
    let composition = render_composition_semantic_model(&meerkat_mob_seam_composition())
        .expect("render composition semantic model");

    for (label, rendered) in [
        ("meerkat_machine", &machine),
        ("meerkat_mob_seam", &composition),
    ] {
        let audit = audit_unchanged_frames(rendered);

        assert!(
            audit.inline_expansions.is_empty(),
            "{label}: {} UNCHANGED tuple(s) expanded outside a frame definition, first: {}",
            audit.inline_expansions.len(),
            audit.inline_expansions[0]
        );
        assert!(
            !audit.definitions.is_empty(),
            "{label}: expected named frame definitions"
        );

        let mut names = BTreeSet::new();
        let mut bodies = BTreeSet::new();
        for (name, body) in &audit.definitions {
            assert!(
                names.insert(name.clone()),
                "{label}: frame operator `{name}` defined more than once"
            );
            assert!(
                bodies.insert(body.clone()),
                "{label}: frame body emitted under two operator names: {body}"
            );
        }

        // Definitions are sorted by name so a later schema edit inserts or
        // drops a single line instead of shifting every definition after it.
        let sorted = names.iter().cloned().collect::<Vec<_>>();
        let emitted = audit
            .definitions
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            emitted, sorted,
            "{label}: frame definitions must be name-sorted"
        );

        for name in &audit.references {
            assert!(
                names.contains(name),
                "{label}: action references undefined frame `{name}`"
            );
        }
        // Frame reuse is the whole point: the model must reference frames far
        // more often than it defines them.
        assert!(
            audit.references.len() > audit.definitions.len(),
            "{label}: {} references over {} definitions is no reuse at all",
            audit.references.len(),
            audit.definitions.len()
        );
        // Every operator must be defined before it is referenced. Definitions
        // are one contiguous block, so it is enough that the block ends before
        // the first reference.
        let last_definition = rendered
            .rfind("\nUnchangedFrame_")
            .expect("frame definition block");
        let first_reference = rendered
            .find("/\\ UnchangedFrame_")
            .expect("frame reference");
        assert!(
            last_definition < first_reference,
            "{label}: frame definitions must precede every reference"
        );
    }

    // The composition-only split policy (a frame past 96 variables becomes a
    // conjunction of 64-variable tuples, working around a TLC semantic-pass
    // overflow) has to survive inside the named definition.
    let composition_audit = audit_unchanged_frames(&composition);
    assert!(
        composition_audit
            .definitions
            .iter()
            .any(|(_, body)| body.contains(">> /\\ UNCHANGED <<")),
        "meerkat_mob_seam: wide frames must stay split into chunked tuples"
    );
    // `UNCHANGED vars` stays inline: it is already one short conjunct.
    let machine_audit = audit_unchanged_frames(&machine);
    assert!(
        machine_audit.whole_state_frames > 0,
        "meerkat_machine: whole-state UNCHANGED vars conjuncts must stay inline"
    );
}

/// Deep machine configs must offer the string literals that guards require an
/// input binding to equal; otherwise transitions guarded on them are unreachable in Deep TLC
/// and show up as zero-hit coverage (#1364). CI configs keep the minimal
/// generic samples, and composition Deep configs are unchanged.
#[test]
fn deep_machine_cfgs_sample_guard_string_literals() {
    fn string_values(cfg: &str) -> String {
        cfg.lines()
            .find(|line| line.trim_start().starts_with("StringValues ="))
            .map(|line| line.trim().to_owned())
            .unwrap_or_default()
    }
    let schema = |name: &str| {
        canonical_machine_schemas()
            .into_iter()
            .find(|schema| schema.machine.as_str() == name)
            .expect("canonical machine exists")
    };
    // DetachedJobMachine's Apply*Delivery and Observe*DeliveryAlreadyApplied
    // guard on `delivery_id == "terminal"`.
    let detached = schema("DetachedJobMachine");
    let deep = string_values(&render_machine_ci_cfg(&detached, true).expect("valid deep CFG"));
    assert!(deep.contains("\"terminal\""), "detached_job deep: {deep}");
    // Inequality guards (`attempt_id != ""`) are satisfiable by the generic
    // samples, so they contribute no literal.
    assert!(!deep.contains("\"\""), "detached_job deep: {deep}");
    assert!(
        !string_values(&render_machine_ci_cfg(&detached, false).expect("valid CI CFG"))
            .contains("\"terminal\""),
        "CI configs keep the generic samples"
    );
    // The *Malformed rejections guard on an empty request/claim/activation id.
    for name in [
        "TemporaryCouncilLifecycleMachine",
        "ForkedParticipantLifecycleMachine",
    ] {
        let deep =
            string_values(&render_machine_ci_cfg(&schema(name), true).expect("valid deep CFG"));
        assert!(deep.contains("\"\""), "{name} deep: {deep}");
    }
}

/// OccurrenceLifecycleMachine's arms of a claim given back before its
/// dispatch start are declared beside the lease arms in the catalog and
/// emitted on the machine's late tail: they directly follow
/// `UnprovenLateNotAdmittedFromDispatching`, the last `TransitionId` variant
/// 0.9.14 published, so no published variant's discriminant moves (the
/// tail's first arm stays at index 207 and the 215 published variants are a
/// prefix of this enum).
#[test]
fn occurrence_claim_release_arms_follow_every_published_variant() {
    let rendered = render_machine_kernel_module(&occurrence_lifecycle());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| {
        variants
            .iter()
            .position(|variant| variant == name)
            .expect("the named variant is a rendered TransitionId variant")
    };
    assert_eq!(index("ReleaseLeaseForPausedScheduleAfterSupersession"), 206);
    assert_eq!(index("ClassifyDuePendingReclaimExhausted"), 207);
    // The last TransitionId variant 0.9.14 published.
    let published_last = index("UnprovenLateNotAdmittedFromDispatching");
    assert_eq!(published_last, 214);
    // 0.9.19 published the two claim-release arms at 215 and 216. Later
    // transitions may follow them, but may not displace them or each other.
    for (offset, name) in [
        "ReleaseClaimBeforeDispatchFromClaimed",
        "ReleaseClaimBeforeDispatchAfterSupersession",
        "SupersedeByLaterDueFromPending",
        "PlanStandsForFromPending",
        "RecordReplacedDueTimesFromClaimed",
        "ConditionMetFromClaimed",
        "ConditionNotMetSkipsFromClaimed",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(index(name), published_last + 1 + offset, "{name}");
    }
}

/// MeerkatMachine's retired `TransitionId` variants: published names whose
/// transition no longer exists, each with the index it was published at.
const MEERKAT_RETIRED_TRANSITION_VARIANTS: [(&str, usize); 3] = [
    ("ResolveRuntimeCompletionCleanupRuntimeTerminatedIdle", 499),
    (
        "ResolveRuntimeCompletionCleanupRuntimeTerminatedAttached",
        500,
    ),
    (
        "ResolveRuntimeCompletionCleanupRuntimeTerminatedRunning",
        501,
    ),
];

/// Whether `text` mentions `name` as a whole identifier.
fn mentions_identifier(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(start, _)| {
        let before = text[..start].chars().next_back();
        let after = text[start + name.len()..].chars().next();
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

/// A retired variant keeps the index it was published at, so no published
/// `TransitionId` discriminant moves: the three terminated-input arms of the
/// serving phases stay at 499 to 501 between the arm's Initializing and
/// Retired variants, and every variant name is in the enum once.
#[test]
fn meerkat_retired_transition_variants_keep_their_published_index() {
    let rendered = render_machine_kernel_module(&meerkat_machine());
    let variants = transition_id_variants(&rendered);
    let index = |name: &str| variants.iter().position(|variant| variant == name);
    assert_eq!(
        index("ResolveRuntimeCompletionCleanupRuntimeTerminatedInitializing"),
        Some(498)
    );
    for (name, published) in MEERKAT_RETIRED_TRANSITION_VARIANTS {
        assert_eq!(index(name), Some(published), "{name}");
    }
    assert_eq!(
        index("ResolveRuntimeCompletionCleanupRuntimeTerminatedRetired"),
        Some(502)
    );
    assert_eq!(
        index("ResolveRuntimeCompletionCleanupRuntimeTerminatedStopped"),
        Some(503)
    );
    let unique: BTreeSet<&String> = variants.iter().collect();
    assert_eq!(
        unique.len(),
        variants.len(),
        "every TransitionId variant is in the enum once"
    );
}

/// A retired variant is an enum name and nothing else: it is no transition
/// of the schema, the kernel names it once (its enum member, documented as
/// retired), and the machine's model, contract and mapping do not name it.
#[test]
fn a_retired_transition_variant_is_an_enum_name_and_nothing_else() {
    let schema = meerkat_machine();
    let coverage = canonical_machine_coverage_manifests()
        .into_iter()
        .find(|coverage| coverage.machine == schema.machine)
        .expect("meerkat coverage manifest");
    let kernel = render_machine_kernel_module(&schema);
    let model = render_machine_semantic_model(&schema).expect("render machine semantic model");
    let contract = render_machine_contract_markdown(&schema, &coverage);
    let mapping = render_machine_mapping_coverage(&schema, &coverage);
    for (name, _) in MEERKAT_RETIRED_TRANSITION_VARIANTS {
        assert!(
            schema
                .transitions
                .iter()
                .all(|transition| transition.name.as_ref() != name),
            "{name} is no transition of the schema"
        );
        let mentions: Vec<&str> = kernel
            .lines()
            .filter(|line| mentions_identifier(line, name))
            .collect();
        assert_eq!(
            mentions,
            vec![format!("    {name},").as_str()],
            "the kernel names {name} once, as an enum member"
        );
        assert!(
            kernel.contains(&format!(
                "    /// Retired: no transition has this id any more. The variant keeps\n    \
                 /// its place so that no published discriminant moves.\n    \
                 {name},"
            )),
            "the kernel documents {name} as retired"
        );
        for (document, text) in [
            ("model", &model),
            ("contract", &contract),
            ("mapping", &mapping),
        ] {
            assert!(
                !mentions_identifier(text, name),
                "the machine's {document} does not name the retired variant {name}"
            );
        }
    }
}

/// SessionDocumentMachine's retired `TransitionId` variant: the deferral of
/// a run start on a model that carries System rows only inside the leading
/// System prefix. Its transition no longer exists (such a run start applies
/// its entry, and the model request places it); the variant keeps the index
/// it was published at, so no published discriminant moves, and it is an
/// enum name and nothing else.
#[test]
fn session_document_retired_transition_variant_keeps_its_published_index() {
    const RETIRED: &str = "ResolveRunStartInstructionsDeferredLeadingPrefix";
    let schema = session_document_machine();
    let coverage = canonical_machine_coverage_manifests()
        .into_iter()
        .find(|coverage| coverage.machine == schema.machine)
        .expect("session document coverage manifest");
    let kernel = render_machine_kernel_module(&schema);
    let variants = transition_id_variants(&kernel);
    let index = |name: &str| variants.iter().position(|variant| variant == name);
    assert_eq!(index("ResolveRunStartInstructionsNoChange"), Some(147));
    assert_eq!(index(RETIRED), Some(148));
    assert_eq!(
        index("ResolveRunStartInstructionsDeferredUnavailable"),
        Some(149)
    );
    assert_eq!(index("AuthorizeInstructionFoldAtRunStart"), Some(150));
    let unique: BTreeSet<&String> = variants.iter().collect();
    assert_eq!(
        unique.len(),
        variants.len(),
        "every TransitionId variant is in the enum once"
    );

    assert!(
        schema
            .transitions
            .iter()
            .all(|transition| transition.name.as_ref() != RETIRED),
        "{RETIRED} is no transition of the schema"
    );
    let mentions: Vec<&str> = kernel
        .lines()
        .filter(|line| mentions_identifier(line, RETIRED))
        .collect();
    assert_eq!(
        mentions,
        vec![format!("    {RETIRED},").as_str()],
        "the kernel names {RETIRED} once, as an enum member"
    );
    assert!(
        kernel.contains(&format!(
            "    /// Retired: no transition has this id any more. The variant keeps\n    \
             /// its place so that no published discriminant moves.\n    \
             {RETIRED},"
        )),
        "the kernel documents {RETIRED} as retired"
    );
    let model = render_machine_semantic_model(&schema).expect("render machine semantic model");
    let contract = render_machine_contract_markdown(&schema, &coverage);
    let mapping = render_machine_mapping_coverage(&schema, &coverage);
    for (document, text) in [
        ("model", &model),
        ("contract", &contract),
        ("mapping", &mapping),
    ] {
        assert!(
            !mentions_identifier(text, RETIRED),
            "the machine's {document} does not name the retired variant {RETIRED}"
        );
    }
}

/// MobMachine's retired `TransitionId` variants: the reconcile arms of the
/// Stopped, Completed and Destroyed phases. A reconcile is admitted only
/// while the mob runs, so the arms no longer exist; their variants keep the
/// indexes they were published at, right after the Running arm, so no
/// published discriminant moves, and each is an enum name and nothing else.
#[test]
fn mob_retired_reconcile_variants_keep_their_published_index() {
    const RETIRED: [(&str, usize); 3] = [
        ("ReconcileStopped", 434),
        ("ReconcileCompleted", 435),
        ("ReconcileDestroyed", 436),
    ];
    let schema = mob_machine();
    let coverage = canonical_machine_coverage_manifests()
        .into_iter()
        .find(|coverage| coverage.machine == schema.machine)
        .expect("mob coverage manifest");
    let kernel = render_machine_kernel_module(&schema);
    let variants = transition_id_variants(&kernel);
    let index = |name: &str| variants.iter().position(|variant| variant == name);
    assert_eq!(index("ReconcileRunning"), Some(433));
    for (name, published) in RETIRED {
        assert_eq!(index(name), Some(published), "{name}");
    }
    assert_eq!(index("ObserveRuntimeReady"), Some(437));
    let unique: BTreeSet<&String> = variants.iter().collect();
    assert_eq!(
        unique.len(),
        variants.len(),
        "every TransitionId variant is in the enum once"
    );

    let model = render_machine_semantic_model(&schema).expect("render machine semantic model");
    let contract = render_machine_contract_markdown(&schema, &coverage);
    let mapping = render_machine_mapping_coverage(&schema, &coverage);
    for (name, _) in RETIRED {
        assert!(
            schema
                .transitions
                .iter()
                .all(|transition| transition.name.as_ref() != name),
            "{name} is no transition of the schema"
        );
        let mentions: Vec<&str> = kernel
            .lines()
            .filter(|line| mentions_identifier(line, name))
            .collect();
        assert_eq!(
            mentions,
            vec![format!("    {name},").as_str()],
            "the kernel names {name} once, as an enum member"
        );
        assert!(
            kernel.contains(&format!(
                "    /// Retired: no transition has this id any more. The variant keeps\n    \
                 /// its place so that no published discriminant moves.\n    \
                 {name},"
            )),
            "the kernel documents {name} as retired"
        );
        for (document, text) in [
            ("model", &model),
            ("contract", &contract),
            ("mapping", &mapping),
        ] {
            assert!(
                !mentions_identifier(text, name),
                "the machine's {document} does not name the retired variant {name}"
            );
        }
    }
}

/// A retired name is never given to a transition again: rendering refuses a
/// schema that still has a transition of that name.
#[test]
fn a_retired_transition_name_that_is_a_live_transition_is_refused() {
    let mut schema = meerkat_machine();
    let mut revived = schema
        .transitions
        .iter()
        .find(|transition| {
            transition.name.as_ref()
                == "ResolveRuntimeCompletionCleanupRuntimeTerminatedInitializing"
        })
        .expect("the terminated-input arm's Initializing variant")
        .clone();
    revived.name = meerkat_machine_schema::identity::TransitionId::parse(
        "ResolveRuntimeCompletionCleanupRuntimeTerminatedIdle",
    )
    .expect("transition identity");
    schema.transitions.push(revived);

    let error = try_render_machine_kernel_module(&schema)
        .expect_err("a retired name that is a live transition must fail rendering");
    assert!(
        matches!(
            &error,
            MachineKernelRenderError::RetiredTransitionStillLive { transition }
                if transition == "ResolveRuntimeCompletionCleanupRuntimeTerminatedIdle"
        ),
        "{error:?}"
    );
}

/// No kernel constructs a `TransitionId` value: the enum is declared for
/// hosts and never produced by generated code, which is why a variant
/// without a transition needs no table entry anywhere.
#[test]
fn no_generated_kernel_constructs_a_transition_id() {
    for schema in canonical_machine_schemas() {
        let kernel = render_machine_kernel_module(&schema);
        assert!(
            !kernel.contains("TransitionId::"),
            "{}: the kernel constructs or matches a TransitionId variant",
            schema.machine.as_str()
        );
    }
}

#[test]
fn flow_retry_limits_append_to_the_published_mob_transition_ids() {
    let rendered = render_machine_kernel_module(&mob_machine());
    let variants = transition_id_variants(&rendered);
    assert_eq!(
        &variants[2122..2143],
        &[
            "AuthorizeMemberInstructionFeedbackStaleDestroyed",
            "ClassifyStepOutputFaultDeadlineElapsedRunning",
            "ClassifyStepOutputFaultDeadlineElapsedStopped",
            "ClassifyStepOutputFaultDeadlineElapsedCompleted",
            "ClassifyStepOutputFaultDeadlineElapsedDestroyed",
            "ClassifyStepOutputFaultCanceledRunning",
            "ClassifyStepOutputFaultCanceledStopped",
            "ClassifyStepOutputFaultCanceledCompleted",
            "ClassifyStepOutputFaultCanceledDestroyed",
            "CheckFlowStepAdmissionAdmitRunning",
            "CheckFlowStepAdmissionAdmitStopped",
            "CheckFlowStepAdmissionAdmitCompleted",
            "CheckFlowStepAdmissionAdmitDestroyed",
            "CheckFlowStepAdmissionDeadlineElapsedRunning",
            "CheckFlowStepAdmissionDeadlineElapsedStopped",
            "CheckFlowStepAdmissionDeadlineElapsedCompleted",
            "CheckFlowStepAdmissionDeadlineElapsedDestroyed",
            "CheckFlowStepAdmissionCanceledRunning",
            "CheckFlowStepAdmissionCanceledStopped",
            "CheckFlowStepAdmissionCanceledCompleted",
            "CheckFlowStepAdmissionCanceledDestroyed",
        ]
    );
    for name in ["Input", "InputKind"] {
        let variants = enum_variant_names(&rendered, name);
        assert_eq!(
            &variants[272..274],
            &["ClassifyScheduledFlowRecovery", "ClassifyFlowStepAdmission"]
        );
    }
    for name in ["Effect", "EffectKind"] {
        let variants = enum_variant_names(&rendered, name);
        assert_eq!(
            &variants[220..222],
            &[
                "MemberInstructionFeedbackAuthorized",
                "FlowStepAdmissionClassified",
            ]
        );
    }
}

/// Dispatch may interleave new transitions, but persisted discriminants
/// must retain their 0.9.42 positions. Later additions may follow these.
#[test]
fn scheduled_recovery_appends_to_the_published_mob_and_occurrence_enums() {
    let rendered = render_machine_kernel_module(&mob_machine());
    let variants = transition_id_variants(&rendered);
    assert_eq!(
        &variants[2109..2123],
        &[
            "ClassifyMemberBuildDeliveryInactiveDestroyed",
            "ObserveExistingScheduledFlowRunning",
            "RedriveReplayableScheduledFlowRunning",
            "DeferUncertainScheduledFlowRunning",
            "BindMemberInstructionAttemptRunning",
            "BindMemberInstructionAttemptStopped",
            "AuthorizeMemberInstructionFeedbackCurrentRunning",
            "AuthorizeMemberInstructionFeedbackCurrentStopped",
            "AuthorizeMemberInstructionFeedbackCurrentCompleted",
            "AuthorizeMemberInstructionFeedbackCurrentDestroyed",
            "AuthorizeMemberInstructionFeedbackStaleRunning",
            "AuthorizeMemberInstructionFeedbackStaleStopped",
            "AuthorizeMemberInstructionFeedbackStaleCompleted",
            "AuthorizeMemberInstructionFeedbackStaleDestroyed",
        ]
    );
    for name in ["Input", "InputKind"] {
        let variants = enum_variant_names(&rendered, name);
        assert_eq!(
            &variants[271..273],
            &[
                "ClassifyMemberBuildDelivery",
                "ClassifyScheduledFlowRecovery",
            ]
        );
    }
    for name in ["Signal", "SignalKind"] {
        let variants = enum_variant_names(&rendered, name);
        assert_eq!(
            &variants[110..113],
            &[
                "RecoverMemberSeatBegan",
                "BindMemberInstructionAttempt",
                "AuthorizeMemberInstructionFeedback",
            ]
        );
    }
    for name in ["Effect", "EffectKind"] {
        let variants = enum_variant_names(&rendered, name);
        assert_eq!(
            &variants[216..221],
            &[
                "MemberBuildDeliveryClassified",
                "ObserveScheduledFlow",
                "RedriveScheduledFlow",
                "DeferScheduledFlow",
                "MemberInstructionFeedbackAuthorized",
            ]
        );
    }
    let rendered = render_machine_kernel_module(&occurrence_lifecycle());
    let variants = transition_id_variants(&rendered);
    assert_eq!(
        &variants[221..232],
        &[
            "ConditionNotMetSkipsFromClaimed",
            "DispatchAcceptedAfterSupersession",
            "TargetProbeMissingBoundResident",
            "UnprovenLateNotAdmittedAfterSupersession",
            "BindResidentSession",
            "ResolveBoundResidentSession",
            "DeferredRedriveAllowed",
            "DeferredRedriveStopped",
            "TargetProbeBusyCheckAdmission",
            "BusyNotAdmittedFromDispatching",
            "BusyNotAdmittedAfterSupersession",
        ]
    );
    for name in ["Input", "InputKind"] {
        let variants = enum_variant_names(&rendered, name);
        assert_eq!(
            &variants[29..33],
            &[
                "ResolveCondition",
                "ClassifyDeferredRedrive",
                "ResolveResidentSession",
                "ResolveBusyNotAdmitted",
            ]
        );
    }
    for name in ["Effect", "EffectKind"] {
        let variants = enum_variant_names(&rendered, name);
        assert_eq!(
            &variants[24..28],
            &[
                "ReclaimedAfterUnprovenDispatch",
                "DeferredRedriveClassified",
                "ResidentSessionResolved",
                "CheckBusyAdmission",
            ]
        );
    }
}
