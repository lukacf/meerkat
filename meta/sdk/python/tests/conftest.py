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

    from .test_wire_cross_mob_real_gateways import _FakeModel, _config_toml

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
    "test_host_tool_call_cut_real_gateway.py": (
        "test_a_host_tool_cut_at_the_operators_tool_timeout_ends_its_handler_with_a_typed_cut[session_builder]",
        "test_a_host_tool_cut_at_the_operators_tool_timeout_ends_its_handler_with_a_typed_cut[agent_customizer]",
        "test_an_answered_host_tool_call_names_its_time_limit_and_is_not_cut[session_builder]",
        "test_an_answered_host_tool_call_names_its_time_limit_and_is_not_cut[agent_customizer]",
    ),
    "test_question_opens_while_host_is_connected_real_gateway.py": (
        "test_a_question_an_agent_asks_while_the_host_is_connected_is_noticed_read_and_answered",
    ),
    "test_work_orders_real_gateway.py": (
        "test_the_host_declares_reads_offers_is_refused_by_code_and_accepts",
        "test_an_apply_and_the_read_say_that_this_run_declared_the_table",
        "test_an_order_between_two_mobs_of_one_gateway_and_the_refusals_that_tell_nothing",
        "test_the_same_declaration_applied_again_leaves_the_receiving_half_as_it_was",
        "test_the_offerer_reads_the_result_the_other_side_closed_with",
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
