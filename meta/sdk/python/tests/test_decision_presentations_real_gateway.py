"""A typed decision presentation against a real gateway.

One ``rpc_gateway`` process over a persistent state directory for each row,
for a launch with a roster of one long-term agent built through the
self-hosted model route with no credential. The model is the question rows'
local chat-completions fake, which calls the stock tool ``ask_user`` once:
that holds a durable decision (a question set, whose approver id is
``ask_user``) with no provider key and no seeded state.

Each row reads the held decision's rendering (``decisions_rendering``) and
presents it (``decisions_present``):

1. As a mapping, written by hand from the rendering answer: the gateway
   records it. This is what a host did before the typed form, and it passes
   on a tree without the typed form.
2. Typed, built with ``DecisionPresentation.from_rendering``: the gateway
   records what the mapping would have said, for a rendering read as one
   part and for one read in parts; and a summary that shows no part counts
   when its link served the held rendering.
3. Typed, from an answer that holds no part: the SDK builds what it was
   given and the gateway refuses it as incomplete. The SDK does not guess.
4. The three value rules the typed form applies when a value is built (the
   form of a digest, the five texts that are not empty, a part size of at
   least 1) are the gateway's own and no stricter: each value the typed
   form refuses is refused by the gateway as a value fault when it is sent
   as a mapping, and the nearest value the typed form accepts passes the
   gateway's value check.

The gateway process takes this process's environment, so each row first
makes that environment an allow list with the question rows' helper: every
name that is not on it is removed, whatever it is called, and comes back when
the row ends. No provider key reaches the gateway, and none is set as a
placeholder.

The rows run when META_GATEWAY_BIN names a built rpc_gateway. They are
skipped only when the variable is not set; a variable that is set and names
no executable file fails the row. Under ``--require-gateway-cases`` (``make
test-python``) the four are named cases (``conftest.py``): one that is
skipped or fails there fails the run.

What these rows do not show: an attested decide that carries a presentation
(the mocked rows of ``test_decision_presentations.py`` pin what is sent; the
gateway reads the carried presentation with the same type as the presented
one), and the review stage.
"""

from __future__ import annotations

import os
import time
from contextlib import asynccontextmanager
from typing import Any

import pytest

import meerkat_meta
from meerkat_meta import Meta
from meerkat_meta.errors import RpcError

from .test_held_question_at_opening_real_gateway import _only_the_allow_list_is_inherited
from .test_question_opens_while_host_is_connected_real_gateway import (
    _AGENT,
    _ASK_NOW,
    _QUESTION_KIND,
    _AskingModel,
    _OneAgentRoster,
    _until,
)
from .test_wire_cross_mob_real_gateways import _MODEL, _config_toml

# The gateway the rows start: the one this variable names, and no other.
_GATEWAY_BIN = os.environ.get("META_GATEWAY_BIN", "").strip()

pytestmark = pytest.mark.skipif(
    not _GATEWAY_BIN,
    reason="META_GATEWAY_BIN is not set: the rows need it to name a built rpc_gateway",
)

_MOB_TOML = f"""\
[mob]
id = "decision-presentations"

[profiles.worker]
model = "{_MODEL}"
provider = "self_hosted"
self_hosted_server_id = "local"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"""

# The approver id of a held question set.
_ASK_USER = "ask_user"
# The answers the gateway gives a fault in a presentation's value: invalid
# params with no data, and a message that names the kind of value.
_INVALID_PARAMS = -32602
_VALUE_FAULT = "invalid decision request: invalid "


def _typed(name: str) -> Any:
    value = getattr(meerkat_meta, name, None)
    assert value is not None, f"missing public typed presentation export: {name}"
    return value


def _now_ms() -> int:
    return int(time.time() * 1000)


