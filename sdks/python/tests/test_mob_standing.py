"""``mob_standing``: where a mob stands, in the words of the wire.

``mob/standing`` answers ``busy``, ``idle``, ``finished``, ``closed``,
``stopped`` or ``unknown`` for a served mob, or the word for why a mob is not
served. ``idle`` is said only on evidence: a quiet running mob whose evidence
was not all read answers ``unknown`` with the causes that stand. The
vocabularies may grow, so the wrapper keeps a word it does not know as it was
sent.
"""

from __future__ import annotations

from typing import Any

import pytest

from meerkat import MeerkatClient

# A quiet running mob whose evidence was all read, as a server sends it.
_QUIET: dict[str, Any] = {
    "mob_id": "quiet",
    "standing": "idle",
    "counts": {
        "roster_transitions": 0,
        "runs": 0,
        "parked_admission": 0,
        "foreground_owners": 0,
    },
}

# A quiet running mob with a member placed on another host, whose work the
# observation does not read: unknown, with the cause that stands.
_UNREAD: dict[str, Any] = {
    "mob_id": "placed",
    "standing": "unknown",
    "causes": ["members_placed"],
    "counts": {
        "roster_transitions": 0,
        "runs": 0,
        "parked_admission": 0,
        "foreground_owners": 0,
    },
}


def _answering_client(answer: dict[str, Any]) -> tuple[MeerkatClient, list[tuple[str, dict[str, Any]]]]:
    client = MeerkatClient()
    sent: list[tuple[str, dict[str, Any]]] = []

    async def fake_request(method, params):
        sent.append((method, params))
        return answer

    client._request = fake_request  # type: ignore[method-assign]
    return client, sent


@pytest.mark.asyncio
async def test_mob_standing_sends_the_mob_id_and_answers_the_standing() -> None:
    client, sent = _answering_client(_QUIET)

    answered = await client.mob_standing("quiet")

    assert answered == _QUIET
    assert answered["standing"] == "idle"
    assert "causes" not in answered
    assert sent == [("mob/standing", {"mob_id": "quiet"})]


@pytest.mark.asyncio
async def test_mob_standing_answers_unknown_with_the_cause_that_stands() -> None:
    client, _sent = _answering_client(_UNREAD)

    answered = await client.mob_standing("placed")

    assert answered == _UNREAD
    assert answered["standing"] == "unknown"
    assert answered["causes"] == ["members_placed"]
    assert answered["counts"] == _QUIET["counts"]


@pytest.mark.asyncio
async def test_mob_standing_answers_a_mob_that_is_not_served_by_its_word_alone() -> None:
    dormant = {"mob_id": "asleep", "standing": "dormant"}
    client, _sent = _answering_client(dormant)

    answered = await client.mob_standing("asleep")

    assert answered == dormant
    assert "counts" not in answered
    assert "causes" not in answered


@pytest.mark.asyncio
async def test_mob_standing_keeps_a_word_this_sdk_does_not_know() -> None:
    # A later server may answer a word or a cause this SDK's types do not
    # list. The call does not fail, and nothing is rewritten to a known word.
    later = {
        "mob_id": "quiet",
        "standing": "a_word_from_a_later_server",
        "reason": "a_reason_from_a_later_server",
        "causes": ["a_cause_from_a_later_server"],
    }
    client, _sent = _answering_client(later)

    answered = await client.mob_standing("quiet")
    assert answered == later
    # Each unknown word is kept as it was sent. The SDK has no helper that
    # classifies a standing: nothing reads the word as idle or as finished,
    # and the reason and the cause are neither defaulted nor dropped.
    assert answered["standing"] == "a_word_from_a_later_server"
    assert answered["standing"] not in ("idle", "finished")
    assert answered["reason"] == "a_reason_from_a_later_server"
    assert answered["causes"] == ["a_cause_from_a_later_server"]


def test_the_generated_types_admit_a_word_this_sdk_does_not_know() -> None:
    # The three vocabularies may grow. The generated aliases say so: each is
    # its known words or any other string, so a type checker accepts an
    # answer that carries a word this SDK does not list.
    import typing

    from meerkat.generated import types as generated

    for alias, known in (
        (generated.WireMobStanding, "unknown"),
        (generated.WireMobStanding, "idle"),
        (generated.WireMobStandingReason, "completed"),
        (generated.WireMobUnknownCause, "members_placed"),
        (generated.WireMobUnknownCause, "observation_timed_out"),
    ):
        alternatives = typing.get_args(alias)
        assert str in alternatives, alias
        listed = [
            word
            for alternative in alternatives
            if typing.get_origin(alternative) is typing.Literal
            for word in typing.get_args(alternative)
        ]
        assert known in listed, alias


# A quiet planner whose helper mobs on the same host are quiet. The mob's own
# observation reads unknown with `owned_mob_members_unread`; the host read the
# mobs its members own with it, answers idle, and says that it composed the
# answer: `composed` holds the mob's own answer. The counts are the mob's own.
_COMPOSED: dict[str, Any] = {
    "mob_id": "planner",
    "standing": "idle",
    "counts": {
        "roster_transitions": 0,
        "runs": 0,
        "parked_admission": 0,
        "foreground_owners": 0,
    },
    "composed": {
        "own_standing": "unknown",
        "own_causes": ["owned_mob_members_unread"],
    },
}


@pytest.mark.asyncio
async def test_mob_standing_keeps_the_mark_of_a_composed_answer() -> None:
    client, _sent = _answering_client(_COMPOSED)

    answered = await client.mob_standing("planner")

    assert answered == _COMPOSED
    assert answered["standing"] == "idle"
    assert answered["composed"]["own_standing"] == "unknown"
    assert answered["composed"]["own_causes"] == ["owned_mob_members_unread"]
    assert answered["counts"] == _QUIET["counts"]

    # The mob's own answer carries no mark, and the wrapper adds none.
    client, _sent = _answering_client(_QUIET)
    own = await client.mob_standing("quiet")
    assert "composed" not in own


@pytest.mark.asyncio
async def test_a_word_this_sdk_does_not_know_is_not_idle_beside_a_mark() -> None:
    # The mark does not weaken the rule of the vocabularies: a standing word
    # this SDK does not know stays that word beside a mark, the words inside
    # the mark are kept as sent, and a member of the mark this SDK does not
    # know is not dropped. Nothing reads any of it as idle.
    later = {
        "mob_id": "planner",
        "standing": "a_word_from_a_later_server",
        "composed": {
            "own_standing": "an_own_word_from_a_later_server",
            "own_causes": ["a_cause_from_a_later_server"],
            "a_member_from_a_later_server": True,
        },
    }
    client, _sent = _answering_client(later)

    answered = await client.mob_standing("planner")

    assert answered == later
    assert answered["standing"] not in ("idle", "finished")
    assert answered["composed"]["own_standing"] == "an_own_word_from_a_later_server"


def test_the_generated_answer_lists_the_mark_as_an_optional_member() -> None:
    # The generated types carry the mark: an optional member of the answer,
    # whose own answer is the one member it must have.
    import dataclasses

    from meerkat.generated import types as generated

    answer = {field.name: field for field in dataclasses.fields(generated.MobStandingResult)}
    assert "composed" in answer
    assert answer["composed"].default is None
    assert answer["mob_id"].default is dataclasses.MISSING
    assert answer["standing"].default is dataclasses.MISSING

    mark = {field.name: field for field in dataclasses.fields(generated.WireMobStandingComposed)}
    assert set(mark) == {"own_standing", "own_causes"}
    assert mark["own_standing"].default is dataclasses.MISSING
    assert mark["own_causes"].default is None
