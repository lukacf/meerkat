"""Opt-in stdio instruction provenance with an independent, simulated host archive."""

from __future__ import annotations

import asyncio
import hashlib
import json
import os
import sqlite3
from contextlib import asynccontextmanager, closing, contextmanager
from copy import deepcopy
from pathlib import Path

import pytest

from meerkat_meta import AgentSet, IdentityDone
from meerkat_meta.builder import Meta
from meerkat_meta.errors import RpcError
from meerkat_meta.runtime import MetaRuntime

from .test_identity_family_real_gateway import (
    _GATEWAY,
    _GATEWAY_BIN,
    _MOB_TOML,
    Roster,
    _created,
)

pytestmark = [
    pytest.mark.skipif(
        not _GATEWAY_BIN or not os.path.isfile(_GATEWAY_BIN),
        reason=_GATEWAY.missing_reason(),
    ),
    pytest.mark.asyncio,
    pytest.mark.timeout(120),
]

_HOST = {"kind": "host", "surface": "rpc"}
_POLICY = {
    "enabled": True,
    "approval": {
        "rules": [
            {
                "change": ["create", "descriptive", "capability"],
                "requester": _HOST,
                "outcome": {"kind": "allow"},
            }
        ],
    },
}
_WORDS = "Check café labels.\nKeep the draft private."


def _person(name: str, domain: str) -> dict:
    return {
        "kind": "human",
        "id": name,
        "qualification": {"kind": "qualified", "trust_domain_id": domain},
    }


_READER = _person("reviewer", "audit.example")


def _source(words: str) -> dict:
    body = words.encode("utf-8")
    return {
        "speaker": _person("mira", "writers.example"),
        "channel": "private/review",
        "message_id": "note-417",
        "message_revision": "v2",
        "authored_at": "2026-09-11T13:28:05Z",
        "content_sha256": "sha256:" + hashlib.sha256(body).hexdigest(),
        "body_bytes": len(body),
    }


class _Archive:
    """One authenticated author's choice for editor and its forks, one reader.

    Store the original before the edit. Reopen independent records under a
    transaction on every call, including after the gateway and host restart.
    """

    def __init__(self, path: Path):
        self.path = path
        self.calls = []

    def select(self, prior: str):
        with closing(sqlite3.connect(self.path)) as db, db:
            db.execute(
                "CREATE TABLE records (name TEXT PRIMARY KEY, body TEXT NOT NULL)"
            )
            original = {"source": _source(_WORDS), "words": _WORDS, "prior": prior}
            db.execute(
                "INSERT INTO records VALUES ('original', ?)", (json.dumps(original),)
            )

    def withdraw(self):
        with closing(sqlite3.connect(self.path)) as db, db:
            db.execute("INSERT INTO records VALUES ('withdrawn', 'true')")

    def __call__(self, params: dict) -> dict:
        self.calls.append(params)
        with closing(sqlite3.connect(self.path)) as db, db:
            db.execute("BEGIN IMMEDIATE")
            records = {
                key: json.loads(body)
                for key, body in db.execute("SELECT * FROM records")
            }
            accepted = self._allow(records, params)
            if accepted and params["action"] != "disclose":
                db.execute(
                    "INSERT INTO records VALUES (?, ?)",
                    (
                        params["action"],
                        json.dumps(params.get("edit") or params["link"]),
                    ),
                )
        return {"accepted": accepted}

    @staticmethod
    def _allow(records: dict, params: dict) -> bool:
        original = records.get("original")
        action = params["action"]
        if not original or "withdrawn" in records or action in records:
            return False
        if original["source"] != _source(original["words"]):
            return False
        if action == "reserve":
            edit = params["edit"]
            return (
                set(params) == {"action", "edit"}
                and edit["source"] == original["source"]
                and edit["previous_spec_digest"] == original["prior"]
                and edit["requester"] == _HOST
                and edit["mob_id"] == "identity-family-python"
                and edit["member"]["identity"] == "editor"
            )
        link = params["link"]
        if (
            link["edit"] != records.get("reserve")
            or link["edit"]["source"] != original["source"]
        ):
            return False
        if action == "committed":
            return set(params) == {"action", "link"}
        if records.get("committed") != link:
            return False
        if action == "complete":
            return set(params) == {"action", "link"}
        return (
            action == "disclose"
            and records.get("complete") == link
            and params == {"action": "disclose", "link": link, "reader": _READER}
        )