@asynccontextmanager
async def _a_held_question(tmp_path, monkeypatch):
    """A gateway that holds one open question set: its mob handle and the
    decision as the gateway reads it."""
    assert os.path.isfile(_GATEWAY_BIN) and os.access(_GATEWAY_BIN, os.X_OK), (
        f"META_GATEWAY_BIN names no executable file: {_GATEWAY_BIN}"
    )
    # The gateway inherits the allow list and homes of this test only.
    _only_the_allow_list_is_inherited(tmp_path, monkeypatch)
    root = tmp_path / "decision-presentations"
    root.mkdir()
    (root / "mob.toml").write_text(_MOB_TOML)
    fake = _AskingModel()
    runtime = None
    notices: list[dict[str, Any]] = []
    try:
        (root / "config.toml").write_text(_config_toml(fake.base_url))
        runtime = await (
            Meta.builder()
            .gateway(_GATEWAY_BIN)
            .mob(str(root / "mob.toml"))
            .meerkat_config(root / "config.toml")
            .persistent_state(str(root / "state"))
            .roster(_OneAgentRoster())
            .build()
        )
        runtime.on_decision_notice(notices.append)
        handle = runtime.mob_handle()
        await runtime.send(_AGENT, f"{_ASK_NOW}: ask which day to release.")
        await _until(fake.asked, "the model's ask_user call")
        await _until(lambda: len(notices) >= 1, "the notice of the question the agent asked")
        decision = (await handle.decisions_get(notices[0]["decision_id"]))["decision"]
        assert decision["kind"] == _QUESTION_KIND, decision
        assert decision["phase"] == "open", decision
        assert decision["approver_id"] == _ASK_USER, decision
        assert decision.get("presentations", []) == [], decision
        assert decision.get("first_presented_to_approver_at_ms") is None, decision
        yield handle, decision
    finally:
        if runtime is not None:
            await runtime.shutdown()
        fake.close()


def _mapping_of(rendering: dict[str, Any], *, message_ref: str, at_ms: int) -> dict[str, Any]:
    """The presentation of ``rendering`` shown whole to the approver, written
    by hand as the gateway's request object."""
    mapping: dict[str, Any] = {
        "audience": {"kind": "approver", "approver_id": _ASK_USER},
        "subject_digest": rendering["subject_digest"],
        "parts_shown": rendering["parts"],
        "channel_ref": "chat:owners",
        "message_ref": message_ref,
        "at_ms": at_ms,
    }
    if rendering.get("max_part_bytes") is not None:
        mapping["max_part_bytes"] = rendering["max_part_bytes"]
    return mapping


async def _refusal_of(call) -> RpcError:
    with pytest.raises(RpcError) as refused:
        await call
    return refused.value


def _is_a_value_fault(error: RpcError) -> bool:
    return (
        error.code == _INVALID_PARAMS
        and error.data is None
        and str(error).startswith(_VALUE_FAULT)
    )


@pytest.mark.asyncio
async def test_a_presentation_given_as_a_mapping_is_recorded_by_the_gateway(
    tmp_path, monkeypatch
):
    async with _a_held_question(tmp_path, monkeypatch) as (handle, decision):
        decision_id = decision["decision_id"]
        rendering = await handle.decisions_rendering(decision_id)
        assert rendering["subject_digest"] == decision["subject_digest"], rendering
        assert len(rendering["parts"]) == 1, rendering
        assert "max_part_bytes" not in rendering, rendering

        shown_at_ms = _now_ms()
        mapping = _mapping_of(rendering, message_ref="message-1", at_ms=shown_at_ms)
        answer = await handle.decisions_present(decision_id, mapping)
        recorded = answer["decision"]
        assert recorded["presentations"] == [mapping], recorded
        assert recorded["first_presented_to_approver_at_ms"] == shown_at_ms, recorded
        assert recorded["phase"] == "open", recorded


@pytest.mark.asyncio
async def test_a_typed_presentation_built_from_the_rendering_is_recorded_by_the_gateway(
    tmp_path, monkeypatch
):
    presentation = _typed("DecisionPresentation")
    approver = _typed("DecisionApproverAudience")(_ASK_USER)
    async with _a_held_question(tmp_path, monkeypatch) as (handle, decision):
        decision_id = decision["decision_id"]

        # Read as one part, and shown whole.
        rendering = await handle.decisions_rendering(decision_id)
        shown_at_ms = _now_ms()
        typed = presentation.from_rendering(
            rendering,
            audience=approver,
            channel_ref="chat:owners",
            message_ref="message-1",
            at_ms=shown_at_ms,
        )
        # The typed value is the mapping a host wrote by hand before.
        assert typed.to_dict() == _mapping_of(
            rendering, message_ref="message-1", at_ms=shown_at_ms
        )
        recorded = (await handle.decisions_present(decision_id, typed))["decision"]
        assert recorded["presentations"] == [typed.to_dict()], recorded
        assert recorded["first_presented_to_approver_at_ms"] == shown_at_ms, recorded

        # Read in parts of at most 16 bytes: the part size and every part are
        # carried over, and the gateway counts them.
        in_parts = await handle.decisions_rendering(decision_id, max_part_bytes=16)
        assert in_parts["max_part_bytes"] == 16, in_parts
        assert len(in_parts["parts"]) > 1, in_parts
        typed_in_parts = presentation.from_rendering(
            in_parts,
            audience=approver,
            channel_ref="chat:owners",
            message_ref="message-2",
            at_ms=_now_ms(),
        )
        wire = typed_in_parts.to_dict()
        assert wire["max_part_bytes"] == 16 and wire["parts_shown"] == in_parts["parts"], wire
        recorded = (await handle.decisions_present(decision_id, typed_in_parts))["decision"]
        # The latest complete presentation to an audience is the one kept.
        assert recorded["presentations"] == [wire], recorded

        # A summary that showed no part, with the link that served the held
        # rendering: complete by its link.
        summary = presentation(
            audience=approver,
            subject_digest=decision["subject_digest"],
            parts_shown=[],
            channel_ref="chat:owners",
            message_ref="message-3",
            at_ms=_now_ms(),
            link=_typed("DecisionPresentationLink")(
                "https://example.org/decisions/1", decision["subject_digest"]
            ),
        )
        recorded = (await handle.decisions_present(decision_id, summary))["decision"]
        assert recorded["presentations"] == [summary.to_dict()], recorded


