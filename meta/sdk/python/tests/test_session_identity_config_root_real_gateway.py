"""The builder's ``session_identity_config_root`` against a real gateway.

One ``rpc_gateway`` process and one long-term agent seated from a roster and
built through the self-hosted model route with no credential, so the row
needs no provider key. The model is the local chat-completions fake of the
cross-mob rows.

A gateway keeps each agent's comms key pair under its state home unless the
launch names a root for them. This row names one with the builder and finds
the agent's key pair under ``<root>/.rkat/session_comms_identity``, and no
new key pair under the homes of the gateway's process: the option reached
the gateway, and the gateway looked nowhere else.

Run:
    META_GATEWAY_BIN=<path to an rpc_gateway> PYTHONPATH=sdk/python \
        python3 -m pytest sdk/python/tests/test_session_identity_config_root_real_gateway.py -q
"""
from __future__ import annotations

import os
from pathlib import Path

import pytest

from meerkat_meta.builder import Meta
from meerkat_meta.identity_first_models import DispatchInput

from . import run_homes
from .test_connector_key_pair_real_gateway import _IDENTITY, _MOB_TOML, _Roster, _running
from .test_wire_cross_mob_real_gateways import _GATEWAY_BIN, _NO_GATEWAY, _FakeModel, _config_toml

_needs_a_gateway = pytest.mark.skipif(
    not (_GATEWAY_BIN and os.path.isfile(_GATEWAY_BIN)),
    reason=_NO_GATEWAY,
)


def _key_pairs(root: Path) -> set[Path]:
    """The key pair directories of a key pair root."""
    return {entry for entry in root.iterdir() if entry.is_dir()} if root.is_dir() else set()


def _under_the_process_homes() -> set[Path]:
    """The key pair directories under the homes of this process, which are
    the run's own: where a gateway without a root keeps them."""
    return {pair for place in run_homes.key_pair_roots(os.environ) for pair in _key_pairs(place)}


@_needs_a_gateway
@pytest.mark.asyncio
@pytest.mark.timeout(120)
async def test_the_agents_key_pair_is_kept_under_the_root_the_builder_names(tmp_path):
    assert run_homes.root() is not None, "this process has the caller's homes: the row would read them"
    state = tmp_path / "mob"
    state.mkdir()
    (state / "mob.toml").write_text(_MOB_TOML)
    root = tmp_path / "volume"
    elsewhere = _under_the_process_homes()
    fake = _FakeModel()
    (state / "config.toml").write_text(_config_toml(fake.base_url))

    async def start():
        return await (
            Meta.builder()
            .gateway(_GATEWAY_BIN)
            .mob(str(state / "mob.toml"))
            .meerkat_config(state / "config.toml")
            .persistent_state(str(state / "state"))
            .roster(_Roster())
            .session_identity_config_root(root)
            .build()
        )

    async with _running(fake, start) as runtime:
        admitted = await runtime.dispatch(
            _IDENTITY, DispatchInput.connector("an input for the agent"), track_turn=True
        )
        assert admitted.turn_ticket, admitted.turn_unavailable

    kept = _key_pairs(root / ".rkat" / "session_comms_identity")
    assert len(kept) == 1, (
        "key pair directories under the root the builder named: "
        f"{sorted(str(pair) for pair in kept) or 'none'}"
    )
    assert sorted(entry.name for entry in next(iter(kept)).iterdir()) == ["identity.key", "identity.pub"]
    assert _under_the_process_homes() == elsewhere, "the gateway kept a key pair outside the root it was given"