@pytest.fixture
def gateway(tmp_path, keyless_gateway_transport, monkeypatch):
    # The builder has no demo switch. Select the gateway's in-process TestClient
    # on init only. All turns, archive callbacks and state reads use real stdio.
    build_init = MetaRuntime._build_init_params

    candidate = False

    def demo_init(runtime):
        params = build_init(runtime)
        params["runtime_options"]["demo_llm"] = True
        if candidate:
            params["runtime_options"]["mob_composition"] = {"authority": "candidate"}
        return params

    monkeypatch.setattr(MetaRuntime, "_build_init_params", demo_init)
    binary = str(Path(_GATEWAY_BIN).resolve())
    monkeypatch.chdir(tmp_path)  # Do not discover a deployment by convention.
    mob = tmp_path / "mob.toml"
    mob.write_text(_MOB_TOML, encoding="utf-8")
    state = tmp_path / "state"
    state.mkdir()

    @asynccontextmanager
    async def start(*, as_candidate=False):
        nonlocal candidate
        candidate = as_candidate
        runtime = await (
            Meta.builder()
            .gateway(binary)
            .gateway_transport(keyless_gateway_transport(binary))
            .mob(str(mob))
            .persistent_state(str(state))
            .roster(Roster())
            .identity_creation(_POLICY)
            .build()
        )
        try:
            yield runtime
        finally:
            await runtime.shutdown()

    return start


async def _turn(runtime, text):
    sent = await runtime.send("editor", text, track_turn=True)
    assert sent.turn_ticket
    await runtime.agent("editor").wait_for_turn(sent.turn_ticket, timeout=30)


@contextmanager
def _refused(kind="instruction_origin_unavailable"):
    with pytest.raises(RpcError) as error:
        yield
    assert error.value.data["kind"] == kind
    assert "café" not in str(error.value)
    assert "café" not in json.dumps(error.value.data, ensure_ascii=False)


async def test_intervening_updates_can_commit_without_an_origin(tmp_path, gateway):
    archive = _Archive(tmp_path / "host.sqlite")
    async with gateway() as runtime:
        identities = runtime.identities
        prior = await _created(identities)
        await _turn(runtime, "Initial turn")
        archive.select(prior)

        async def reserve(event):
            decision = await asyncio.to_thread(archive, event)
            if event["action"] == "reserve" and decision["accepted"]:
                # Restore the digest while the host holds the reservation.
                # The requested change can now land two revisions later.
                digest = prior
                for request, words in (
                    ("other", "Use short words."),
                    ("undo", "Edit for clarity."),
                ):
                    change = await identities.update(
                        "editor",
                        request_id=request,
                        expected_spec_digest=digest,
                        set=AgentSet(instructions=[words]),
                    )
                    digest = change.agents[0].spec_digest
                assert digest == prior
            return decision

        saved = await identities.instruction_origin_reserve(
            name="editor",
            request_id="save",
            expected_spec_digest=prior,
            source=_source(_WORDS),
            words=_WORDS,
            include_forks=True,
            archive=reserve,
        )
        assert [call["action"] for call in archive.calls] == ["reserve"]
        reserved = archive.calls[0]["edit"]
        assert saved["change"]["outcome"] == "done"
        assert (
            saved["change"]["agents"][0]["spec_revision"]
            == reserved["spec_revision"] + 2
        )
        assert saved["pending"] is None
        assert (await identities.get("editor")).instructions == (_WORDS,)


