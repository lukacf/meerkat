"""A finish-by written and read through the Python SDK and a real gateway.

One ``rpc_gateway`` process on a state directory, WorkGraph on, no member and
no model call: every row is the SDK's WorkGraph helpers against the gateway's
own store. ``test_workgraph_finish_by.py`` pins the same helpers on a scripted
transport; these rows run them through the shipping path, Python SDK ->
rpc_gateway -> Meta, so the SDK's finish-by encoding and the gateway's reading
of it cannot drift apart unnoticed.

A finish-by is a target instant kept with the item. It gates nothing: an
item with one in the past is created, read and claimed like any other.
"""
from __future__ import annotations

import os
from datetime import datetime
from pathlib import Path

import pytest

from meerkat_meta import Meta

from .test_wire_cross_mob_real_gateways import _GATEWAY_BIN

pytestmark = pytest.mark.skipif(
    not (_GATEWAY_BIN and os.path.isfile(_GATEWAY_BIN)),
    reason="META_GATEWAY_BIN not set to a built rpc_gateway",
)

_MOB_TOML = """\
[mob]
id = "sdk-finish-by-python"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
workgraph = true
"""

_FUTURE = "2031-02-03T04:05:06Z"
_LATER = "2032-03-04T05:06:07Z"
_PAST = "2020-01-02T03:04:05Z"


def _instant(value: str | None) -> datetime | None:
    return None if value is None else datetime.fromisoformat(value.replace("Z", "+00:00"))


async def _launch(root: Path):
    root.mkdir(exist_ok=True)
    (root / "mob.toml").write_text(_MOB_TOML)
    return await (
        Meta.builder()
        .gateway(_GATEWAY_BIN)
        .mob(str(root / "mob.toml"))
        .persistent_state(str(root / "state"))
        .workgraph(True)
        .build()
    )


@pytest.mark.asyncio
async def test_a_finish_by_is_created_read_set_and_cleared_through_a_real_gateway(tmp_path):
    runtime = await _launch(tmp_path / "gateway")
    try:
        mob = runtime.mob_handle()

        created = await mob.workgraph_create("ship the report", finish_by=_FUTURE)
        assert _instant(created.finish_by) == _instant(_FUTURE), created
        read = await mob.workgraph_get(created.id)
        assert _instant(read.finish_by) == _instant(_FUTURE), read

        moved = await mob.workgraph_update(
            created.id, read.revision, finish_by={"op": "set", "value": _LATER}
        )
        assert _instant(moved.finish_by) == _instant(_LATER), moved
        assert _instant((await mob.workgraph_get(created.id)).finish_by) == _instant(_LATER)

        # An update that does not name the finish-by keeps it.
        renamed = await mob.workgraph_update(created.id, moved.revision, title="ship it")
        assert _instant(renamed.finish_by) == _instant(_LATER), renamed

        cleared = await mob.workgraph_update(
            created.id, renamed.revision, finish_by={"op": "clear"}
        )
        assert cleared.finish_by is None, cleared
        assert (await mob.workgraph_get(created.id)).finish_by is None

        plain = await mob.workgraph_create("no target")
        assert plain.finish_by is None, plain
    finally:
        await runtime.shutdown()


@pytest.mark.asyncio
async def test_a_future_finish_by_permits_a_claim_now_and_a_future_not_before_still_holds_readiness(
    tmp_path,
):
    runtime = await _launch(tmp_path / "gateway")
    try:
        mob = runtime.mob_handle()
        free = await mob.workgraph_create("target ahead", finish_by=_FUTURE)
        held = await mob.workgraph_create("not yet", finish_by=_FUTURE, not_before=_FUTURE)
        ready = [entry.id for entry in (await mob.workgraph_ready()).items]
        assert free.id in ready, ready
        assert held.id not in ready, ready
        claimed = await mob.workgraph_claim(
            free.id, free.revision, owner={"kind": "principal", "id": "sdk-finish-by-claimer"}
        )
        assert claimed.claim is not None, claimed
        assert _instant(claimed.finish_by) == _instant(_FUTURE), claimed
    finally:
        await runtime.shutdown()


@pytest.mark.asyncio
async def test_a_passed_finish_by_holds_back_neither_the_create_nor_a_claim(tmp_path):
    runtime = await _launch(tmp_path / "gateway")
    try:
        mob = runtime.mob_handle()
        item = await mob.workgraph_create("already late", finish_by=_PAST)
        assert _instant(item.finish_by) == _instant(_PAST), item
        ready = await mob.workgraph_ready()
        assert item.id in [entry.id for entry in ready.items], ready
        claimed = await mob.workgraph_claim(
            item.id, item.revision, owner={"kind": "principal", "id": "sdk-finish-by-claimer"}
        )
        assert claimed.claim is not None, claimed
        assert _instant(claimed.finish_by) == _instant(_PAST), claimed
    finally:
        await runtime.shutdown()


@pytest.mark.asyncio
async def test_a_finish_by_reads_the_same_after_a_restart_on_the_same_state(tmp_path):
    root = tmp_path / "gateway"
    runtime = await _launch(root)
    try:
        mob = runtime.mob_handle()
        item = await mob.workgraph_create("kept across a restart", finish_by=_FUTURE)
        stored = (await mob.workgraph_get(item.id)).finish_by
        assert _instant(stored) == _instant(_FUTURE)
    finally:
        await runtime.shutdown()

    runtime = await _launch(root)
    try:
        again = await runtime.mob_handle().workgraph_get(item.id)
        assert again.finish_by == stored, (stored, again)
        assert again.revision == item.revision, (item, again)
    finally:
        await runtime.shutdown()
