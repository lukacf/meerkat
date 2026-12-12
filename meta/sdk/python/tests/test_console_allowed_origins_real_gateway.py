"""The builder's ``console_allowed_origins`` against a real gateway.

One ``rpc_gateway`` process and one long-term agent seated from a roster and
built through the self-hosted model route with no credential, so the rows
need no provider key. The model is the local chat-completions fake of the
cross-mob rows, and no row makes a turn.

A gateway's console answers the page of another origin only for the origins
its launch lists. The first row lists one with the builder and asks the
gateway's console as a browser of that origin would: the preflight is
answered for the listed origin and for no other, and, since this launch has
no access control, the request itself is refused with the typed refusal,
which the listed origin's page may read. The option reached the gateway, and
the gateway acts on it. The second row lists a value that is no origin: the
builder passes it on as given, and the gateway, the one parser, refuses the
launch and names the option.

Run:
    META_GATEWAY_BIN=<path to an rpc_gateway> PYTHONPATH=sdk/python \
        python3 -m pytest sdk/python/tests/test_console_allowed_origins_real_gateway.py -q
"""
from __future__ import annotations

import asyncio
import json
import os
import urllib.error
import urllib.request

import pytest

from meerkat_meta.builder import Meta
from meerkat_meta.errors import RpcError

from . import run_homes
from .test_connector_key_pair_real_gateway import _MOB_TOML, _Roster, _running
from .test_wire_cross_mob_real_gateways import _GATEWAY_BIN, _NO_GATEWAY, _FakeModel, _config_toml

_needs_a_gateway = pytest.mark.skipif(
    not (_GATEWAY_BIN and os.path.isfile(_GATEWAY_BIN)),
    reason=_NO_GATEWAY,
)

# The origin the launch lists: another gateway's console page.
_LISTED = "https://console.example.test"
# An origin the launch does not list.
_UNLISTED = "https://elsewhere.example.test"


def _ask(url: str, *, method: str = "GET", headers: dict[str, str] | None = None):
    """One request as a browser page would send it: the status, the headers
    in lower case and the body. A refusal is an answer like any other."""
    request = urllib.request.Request(url, method=method, headers=headers or {})
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            answered = response.status, response.headers, response.read()
    except urllib.error.HTTPError as refused:
        with refused:
            answered = refused.code, refused.headers, refused.read()
    status, raw, body = answered
    return status, {name.lower(): value for name, value in raw.items()}, body


def _start(tmp_path, fake, origins):
    """A gateway whose launch lists ``origins``, with an open console and no
    access control, on the row's own state."""
    state = tmp_path / "mob"
    state.mkdir(exist_ok=True)
    (state / "mob.toml").write_text(_MOB_TOML)
    (state / "config.toml").write_text(_config_toml(fake.base_url))

    async def start():
        return await (
            Meta.builder()
            .gateway(_GATEWAY_BIN)
            .mob(str(state / "mob.toml"))
            .meerkat_config(state / "config.toml")
            .persistent_state(str(state / "state"))
            .roster(_Roster())
            .console_auth_required(False)
            .console_allowed_origins(origins)
            .build()
        )

    return start


@_needs_a_gateway
@pytest.mark.asyncio
@pytest.mark.timeout(120)
async def test_a_listed_origins_preflight_is_answered_and_its_request_refused_while_access_control_is_off(
    tmp_path,
):
    assert run_homes.root() is not None, "this process has the caller's homes: the gateway would write there"
    fake = _FakeModel()
    async with _running(fake, _start(tmp_path, fake, [_LISTED])) as runtime:
        experience = f"{runtime.rust_http_base_url}/console/experience"

        def preflight(origin: str):
            return _ask(
                experience,
                method="OPTIONS",
                headers={"Origin": origin, "Access-Control-Request-Method": "GET"},
            )

        # The browser's preflight for the listed origin is answered, with
        # its credentials allowed and that origin alone named.
        status, headers, _ = await asyncio.to_thread(preflight, _LISTED)
        assert status == 204
        assert headers.get("access-control-allow-origin") == _LISTED
        assert headers.get("access-control-allow-credentials") == "true"

        # No other origin's preflight is answered.
        _, headers, _ = await asyncio.to_thread(preflight, _UNLISTED)
        assert "access-control-allow-origin" not in headers
        assert "access-control-allow-credentials" not in headers

        # This launch has no access control, so nothing would decide what
        # the listed origin's page gets: its request is refused before the
        # route, with the headers that let that page read the refusal.
        status, headers, body = await asyncio.to_thread(_ask, experience, headers={"Origin": _LISTED})
        assert status == 403
        assert headers.get("access-control-allow-origin") == _LISTED
        assert headers.get("access-control-allow-credentials") == "true"
        refusal = json.loads(body)
        assert refusal["error"] == "remote_reach_refused"
        assert refusal["reason"] == "access_control_off"
        assert isinstance(refusal["message"], str)

        # A request that names no origin, and one of an origin that is not
        # listed, are answered as before: the open console's document, with
        # no header that would show it to another origin's page.
        for asked in ({}, {"Origin": _UNLISTED}):
            status, headers, body = await asyncio.to_thread(_ask, experience, headers=asked)
            assert status == 200, asked
            assert "access-control-allow-origin" not in headers, asked
            assert isinstance(json.loads(body).get("agent_sidebar"), dict), asked


@_needs_a_gateway
@pytest.mark.asyncio
@pytest.mark.timeout(120)
async def test_a_launch_that_lists_a_value_that_is_no_origin_is_refused_by_the_gateway(tmp_path):
    """The builder passes the strings on as given: the gateway is the one
    parser, and a launch it cannot read fails at init, naming the option."""
    assert run_homes.root() is not None, "this process has the caller's homes: the gateway would write there"
    for value in (f"{_LISTED}/", "*", "console.example.test"):
        fake = _FakeModel()
        with pytest.raises(Exception) as raised:
            async with _running(fake, _start(tmp_path, fake, [value])):
                pass
        failure = getattr(raised.value, "startup_error", raised.value)
        assert isinstance(failure, RpcError), (value, repr(failure))
        assert "runtime_options.console_allowed_origins" in str(failure), (value, str(failure))