async def test_instruction_origin_requires_applied_edit_and_fresh_disclosure(
    tmp_path, gateway
):
    archive_path = tmp_path / "host.sqlite"
    archive = _Archive(archive_path)
    async with gateway() as runtime:
        identities = runtime.identities
        prior = await _created(identities)
        await _turn(runtime, "Initial turn")
        archive.select(prior)
        source = _source(_WORDS)
        edit = {
            "name": "editor",
            "expected_spec_digest": prior,
            "include_forks": True,
        }

        # Neither a different revision nor different bytes with a matching
        # caller-supplied digest can replace the independently saved original.
        changed = _WORDS.replace("private", "Private")
        for request_id, words, proposed in (
            ("wrong-revision", _WORDS, {**source, "message_revision": "v1"}),
            ("changed-bytes", changed, _source(changed)),
        ):
            with _refused():
                await identities.instruction_origin_reserve(
                    **edit,
                    words=words,
                    request_id=request_id,
                    archive=archive,
                    source=proposed,
                )
            assert (await identities.get("editor")).spec_digest == prior
        assert [call["action"] for call in archive.calls] == ["reserve", "reserve"]
        assert "café" not in json.dumps(archive.calls, ensure_ascii=False)
        archive.calls.clear()

        saved = await identities.instruction_origin_reserve(
            **edit,
            words=_WORDS,
            request_id="save",
            source=source,
            archive=archive,
        )
        assert set(saved) == {"change", "pending"}
        assert saved["change"]["outcome"] == "done"
        link = saved["pending"]
        assert link and link["edit"]["requester"] == _HOST
        assert link["edit"]["source"] == source
        assert link["edit"]["applied"]["content_sha256"] != source["content_sha256"]
        assert (await identities.get("editor")).instructions == (_WORDS,)
        assert archive.calls == [
            {"action": "reserve", "edit": link["edit"]},
            {"action": "committed", "link": link},
        ]
        with _refused():
            await identities.instruction_origin_complete(pending=link, archive=archive)
        assert len(archive.calls) == 2

        # Reservation and commit precede asynchronous delivery. Only the
        # next turn after the session has received this generation can apply it.
        async def delivered():
            target = link["edit"]
            while True:
                status = await runtime.instruction_status(
                    identity="editor",
                    namespace=target["applied"]["namespace"],
                    key=target["applied"]["key"],
                )
                (member,) = status["members"]
                delivery = member["delivery"]
                if (
                    delivery["state"]["state"] == "current"
                    and delivery["recorded_generation"] == target["target_generation"]
                ):
                    return
                await asyncio.sleep(0.05)

        await asyncio.wait_for(delivered(), timeout=10)
        await _turn(runtime, "Apply the edit")
        # The receipt alone cannot complete a different slot revision, even
        # with exactly the same words and an otherwise matching reservation.
        different = deepcopy(link)
        different["edit"]["applied"]["revision"] += 1
        with _refused():
            await identities.instruction_origin_complete(
                pending=different, archive=archive
            )
        assert len(archive.calls) == 2
        result = await identities.instruction_origin_complete(
            pending=link, archive=archive
        )
        assert result == {"link": link}
        assert archive.calls[2:] == [{"action": "complete", "link": link}]
        with _refused():
            await identities.instruction_origin_complete(pending=link, archive=archive)
        assert "café" not in json.dumps(archive.calls, ensure_ascii=False)

    # A candidate cannot write or obtain authorization for a disclosure.
    # Check all three routes against a real, otherwise valid completed link.
    archive = _Archive(archive_path)
    before = archive_path.read_bytes()
    async with gateway(as_candidate=True) as runtime:
        ids = runtime.identities
        with _refused("candidate_launch"):
            await ids.instruction_origin_reserve(
                name="editor",
                expected_spec_digest=link["edit"]["spec_digest"],
                source=_source(changed),
                request_id="candidate-save",
                words=changed,
                include_forks=True,
                archive=archive,
            )
        with _refused("candidate_launch"):
            await ids.instruction_origin_complete(pending=link, archive=archive)
        with _refused():
            await ids.instruction_origin_verify(
                reader=_READER, link=link, archive=archive
            )
    assert not archive.calls
    assert archive_path.read_bytes() == before

    async with gateway() as runtime:
        verify = runtime.identities.instruction_origin_verify
        # Corrupt native evidence must fail before consulting the host.
        with _refused():
            await verify(
                reader=_READER,
                archive=archive,
                link={**link, "receipt_digest": "sha256:" + "0" * 64},
            )
        changed_source = deepcopy(link)
        changed_source["edit"]["source"] = _source(changed)
        with _refused():
            await verify(reader=_READER, archive=archive, link=changed_source)
        assert not archive.calls
        other = _person("reviewer", "unrelated.example")
        with _refused():
            await verify(reader=other, link=link, archive=archive)
        assert await verify(reader=_READER, link=link, archive=archive) == {
            "verified": True
        }
        # The gateway must bound a host decision that never arrives. The
        # outer deadline fails the test if the gateway itself does not answer.
        blocked = []

        async def unresponsive_host(params):
            blocked.append(params)
            await asyncio.Event().wait()
            return {"accepted": False}

        with _refused():
            await asyncio.wait_for(
                verify(reader=_READER, link=link, archive=unresponsive_host), timeout=12
            )
        assert blocked == [{"action": "disclose", "reader": _READER, "link": link}]

        archive.withdraw()
        with _refused():
            await verify(reader=_READER, link=link, archive=archive)
        assert archive.calls == [
            {"action": "disclose", "reader": reader, "link": link}
            for reader in (other, _READER, _READER)
        ]

        # Ordinary updates retain no association. Even with the old link
        # available, a superseded edit must stop before asking for disclosure.
        archive.calls.clear()
        identities = runtime.identities
        replacement = await identities.update(
            "editor",
            expected_spec_digest=link["edit"]["spec_digest"],
            request_id="replace",
            set=AgentSet(instructions=["Use the new style guide."]),
        )
        assert isinstance(replacement, IdentityDone)
        with _refused():
            await verify(reader=_READER, link=link, archive=archive)

        sections = ["Use the new style guide.", "Retain the annotations."]
        multiple = await identities.update(
            "editor",
            expected_spec_digest=replacement.agents[0].spec_digest,
            request_id="add-section",
            set=AgentSet(instructions=sections),
        )
        assert isinstance(multiple, IdentityDone)
        unsupported = "instruction_origin_sections_unsupported"
        with _refused(unsupported):
            await verify(reader=_READER, link=link, archive=archive)
        with _refused(unsupported):
            await identities.instruction_origin_reserve(
                name="editor",
                request_id="would-overwrite",
                expected_spec_digest=multiple.agents[0].spec_digest,
                words=_WORDS,
                source=source,
                include_forks=True,
                archive=archive,
            )
        assert not archive.calls
        assert (await identities.get("editor")).instructions == tuple(sections)