@pytest.mark.asyncio
async def test_a_typed_presentation_that_shows_nothing_is_refused_incomplete_by_the_gateway(
    tmp_path, monkeypatch
):
    presentation = _typed("DecisionPresentation")
    approver = _typed("DecisionApproverAudience")(_ASK_USER)
    async with _a_held_question(tmp_path, monkeypatch) as (handle, decision):
        decision_id = decision["decision_id"]
        rendering = await handle.decisions_rendering(decision_id)
        # An answer that holds no part builds a presentation that shows none.
        nothing = presentation.from_rendering(
            dict(rendering, parts=[]),
            audience=approver,
            channel_ref="chat:owners",
            message_ref="message-1",
            at_ms=_now_ms(),
        )
        assert nothing.to_dict()["parts_shown"] == []
        assert "link" not in nothing.to_dict()

        refused = await _refusal_of(handle.decisions_present(decision_id, nothing))
        assert type(refused) is RpcError, type(refused)
        assert refused.code == _INVALID_PARAMS, refused
        assert refused.data == {
            "kind": "decision_refused",
            "decision_refusal": {"kind": "presentation_incomplete"},
        }, refused.data

        # Nothing was recorded: the decision is as it was held.
        after = (await handle.decisions_get(decision_id))["decision"]
        assert after.get("presentations", []) == [], after
        assert after.get("first_presented_to_approver_at_ms") is None, after
        assert after["phase"] == "open", after


