"""Shared fixtures and opt-in release checks for the Meta Python SDK."""
from __future__ import annotations

import os
from pathlib import Path

import pytest


@pytest.fixture
def keyless_gateway_transport(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    from meerkat_meta._transport import PersistentTransport

    env = {
        key: os.environ[key]
        for key in ("PATH", "SystemRoot", "LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH", "DYLD_FALLBACK_LIBRARY_PATH")
        if key in os.environ
    }
    for key in ("HOME", "USERPROFILE", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"):
        home = tmp_path / key.lower()
        home.mkdir()
        env[key] = str(home)

    def transport_for(binary: str) -> PersistentTransport:
        # The constructor snapshots os.environ; its env argument only adds to
        # that snapshot. Restore the parent mapping before build or any await.
        with monkeypatch.context() as scoped:
            scoped.setattr(os, "environ", env)
            return PersistentTransport(binary)

    return transport_for


@pytest.fixture
def keyless_member_gateway(tmp_path: Path, keyless_gateway_transport):
    """Build real members against one local model across gateway restarts."""
    from contextlib import closing

    from meerkat_meta.builder import Meta

    from .test_wire_cross_mob_real_gateways import _config_toml, _FakeModel

    with closing(_FakeModel()) as model:
        config = tmp_path / "meerkat.toml"
        config.write_text(_config_toml(model.base_url), encoding="utf-8")

        def builder_for(binary: str):
            return (
                Meta.builder()
                .gateway(binary)
                .gateway_transport(keyless_gateway_transport(binary))
                .meerkat_config(str(config))
            )

        yield builder_for


_GATEWAY_CASES = {
    "test_files_real_gateway.py": (
        "test_private_upload_and_member_grant_restart",
        "test_standard_binary_handles_and_cancellation",
        "test_private_message_requires_a_grant_and_replays_once",
    ),
    "test_agent_events_real_gateway.py": (
        "test_a_subscriber_receives_run_completed_with_nothing_sent_after_the_run",
        "test_a_subscriber_that_connects_after_the_run_receives_it_whole",
        "test_a_mob_subscriber_receives_run_completed_with_nothing_sent_after_the_run",
    ),
    "test_agent_memory_real_gateway.py": (
        "test_python_agent_memory_imports_legacy_markdown_and_forgets",
        "test_python_agent_memory_defaults_to_sqlite_store",
    ),
    "test_connector_key_pair_real_gateway.py": (
        "test_the_gateway_admits_the_helpers_pair_and_refuses_each_half",
    ),
    "test_console_allowed_origins_real_gateway.py": (
        "test_a_listed_origins_preflight_is_answered_and_its_request_refused_while_access_control_is_off",
        "test_a_launch_that_lists_a_value_that_is_no_origin_is_refused_by_the_gateway",
    ),
    "test_console_mcp_real_gateway.py": (
        "test_a_gateway_launched_with_the_option_serves_the_door",
        "test_a_gateway_launched_without_the_option_has_no_door",
        "test_approval_audit_follows_newer_decisions_through_the_named_tool",
    ),
    "test_delivery_real_gateway.py": (
        "test_delivery_receipts_and_audit_cursor",
    ),
    "test_customizer_tools_real_gateway.py": (
        "test_customizer_tools_are_still_advertised_after_a_restart",
        "test_the_member_callbacks_of_a_gateway_name_its_launch_mob",
    ),
    "test_customizer_two_mobs_real_gateway.py": (
        "test_a_launch_mobs_agent_reaches_its_customizer_tool_with_no_second_mob",
        "test_one_agent_name_in_two_mobs_reaches_only_its_own_mobs_customizer_tool",
    ),
    "test_decision_presentations_real_gateway.py": (
        "test_a_presentation_given_as_a_mapping_is_recorded_by_the_gateway",
        "test_a_typed_presentation_built_from_the_rendering_is_recorded_by_the_gateway",
        "test_a_typed_presentation_that_shows_nothing_is_refused_incomplete_by_the_gateway",
        "test_the_typed_value_rules_are_the_gateways_own_and_no_stricter",
    ),
    "test_event_log_retention.py": (
        "test_a_reader_of_a_bounded_event_log_on_a_built_gateway",
        "test_usage_is_summed_from_the_turn_rows_on_a_built_gateway",
    ),
    "test_host_tool_call_cut_real_gateway.py": (
        "test_a_host_tool_cut_at_the_operators_tool_timeout_ends_its_handler_with_a_typed_cut[session_builder]",
        "test_a_host_tool_cut_at_the_operators_tool_timeout_ends_its_handler_with_a_typed_cut[agent_customizer]",
        "test_an_answered_host_tool_call_names_its_time_limit_and_is_not_cut[session_builder]",
        "test_an_answered_host_tool_call_names_its_time_limit_and_is_not_cut[agent_customizer]",
        "test_a_host_tool_call_of_a_run_carries_its_dedupe_key[session_builder]",
        "test_a_host_tool_call_of_a_run_carries_its_dedupe_key[agent_customizer]",
        "test_a_call_sent_again_reaches_a_new_host_process_under_the_same_dedupe_key[session_builder]",
        "test_a_call_sent_again_reaches_a_new_host_process_under_the_same_dedupe_key[agent_customizer]",
    ),
    "test_instruction_origin_gateway.py": (
        "test_instruction_origin_requires_applied_edit_and_fresh_disclosure",
        "test_intervening_updates_can_commit_without_an_origin",
    ),
    "test_identity_family_real_gateway.py": (
        "test_list_names_every_agent_the_same_way",
        "test_an_agent_without_a_display_name_has_none",
        "test_get_reads_one_agent_in_full",
        "test_adopt_releases_a_configured_agent_and_replays",
        "test_operation_reads_a_change_by_either_name",
        "test_create_commits_a_dormant_agent",
        "test_update_changes_an_agent_and_says_when_instructions_apply",
        "test_a_display_group_is_the_label_group_wherever_the_agent_is_read",
        "test_archive_and_unarchive_keep_the_agent",
        "test_remove_retires_the_name_for_good",
        "test_changes_hold_refuses_every_change_until_released",
        "test_withdraw_refuses_an_operation_no_decision_is_held_for",
        "test_a_change_a_person_must_decide_is_held_read_and_withdrawn",
        "test_a_create_and_an_update_set_who_reaches_an_agent_and_how_it_runs",
        "test_a_change_that_stops_or_restores_an_agent_says_what_became_of_its_schedules",
        "test_the_host_settles_the_preparation_of_an_agent_it_created",
        "test_a_status_says_when_the_roster_lists_an_agent_served_from_its_record",
        "test_get_list_the_directory_and_a_plan_say_when_the_roster_lists_an_agent",
        "test_a_declared_agents_changed_labels_are_read_the_same_everywhere_after_a_restart",
        "test_an_agent_that_waits_for_its_host_says_so_and_names_its_create",
        "test_an_archived_agent_says_so_on_its_status",
        "test_a_held_change_of_an_agent_is_one_of_its_open_operations",
        "test_directory_lists_what_a_change_may_name",
        "test_a_model_choice_stays_with_one_sibling_across_restart",
        "test_a_withdrawn_model_choice_refuses_plan_and_create_before_either_agent",
        "test_the_directory_says_why_a_profile_is_refused_and_who_asks",
        "test_plan_answers_the_outcome_and_writes_nothing",
        "test_a_policy_the_gateway_cannot_read_refuses_the_launch",
        "test_a_launch_without_the_policy_refuses_every_change",
        "test_a_disabled_policy_refuses_every_change",
        "test_a_policy_without_a_matching_rule_denies_the_change",
        "test_params_the_gateway_cannot_read_are_the_familys_refusal",
    ),
    # One of this file's ten rows. The other nine make real model turns and
    # need a provider key, which no lane supplies.
    "test_identity_first_downstream_e2e.py": (
        "test_lazy_gateway_init_seats_every_identity_without_building_it",
    ),
    "test_init_protocol_real_gateway.py": (
        "test_reentrant_rpc_from_a_startup_callback_is_refused_at_once",
        "test_the_gateway_names_its_startup_phases_to_the_init_progress_handler",
    ),
    "test_mob_announcements.py": (
        "test_announcement_sources_round_trip",
    ),
    # Three of this file's twenty-six rows. The other twenty-three need an rkat
    # built from the tree as well, which `make test-python` does not name.
    "test_mob_hosts_real_gateway.py": (
        "test_a_mob_without_hosts_lists_none",
        "test_a_bind_that_reaches_no_host_leaves_a_requested_host_that_a_revoke_clears",
        "test_a_mob_this_gateway_does_not_serve_is_refused_before_any_bind",
    ),
    "test_profile_capabilities_real_gateway.py": (
        "test_real_gateway_reset_reprofile_materializes_shell_tools",
        "test_real_gateway_schedule_tools_name_a_schedule_granted_member_surface",
    ),
    "test_question_opens_while_host_is_connected_real_gateway.py": (
        "test_a_question_an_agent_asks_while_the_host_is_connected_is_noticed_read_and_answered",
    ),
    "test_run_homes.py": (
        "test_a_gateway_started_as_most_files_start_it_keeps_its_key_pair_under_the_runs_homes",
        "test_a_run_started_under_other_homes_leaves_them_empty",
    ),
    "test_schedule_fire_bootstrap_real_gateway.py": (
        "test_stored_schedule_completes_before_public_build_returns",
    ),
    "test_session_identity_config_root_real_gateway.py": (
        "test_the_agents_key_pair_is_kept_under_the_root_the_builder_names",
    ),
    "test_terminal_usage_real_gateway.py": (
        "test_a_run_of_two_model_calls_reports_each_call_and_the_session_total",
        "test_the_mob_stream_carries_the_same_typed_usage",
        "test_a_model_that_reports_no_usage_leaves_every_call_without_usage",
    ),
    "test_wire_cross_mob_real_gateways.py": (
        "test_wire_cross_mob_between_two_gateway_processes_delivers_both_ways",
        "test_wire_cross_mob_between_two_gateways_without_endpoints_is_refused_plainly",
        "test_a_wire_between_gateways_with_fixed_member_addresses_survives_a_restart",
        "test_a_wire_between_gateways_with_kernel_picked_ports_is_lost_at_a_restart_and_recovered",
    ),
    "test_work_orders_real_gateway.py": (
        "test_the_host_declares_reads_offers_is_refused_by_code_and_accepts",
        "test_an_apply_and_the_read_say_that_this_run_declared_the_table",
        "test_an_order_between_two_mobs_of_one_gateway_and_the_refusals_that_tell_nothing",
        "test_the_same_declaration_applied_again_leaves_the_receiving_half_as_it_was",
        "test_the_offerer_reads_the_result_the_other_side_closed_with",
        "test_a_member_whose_name_is_no_member_id_is_offered_work_by_its_name",
        "test_a_colleague_offers_work_to_a_member_by_the_key_of_its_name",
        "test_an_offer_by_an_agent_key_that_holds_a_name_alone_reaches_the_member",
        "test_an_offer_by_an_agent_key_that_holds_a_name_nobody_holds_is_refused_as_the_member_form_is",
        "test_a_member_offered_work_by_its_member_id_is_the_member_its_name_names",
        "test_an_offer_to_a_name_no_member_holds_is_refused_and_writes_nothing",
        "test_a_declaration_by_a_members_name_holds_the_member_until_an_apply_reaches_its_seat",
        "test_a_declaration_by_the_member_id_holds_the_member_until_an_apply_reaches_its_seat",
        "test_a_declaration_by_a_members_name_holds_a_member_of_a_hosted_mob",
        "test_a_declaration_by_the_member_id_holds_a_member_of_a_hosted_mob",
    ),
    "test_workgraph_finish_by_real_gateway.py": (
        "test_a_finish_by_is_created_read_set_and_cleared_through_a_real_gateway",
        "test_a_future_finish_by_permits_a_claim_now_and_a_future_not_before_still_holds_readiness",
        "test_a_passed_finish_by_holds_back_neither_the_create_nor_a_claim",
        "test_a_finish_by_reads_the_same_after_a_restart_on_the_same_state",
    ),
}


def pytest_addoption(parser):
    parser.addoption("--require-gateway-cases", action="store_true",
                     help="Require all named memory, decision presentation, question and work-order "
                          "cases against META_GATEWAY_BIN")


def pytest_configure(config):
    if config.getoption("--require-gateway-cases"):
        binary = os.environ.get("META_GATEWAY_BIN", "")
        if not binary.strip() or not Path(binary).is_file() or not os.access(binary, os.X_OK):
            raise pytest.UsageError("--require-gateway-cases needs META_GATEWAY_BIN to name an executable file")
        config.pluginmanager.register(_GatewayCaseReceipt(config.rootpath))
    # Before a test module is imported: the run gets homes of its own, so
    # that no gateway of a row writes under the caller's (run_homes).
    from . import run_homes

    run_homes.enter()


def pytest_unconfigure(config):
    from . import run_homes

    run_homes.leave()


def pytest_terminal_summary(terminalreporter):
    # A run that collected rows which look for a built gateway names in its
    # summary, before pytest's own totals, the one that was found, or where
    # the lookup looked: a row skipped for want of a gateway is otherwise
    # skipped without a word unless -rs is passed.
    from . import gateway_lookup

    for lookup in gateway_lookup.reported():
        terminalreporter.write_line(lookup.report_line())


class _GatewayCaseReceipt:
    def __init__(self, root: Path):
        tests = Path(__file__).resolve().parent
        self.phases = {
            f"{Path(os.path.relpath(tests / file, root)).as_posix()}::{name}": []
            for file, names in _GATEWAY_CASES.items() for name in names
        }

    def pytest_runtest_logreport(self, report):
        if report.nodeid in self.phases:
            outcome = "xfail" if hasattr(report, "wasxfail") else report.outcome
            self.phases[report.nodeid].append((report.when, outcome))

    def pytest_sessionfinish(self, session, exitstatus):
        if exitstatus != pytest.ExitCode.OK:
            return  # Never replace a pytest failure or print a success for it.
        passed = [(phase, "passed") for phase in ("setup", "call", "teardown")]
        missing = [name for name, phases in self.phases.items() if phases != passed]
        if missing:
            session.exitstatus = pytest.ExitCode.TESTS_FAILED
            message = "Missing or non-passing gateway cases: " + ", ".join(missing)
        else:
            message = f"Python gateway acceptance: {len(self.phases)} named cases passed"
        reporter = session.config.pluginmanager.get_plugin("terminalreporter")
        if reporter is not None:
            reporter.write_line(message)
