"""A preparatory gateway can log a clean exit before the serving one exits."""

import pytest

import installer_live_agent_team as live


HANDSHAKE = "rpc_gateway shutdown complete; exiting reason=sdk_shutdown_handshake cleanup_complete=true runtime_cleanup_complete=true"
INTERRUPT = "rpc_gateway shutdown complete; exiting reason=signal signal=SIGINT cleanup_complete=true runtime_cleanup_complete=true"
INCOMPLETE = "rpc_gateway shutdown incomplete; exiting reason=signal signal=SIGINT cleanup_complete=true runtime_cleanup_complete=true writer_confirmed=false"


@pytest.mark.parametrize("lines", [[HANDSHAKE], [INTERRUPT], [HANDSHAKE, "ready", INTERRUPT]])
def test_all_gateways_confirm_cleanup(lines):
    assert live.clean_interrupt(lines)


@pytest.mark.parametrize("lines", [
    [],
    [INCOMPLETE],
    [HANDSHAKE, INCOMPLETE],
    [INCOMPLETE, INTERRUPT],
    [HANDSHAKE, INTERRUPT.replace("SIGINT", "SIGTERM")],
    [INTERRUPT.replace("runtime_cleanup_complete=true", "runtime_cleanup_complete=false")],
])
def test_incomplete_or_unexpected_shutdown_fails_the_live_check(lines):
    assert not live.clean_interrupt(lines)
