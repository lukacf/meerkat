"""The SDK's record reader gives a reader outside an audience none of its events.

``list_workgraph_event_records`` reads the ``workgraph/events`` method of a
running ``rkat-rpc``. That method reads with the runtime's own service value,
which the host put in no audience. The row starts the built ``rkat-rpc`` over
a state root of its own and reads through the SDK; the items are written
through the library by a fixture binary (a host value over the same store),
because no command, tool or wire method sets an audience.

Both binaries are the caller's, built from this tree and named exactly:
``MEERKAT_WORKGRAPH_AUDIENCE_RPC`` (``rkat-rpc``) and
``MEERKAT_WORKGRAPH_AUDIENCE_SCENE`` (``workgraph_audience_scene`` of the
surface build fixtures). The names are this row's own: ``MEERKAT_BIN_PATH``
is read by the client under test wherever a row gives it no binary, so a
lane that names it for the whole suite changes what those rows start.
Without the two names the row is skipped with its reason; with
``MEERKAT_REQUIRE_WORKGRAPH_AUDIENCE_ROWS=1`` it fails instead.
"""

from __future__ import annotations

import dataclasses
import json
import os
import subprocess
from pathlib import Path
from typing import Any

import pytest

from meerkat import MeerkatClient
from meerkat.generated.types import WorkGraphEventFilter, WorkGraphFeedPage

REALM = "team"
# How many more events the row puts on the confidential item between the
# reader's two reads, and between the reader's two events.
MORE_CONFIDENTIAL_EVENTS = 9

_RPC = "MEERKAT_WORKGRAPH_AUDIENCE_RPC"
_SCENE = "MEERKAT_WORKGRAPH_AUDIENCE_SCENE"
_REQUIRE = "MEERKAT_REQUIRE_WORKGRAPH_AUDIENCE_ROWS"


def _binaries() -> tuple[str, str]:
    """The exact ``rkat-rpc`` and scene fixture under test, or no run."""
    named = {name: os.environ.get(name, "").strip() for name in (_RPC, _SCENE)}
    missing = [name for name, value in named.items() if not value]
    if missing:
        reason = (
            "NOT RUN, so this row covers nothing here: it needs rkat-rpc and the "
            "scene fixture built from this tree, named by "
            f"{' and '.join(missing)}"
        )
        if os.environ.get(_REQUIRE, "").strip() == "1":
            pytest.fail(reason)
        pytest.skip(reason)
    for name, value in named.items():
        assert os.access(value, os.X_OK), f"{name} is not an executable: {value}"
    return named[_RPC], named[_SCENE]


def _told(page: WorkGraphFeedPage) -> str:
    """Every member of the page the reader was given, as one text."""
    return json.dumps(dataclasses.asdict(page), sort_keys=True)


def _seqs(page: WorkGraphFeedPage) -> list[int]:
    seqs = [event.seq for event in page.events]
    assert all(seq is not None for seq in seqs), _told(page)
    return [seq for seq in seqs if seq is not None]


@pytest.mark.asyncio
async def test_record_reader_gives_a_reader_outside_an_audience_none_of_its_events(
    tmp_path: Path,
) -> None:
    """Nothing of a confidential item is in any member of the page the reader
    is given, the page's cut and its mark are of what the reader is given,
    and the page is the same when the confidential item has one event and
    when it has ten.

    The residual, stated as its own assertion at the end: an event's sequence
    is its place in the one ledger of the store, so the sequences of two
    events the reader is given are apart by the places it was not given.
    """
    rpc, scene_binary = _binaries()
    state_root = tmp_path / "realms"
    store_path = state_root / REALM / "workgraph.sqlite3"

    def scene(step: str, *more: str) -> dict[str, Any]:
        done = subprocess.run(
            [scene_binary, step, str(store_path), REALM, *more],
            capture_output=True,
            text=True,
            check=False,
        )
        assert done.returncode == 0, f"scene {step} failed\n{done.stdout}\n{done.stderr}"
        said: dict[str, Any] = json.loads(done.stdout)
        return said

    client = MeerkatClient(rpc)
    await client.connect(
        realm_id=REALM,
        state_root=str(state_root),
        context_root=str(tmp_path / "project"),
        user_config_root=str(tmp_path / "user"),
    )
    try:

        async def read(**filter_members: int) -> WorkGraphFeedPage:
            return await client.list_workgraph_event_records(
                WorkGraphEventFilter(**filter_members)
            )

        # The server's first read makes the realm and its WorkGraph store.
        empty = await read()
        assert empty.events == [], _told(empty)
        assert store_path.is_file(), f"the realm's WorkGraph store is not at {store_path}"

        # The host's own value over the same store writes the items.
        written = scene("seed")
        public_id = written["public_id"]
        confidential_id = written["confidential_id"]

        # One confidential event, then ten: the same page.
        with_one = await read()
        scene("more-confidential", confidential_id, str(MORE_CONFIDENTIAL_EVENTS))
        with_ten = await read()
        assert _told(with_one) == _told(with_ten)

        # None of the item's events, and nothing of the item in any member.
        own = _seqs(with_ten)
        assert len(own) == 1, _told(with_ten)
        assert with_ten.events[0].item_id == public_id, _told(with_ten)
        answer = _told(with_ten)
        for told in (
            confidential_id,
            written["confidential_title"],
            written["confidential_label"],
            written["audience"],
        ):
            assert told not in answer, f"the page holds {told!r}: {answer}"
        # Count, cut and mark are of what the reader is given.
        assert with_ten.truncated is False, answer
        assert with_ten.next_after_seq is None, answer
        assert with_ten.event_high_water_mark == own[0], answer

        # The reader's next event: its page is cut and continued over its own
        # events alone.
        scene("retitle-public", public_id)
        first = await read(limit=1)
        assert _seqs(first) == [own[0]], _told(first)
        assert first.truncated is True, _told(first)
        assert first.next_after_seq == own[0], _told(first)
        second = await read(after_seq=own[0], limit=1)
        later = _seqs(second)
        assert len(later) == 1, _told(second)
        assert second.truncated is False, _told(second)
        assert second.event_high_water_mark == later[0], _told(second)
        assert confidential_id not in _told(second), _told(second)
    finally:
        await client.close()

    # THE RESIDUAL. The reader's two events are apart by the places of the
    # events it was not given: one confidential create and the writes after
    # it. This is what a sequence still tells; a feed that gives a reader no
    # place in the ledger turns exactly this assertion.
    withheld = 1 + MORE_CONFIDENTIAL_EVENTS
    assert later[0] - own[0] - 1 == withheld