@pytest.mark.asyncio
async def test_the_typed_value_rules_are_the_gateways_own_and_no_stricter(tmp_path, monkeypatch):
    presentation = _typed("DecisionPresentation")
    approver_audience = _typed("DecisionApproverAudience")
    reviewer_audience = _typed("DecisionReviewerAudience")
    part = _typed("DecisionCanonicalPart")
    link = _typed("DecisionPresentationLink")
    async with _a_held_question(tmp_path, monkeypatch) as (handle, decision):
        decision_id = decision["decision_id"]
        digest = decision["subject_digest"]
        rendering = await handle.decisions_rendering(decision_id)
        short_digest = digest[:-1]

        def mapping(**changes: Any) -> dict[str, Any]:
            value = _mapping_of(rendering, message_ref="message-1", at_ms=_now_ms())
            value.update(changes)
            return value

        def typed(**changes: Any) -> Any:
            named: dict[str, Any] = {
                "audience": approver_audience(_ASK_USER),
                "subject_digest": digest,
                "parts_shown": [
                    part(one["index"], one["count"], one["part_digest"])
                    for one in rendering["parts"]
                ],
                "channel_ref": "chat:owners",
                "message_ref": "message-1",
                "at_ms": _now_ms(),
            }
            named.update(changes)
            return presentation(**named)

        async def the_gateway_refuses_the_value(sent: dict[str, Any], what: str) -> None:
            refused = await _refusal_of(handle.decisions_present(decision_id, sent))
            assert _is_a_value_fault(refused), (refused.code, str(refused), refused.data)
            assert str(refused) == f"{_VALUE_FAULT}{what}", str(refused)

        # 1. The form of a digest. One hex digit short is refused when the
        #    typed value is built, and by the gateway as a value fault when
        #    the same text is sent as a mapping, in each of the three places.
        for build in (
            lambda: typed(subject_digest=short_digest),
            lambda: part(0, 1, short_digest),
            lambda: link("document:1", short_digest),
        ):
            with pytest.raises(ValueError):
                build()
        await the_gateway_refuses_the_value(mapping(subject_digest=short_digest), "sha256 digest")
        await the_gateway_refuses_the_value(
            mapping(parts_shown=[{"index": 0, "count": 1, "part_digest": short_digest}]),
            "sha256 digest",
        )
        await the_gateway_refuses_the_value(
            mapping(link={"reference": "document:1", "served_digest": short_digest}),
            "sha256 digest",
        )
        #    A digest of the right form that is not the held one is built, and
        #    the gateway reads it: its answer is the decision's refusal, not a
        #    value fault.
        other = "sha256:" + "0" * 64
        assert other != digest
        refused = await _refusal_of(
            handle.decisions_present(
                decision_id, typed(subject_digest=other, parts_shown=[part(0, 1, other)])
            )
        )
        assert not _is_a_value_fault(refused), str(refused)
        assert refused.data == {
            "kind": "decision_refused",
            "decision_refusal": {"kind": "subject_changed"},
        }, refused.data

        # 2. The five texts are not empty.
        for build in (
            lambda: approver_audience(""),
            lambda: reviewer_audience(""),
            lambda: link("", digest),
            lambda: typed(channel_ref=""),
            lambda: typed(message_ref=""),
        ):
            with pytest.raises(ValueError):
                build()
        await the_gateway_refuses_the_value(
            mapping(audience={"kind": "approver", "approver_id": ""}), "approver id"
        )
        await the_gateway_refuses_the_value(
            mapping(audience={"kind": "reviewer", "reviewer": ""}), "principal key"
        )
        await the_gateway_refuses_the_value(
            mapping(link={"reference": "", "served_digest": digest}), "reference"
        )
        await the_gateway_refuses_the_value(mapping(channel_ref=""), "reference")
        await the_gateway_refuses_the_value(mapping(message_ref=""), "reference")
        #    One character is built, and the gateway takes it. The channel,
        #    the message and a link's reference of one character are recorded.
        shortest = typed(
            channel_ref="c",
            message_ref="m",
            parts_shown=[],
            link=link("r", digest),
        )
        recorded = (await handle.decisions_present(decision_id, shortest))["decision"]
        assert recorded["presentations"] == [shortest.to_dict()], recorded
        #    A text of spaces only is not empty either. The gateway takes a
        #    space as a channel, a message and a link's reference, and
        #    records each as it was given: nothing is trimmed on the way.
        spaces = typed(
            channel_ref=" ",
            message_ref="  ",
            parts_shown=[],
            link=link(" ", digest),
        )
        recorded = (await handle.decisions_present(decision_id, spaces))["decision"]
        assert recorded["presentations"] == [spaces.to_dict()], recorded
        kept = recorded["presentations"][0]
        assert (kept["channel_ref"], kept["message_ref"]) == (" ", "  "), kept
        assert kept["link"]["reference"] == " ", kept
        #    An approver id of one character passes the value check: the
        #    gateway's answer is that this decision has another audience.
        refused = await _refusal_of(
            handle.decisions_present(decision_id, typed(audience=approver_audience("a")))
        )
        assert not _is_a_value_fault(refused), str(refused)
        assert refused.data == {
            "kind": "decision_refused",
            "decision_refusal": {"kind": "wrong_audience"},
        }, refused.data
        #    An approver id and a reviewer are the two texts where the
        #    gateway's own rule goes further than "not empty": an approver id
        #    holds no whitespace, and a reviewer is a principal key. The
        #    typed form builds a space as an approver id, and a single
        #    character or a space as a reviewer; the gateway refuses each as
        #    a value fault, which names the rule the typed form leaves to it.
        refused = await _refusal_of(
            handle.decisions_present(decision_id, typed(audience=approver_audience(" ")))
        )
        assert _is_a_value_fault(refused), (refused.code, str(refused), refused.data)
        assert str(refused) == f"{_VALUE_FAULT}approver id", str(refused)
        for text in ("r", " "):
            refused = await _refusal_of(
                handle.decisions_present(decision_id, typed(audience=reviewer_audience(text)))
            )
            assert _is_a_value_fault(refused), (refused.code, str(refused), refused.data)
            assert str(refused) == f"{_VALUE_FAULT}principal key", str(refused)

        # 3. A part size is at least 1.
        with pytest.raises(ValueError):
            typed(max_part_bytes=0)
        await the_gateway_refuses_the_value(mapping(max_part_bytes=0), "part size")
        #    A part size of 1 is built and counted: the rendering read in
        #    parts of one byte and presented as read.
        by_byte = await handle.decisions_rendering(decision_id, max_part_bytes=1)
        assert by_byte["max_part_bytes"] == 1 and len(by_byte["parts"]) > 1, by_byte
        smallest = presentation.from_rendering(
            by_byte,
            audience=approver_audience(_ASK_USER),
            channel_ref="chat:owners",
            message_ref="message-4",
            at_ms=_now_ms(),
        )
        recorded = (await handle.decisions_present(decision_id, smallest))["decision"]
        assert recorded["presentations"] == [smallest.to_dict()], recorded
