"""Typed presentations of the durable decision calls.

A ``DecisionPresentation`` is built from named fields, is checked when it is
built, and sends exactly the gateway's closed request object through
``decisions_present`` and inside a ``DecisionAttestation``. A raw mapping
stays the unchanged path beside it. ``DecisionPresentation.from_rendering``
carries the answer of ``decisions_rendering`` over as it is.

The calls here go to a mocked ``_rpc``: these rows show what leaves the SDK
and what is refused before anything leaves it. What a gateway does with a
presentation, and that the local checks are no stricter than the gateway's,
is shown by ``test_decision_presentations_real_gateway.py``.

The typed names are read from the package when a row runs, so that a tree
without them fails each row with the missing name instead of failing to load
this file.
"""

import json
from dataclasses import replace
from types import MappingProxyType
from typing import get_args

import pytest

import meerkat_meta
from meerkat_meta import decisions

from .test_decisions import DECISION_ID, DIGEST, make_handle

OTHER_DIGEST = "sha256:" + "0123456789abcdef" * 4
REVIEWER = 'principal:["personal_agent","example.org","reviewer"]'
SHOWN_AT_MS = 1_700_000_000_000

# The request object of one presentation as JSON text: the approver audience
# with both options. The TypeScript suite asserts the same text for the same
# presentation (SAME_IN_BOTH_SDKS in decision-presentations.test.ts), so the
# two SDKs send the same members in the same order.
SAME_IN_BOTH_SDKS = (
    '{"audience":{"kind":"approver","approver_id":"team:owners"},'
    '"subject_digest":"' + DIGEST + '",'
    '"parts_shown":[{"index":0,"count":1,"part_digest":"' + DIGEST + '"}],'
    '"channel_ref":"chat:owners",'
    '"message_ref":"message-1",'
    '"at_ms":1700000000000,'
    '"max_part_bytes":16,'
    '"link":{"reference":"document:1","served_digest":"' + DIGEST + '"}}'
)


def public_type(name):
    value = getattr(meerkat_meta, name, None)
    assert value is not None, f"missing public typed presentation export: {name}"
    assert value is getattr(decisions, name, None), f"{name} is not the decisions module's own"
    assert name in meerkat_meta.__all__, f"{name} is not listed in __all__"
    return value


def audience_of(kind):
    if kind == "approver":
        return public_type("DecisionApproverAudience")("team:owners")
    return public_type("DecisionReviewerAudience")(REVIEWER)


def presentation(audience="approver", *, part_size=False, link=False):
    return public_type("DecisionPresentation")(
        audience=audience_of(audience),
        subject_digest=DIGEST,
        parts_shown=[public_type("DecisionCanonicalPart")(0, 1, DIGEST)],
        channel_ref="chat:owners",
        message_ref="message-1",
        at_ms=SHOWN_AT_MS,
        max_part_bytes=16 if part_size else None,
        link=(public_type("DecisionPresentationLink")("document:1", DIGEST) if link else None),
    )


def expected_wire(audience="approver", *, part_size=False, link=False):
    wire = {
        "audience": (
            {"kind": "approver", "approver_id": "team:owners"}
            if audience == "approver"
            else {"kind": "reviewer", "reviewer": REVIEWER}
        ),
        "subject_digest": DIGEST,
        "parts_shown": [{"index": 0, "count": 1, "part_digest": DIGEST}],
        "channel_ref": "chat:owners",
        "message_ref": "message-1",
        "at_ms": SHOWN_AT_MS,
    }
    if part_size:
        wire["max_part_bytes"] = 16
    if link:
        wire["link"] = {"reference": "document:1", "served_digest": DIGEST}
    return wire


def attestation(value):
    return decisions.DecisionAttestation(
        ingress="chat",
        subject="U123",
        scope="session-1",
        event_ref="event-1",
        observed_at_ms=SHOWN_AT_MS + 1,
        presentation=value,
    )


def rendering_answer(*, max_part_bytes=None, parts=None):
    """The answer of ``decisions_rendering``, as a gateway writes it."""
    answer = {
        "decision_id": DECISION_ID,
        "rendering": "Release build 7.",
        "renderer": "render.v1",
        "subject_digest": DIGEST,
        "parts": (
            [{"index": 0, "count": 1, "part_digest": DIGEST}] if parts is None else parts
        ),
    }
    if max_part_bytes is not None:
        answer["max_part_bytes"] = max_part_bytes
    return answer


def shown(**changes):
    """What a host adds to a rendering it showed whole."""
    named = {
        "audience": audience_of("approver"),
        "channel_ref": "chat:owners",
        "message_ref": "message-1",
        "at_ms": SHOWN_AT_MS,
    }
    named.update(changes)
    return named


# ---------------------------------------------------------------------------
# The mapping path is unchanged
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_a_mapping_is_sent_as_it_is_through_both_calls():
    # A mapping is not checked, not converted and not reordered. It leaves as
    # it was given with a member the SDK does not know, an audience kind it
    # does not know, a null link, and with every value the typed form would
    # refuse: a text that is no digest, a part size of 0, an empty channel, a
    # negative time and parts that are no list. The gateway alone reads a
    # mapping. The members are given in an order that is neither the typed
    # form's nor alphabetical.
    raw = {
        "message_ref": "message-1",
        "audience": {"kind": "future"},
        "extra": "keep",
        "link": None,
        "subject_digest": "not a digest",
        "max_part_bytes": 0,
        "channel_ref": "",
        "at_ms": -1,
        "parts_shown": "none",
    }
    given = json.dumps(raw)
    handle, calls = make_handle()
    await handle.decisions_present(DECISION_ID, MappingProxyType(raw))
    await handle.decisions_decide(
        DECISION_ID, approve=True, presented_digest=DIGEST, attestation=attestation(raw)
    )
    assert calls[0][0] == "meta/decisions/present"
    assert list(calls[0][1]) == ["decision_id", "presentation"]
    # Equal as text: the same members with the same values in the same order.
    assert json.dumps(calls[0][1]["presentation"]) == given
    assert json.dumps(calls[1][1]["attestation"]["presentation"]) == given
    # The caller's mapping is as it was.
    assert json.dumps(raw) == given


@pytest.mark.asyncio
async def test_what_is_no_typed_presentation_is_made_a_dict_as_before():
    # `decisions_present` has always made a dict of what it was given. A list
    # of pairs is not a mapping and is still not refused for that.
    pairs = [("channel_ref", "chat:owners"), ("audience", {"kind": "approver"})]
    handle, calls = make_handle()
    await handle.decisions_present(DECISION_ID, pairs)
    assert json.dumps(calls[0][1]["presentation"]) == json.dumps(dict(pairs))


# ---------------------------------------------------------------------------
# The typed form
# ---------------------------------------------------------------------------


def test_the_typed_names_are_public():
    for name in (
        "DecisionPresentation",
        "DecisionCanonicalPart",
        "DecisionPresentationLink",
        "DecisionApproverAudience",
        "DecisionReviewerAudience",
    ):
        public_type(name)
    assert set(get_args(public_type("DecisionAudience"))) == {
        public_type("DecisionApproverAudience"),
        public_type("DecisionReviewerAudience"),
    }


@pytest.mark.asyncio
@pytest.mark.parametrize("audience", ["approver", "reviewer"])
@pytest.mark.parametrize("part_size", [False, True])
@pytest.mark.parametrize("link", [False, True])
async def test_a_typed_presentation_sends_the_exact_request_object(audience, part_size, link):
    value = presentation(audience, part_size=part_size, link=link)
    wire = expected_wire(audience, part_size=part_size, link=link)
    assert value.to_dict() == wire
    handle, calls = make_handle()
    await handle.decisions_present(DECISION_ID, value)
    await handle.decisions_decide(
        DECISION_ID,
        approve=False,
        presented_digest=DIGEST,
        reason="reviewed",
        attestation=attestation(value),
    )
    assert calls == [
        ("meta/decisions/present", {"decision_id": DECISION_ID, "presentation": wire}),
        (
            "meta/decisions/decide",
            {
                "decision_id": DECISION_ID,
                "approve": False,
                "presented_digest": DIGEST,
                "reason": "reviewed",
                "attestation": {
                    "ingress": "chat",
                    "subject": "U123",
                    "scope": "session-1",
                    "event_ref": "event-1",
                    "observed_at_ms": SHOWN_AT_MS + 1,
                    "presentation": wire,
                },
            },
        ),
    ]
    # The same request object given as a mapping sends the same two calls.
    mapping_handle, mapping_calls = make_handle()
    await mapping_handle.decisions_present(DECISION_ID, wire)
    await mapping_handle.decisions_decide(
        DECISION_ID,
        approve=False,
        presented_digest=DIGEST,
        reason="reviewed",
        attestation=attestation(wire),
    )
    assert mapping_calls == calls


@pytest.mark.asyncio
async def test_a_typed_presentation_is_the_same_json_text_from_both_sdks():
    value = presentation(part_size=True, link=True)
    assert json.dumps(value.to_dict(), separators=(",", ":")) == SAME_IN_BOTH_SDKS
    handle, calls = make_handle()
    await handle.decisions_present(DECISION_ID, value)
    await handle.decisions_decide(
        DECISION_ID, approve=True, presented_digest=DIGEST, attestation=attestation(value)
    )
    for sent in (calls[0][1]["presentation"], calls[1][1]["attestation"]["presentation"]):
        assert json.dumps(sent, separators=(",", ":")) == SAME_IN_BOTH_SDKS


def test_omitted_and_none_options_send_the_same_object_and_the_output_is_not_shared():
    value = presentation()
    omitted = public_type("DecisionPresentation")(
        audience=value.audience,
        subject_digest=DIGEST,
        parts_shown=value.parts_shown,
        channel_ref="chat:owners",
        message_ref="message-1",
        at_ms=SHOWN_AT_MS,
    )
    first = omitted.to_dict()
    assert "max_part_bytes" not in first and "link" not in first
    # What `to_dict` returned is the caller's: changing it changes nothing.
    first["parts_shown"][0]["part_digest"] = "changed-output"
    first["audience"]["approver_id"] = "changed-output"
    assert omitted.to_dict() == value.to_dict() == expected_wire()


def test_the_parts_of_a_presentation_are_a_snapshot_of_what_was_given():
    part = public_type("DecisionCanonicalPart")
    given = [part(0, 2, DIGEST), part(1, 2, OTHER_DIGEST)]
    value = replace(presentation(), parts_shown=given)
    given.pop()
    assert value.to_dict()["parts_shown"] == [
        {"index": 0, "count": 2, "part_digest": DIGEST},
        {"index": 1, "count": 2, "part_digest": OTHER_DIGEST},
    ]


def test_a_built_presentation_cannot_be_changed():
    # "Checked when it is built" holds because nothing of a built value can
    # be assigned afterwards, at any depth, and the parts it keeps are a
    # tuple.
    value = presentation(part_size=True, link=True)
    before = value.to_dict()
    with pytest.raises(AttributeError):
        value.subject_digest = "not a digest"
    with pytest.raises(AttributeError):
        value.max_part_bytes = 0
    with pytest.raises(AttributeError):
        value.audience.approver_id = ""
    with pytest.raises(AttributeError):
        value.parts_shown[0].part_digest = "not a digest"
    with pytest.raises(AttributeError):
        value.link.served_digest = "not a digest"
    assert isinstance(value.parts_shown, tuple)
    with pytest.raises(TypeError):
        value.parts_shown[0] = None
    assert value.to_dict() == before


# ---------------------------------------------------------------------------
# Shape and types, refused when the value is built
# ---------------------------------------------------------------------------


@pytest.mark.parametrize(
    "name,kwargs",
    [
        ("DecisionApproverAudience", {}),
        ("DecisionApproverAudience", {"approver_id": 7}),
        ("DecisionApproverAudience", {"approver_id": "a", "reviewer": "r"}),
        ("DecisionReviewerAudience", {}),
        ("DecisionReviewerAudience", {"reviewer": False}),
        ("DecisionReviewerAudience", {"reviewer": "r", "approver_id": "a"}),
        ("DecisionCanonicalPart", {"index": 0, "count": 1}),
        ("DecisionCanonicalPart", {"index": 0, "count": 1, "part_digest": 7}),
        ("DecisionCanonicalPart", {"index": "0", "count": 1, "part_digest": DIGEST}),
        ("DecisionCanonicalPart", {"index": 0.0, "count": 1, "part_digest": DIGEST}),
        ("DecisionCanonicalPart", {"index": 0, "count": 1.0, "part_digest": DIGEST}),
        ("DecisionCanonicalPart", {"index": True, "count": 1, "part_digest": DIGEST}),
        ("DecisionCanonicalPart", {"index": 0, "count": 1, "part_digest": DIGEST, "extra": 1}),
        ("DecisionPresentationLink", {"reference": "r"}),
        ("DecisionPresentationLink", {"reference": "r", "served_digest": []}),
        ("DecisionPresentationLink", {"reference": 4, "served_digest": DIGEST}),
        ("DecisionPresentationLink", {"reference": "r", "served_digest": DIGEST, "extra": 1}),
    ],
)
def test_a_nested_value_refuses_a_missing_wrong_or_unknown_member(name, kwargs):
    constructor = public_type(name)
    with pytest.raises(TypeError):
        constructor(**kwargs)


@pytest.mark.parametrize(
    "member,value",
    [
        ("audience", {"kind": "approver", "approver_id": "a"}),
        ("audience", None),
        ("parts_shown", [{"index": 0, "count": 1, "part_digest": DIGEST}]),
        ("parts_shown", "parts"),
        ("parts_shown", None),
        ("link", {"reference": "r", "served_digest": DIGEST}),
        ("subject_digest", 4),
        ("channel_ref", None),
        ("message_ref", []),
        ("at_ms", True),
        ("at_ms", 1.5),
        # A whole float is no integer either: JSON would write it `1.0`.
        ("at_ms", 1.0),
        ("at_ms", "1"),
        ("at_ms", None),
        ("max_part_bytes", True),
        ("max_part_bytes", 1.5),
        ("max_part_bytes", 1.0),
    ],
)
def test_a_presentation_refuses_a_member_of_the_wrong_type(member, value):
    original = presentation()
    with pytest.raises(TypeError) as refused:
        replace(original, **{member: value})
    assert str(refused.value).startswith(member), str(refused.value)


def test_every_position_of_the_parts_holds_a_part():
    # The TypeScript rows refuse the hole of a sparse array where it stands.
    # A Python sequence has no hole: every position holds a value, and one
    # that is no part, None included, is refused at its position, in the
    # parts given and in the parts of a rendering answer.
    part = public_type("DecisionCanonicalPart")
    with pytest.raises(TypeError) as refused:
        replace(presentation(), parts_shown=[part(0, 3, DIGEST), None, part(2, 3, DIGEST)])
    assert str(refused.value) == "parts_shown[1] must be a DecisionCanonicalPart"
    with pytest.raises(TypeError) as refused:
        from_rendering(
            rendering_answer(
                parts=[
                    {"index": 0, "count": 3, "part_digest": DIGEST},
                    None,
                    {"index": 2, "count": 3, "part_digest": DIGEST},
                ]
            ),
            **shown(),
        )
    assert str(refused.value) == "rendering.parts[1] must be a mapping"


@pytest.mark.parametrize(
    "member", ["audience", "subject_digest", "parts_shown", "channel_ref", "message_ref", "at_ms"]
)
def test_a_presentation_requires_each_mandatory_member(member):
    original = presentation()
    kwargs = {
        "audience": original.audience,
        "subject_digest": DIGEST,
        "parts_shown": original.parts_shown,
        "channel_ref": "chat:owners",
        "message_ref": "message-1",
        "at_ms": SHOWN_AT_MS,
    }
    del kwargs[member]
    with pytest.raises(TypeError):
        public_type("DecisionPresentation")(**kwargs)


def test_a_presentation_refuses_a_member_it_does_not_have():
    original = presentation()
    with pytest.raises(TypeError):
        replace(original, unrecognized="a closed request")


@pytest.mark.parametrize(
    "member,value",
    [
        ("at_ms", -1),
        ("at_ms", 2**64),
        ("max_part_bytes", -1),
        ("max_part_bytes", 2**32),
    ],
)
def test_an_integer_of_a_presentation_stays_inside_its_wire_width(member, value):
    original = presentation()
    with pytest.raises(ValueError) as refused:
        replace(original, **{member: value})
    assert str(refused.value).startswith(member), str(refused.value)


@pytest.mark.parametrize("member", ["index", "count"])
@pytest.mark.parametrize("value", [-1, 2**32])
def test_an_integer_of_a_part_stays_inside_its_wire_width(member, value):
    kwargs = {"index": 0, "count": 1, "part_digest": DIGEST, member: value}
    with pytest.raises(ValueError) as refused:
        public_type("DecisionCanonicalPart")(**kwargs)
    assert str(refused.value).startswith(member), str(refused.value)


def test_the_widest_integers_the_wire_carries_are_accepted():
    # The gateway's whole range: a time is an unsigned 64-bit integer there,
    # and Python's integer holds all of it.
    value = replace(
        presentation(),
        at_ms=2**64 - 1,
        max_part_bytes=2**32 - 1,
        parts_shown=[public_type("DecisionCanonicalPart")(2**32 - 1, 2**32 - 1, DIGEST)],
    )
    wire = value.to_dict()
    assert wire["at_ms"] == 2**64 - 1
    assert wire["max_part_bytes"] == 2**32 - 1
    assert wire["parts_shown"] == [
        {"index": 2**32 - 1, "count": 2**32 - 1, "part_digest": DIGEST}
    ]


# ---------------------------------------------------------------------------
# The three value rules, refused when the value is built
# ---------------------------------------------------------------------------

NOT_A_DIGEST = [
    "",
    "sha256:",
    "sha256:" + "b" * 63,
    "sha256:" + "b" * 65,
    "sha256:" + "B" * 64,
    "sha256:" + "g" * 64,
    "b" * 64,
    "sha512:" + "b" * 64,
    " sha256:" + "b" * 64,
    "sha256:" + "b" * 64 + "\n",
    # What a looser reading of "hex digit" lets through: a digit that is not
    # ASCII (U+0661, ARABIC-INDIC DIGIT ONE), an underscore, a sign.
    "sha256:" + "b" * 63 + "\u0661",
    "sha256:" + "b" * 62 + "_b",
    "sha256:+" + "b" * 63,
    "gateway-validates-digests",
]


@pytest.mark.parametrize("text", NOT_A_DIGEST)
def test_a_digest_is_sha256_and_64_lowercase_hex_digits(text):
    part = public_type("DecisionCanonicalPart")
    link = public_type("DecisionPresentationLink")
    with pytest.raises(ValueError) as refused:
        replace(presentation(), subject_digest=text)
    assert str(refused.value).startswith("subject_digest "), str(refused.value)
    with pytest.raises(ValueError) as refused:
        part(0, 1, text)
    assert str(refused.value).startswith("part_digest "), str(refused.value)
    with pytest.raises(ValueError) as refused:
        link("document:1", text)
    assert str(refused.value).startswith("served_digest "), str(refused.value)


@pytest.mark.parametrize(
    "text", [DIGEST, OTHER_DIGEST, "sha256:" + "0" * 64, "sha256:" + "f" * 64]
)
def test_a_well_formed_digest_is_accepted_whatever_it_names(text):
    # Whether a digest is the held rendering's is the gateway's to say.
    value = replace(
        presentation(),
        subject_digest=text,
        parts_shown=[public_type("DecisionCanonicalPart")(0, 1, text)],
        link=public_type("DecisionPresentationLink")("document:1", text),
    )
    wire = value.to_dict()
    assert wire["subject_digest"] == text
    assert wire["parts_shown"][0]["part_digest"] == text
    assert wire["link"]["served_digest"] == text


def test_the_five_texts_are_not_empty():
    refusals = {
        "approver_id": lambda: public_type("DecisionApproverAudience")(""),
        "reviewer": lambda: public_type("DecisionReviewerAudience")(""),
        "reference": lambda: public_type("DecisionPresentationLink")("", DIGEST),
        "channel_ref": lambda: replace(presentation(), channel_ref=""),
        "message_ref": lambda: replace(presentation(), message_ref=""),
    }
    for member, build in refusals.items():
        with pytest.raises(ValueError) as refused:
            build()
        assert str(refused.value).startswith(f"{member} "), str(refused.value)


def test_a_text_of_one_character_is_accepted():
    value = public_type("DecisionPresentation")(
        audience=public_type("DecisionApproverAudience")("a"),
        subject_digest=DIGEST,
        parts_shown=[],
        channel_ref="c",
        message_ref="m",
        at_ms=SHOWN_AT_MS,
        link=public_type("DecisionPresentationLink")("r", DIGEST),
    )
    wire = value.to_dict()
    assert wire["audience"] == {"kind": "approver", "approver_id": "a"}
    assert (wire["channel_ref"], wire["message_ref"]) == ("c", "m")
    assert wire["link"]["reference"] == "r"
    assert public_type("DecisionReviewerAudience")("r").to_dict() == {
        "kind": "reviewer",
        "reviewer": "r",
    }


def test_a_text_of_spaces_only_is_not_empty_and_is_sent_as_given():
    # "Not empty" is not "not blank". The gateway takes a space as a channel,
    # a message and a link's reference, so the typed form builds it and sends
    # it untrimmed. It builds a space as an approver id and as a reviewer
    # too: the gateway refuses those two by rules of its own.
    value = public_type("DecisionPresentation")(
        audience=public_type("DecisionApproverAudience")(" "),
        subject_digest=DIGEST,
        parts_shown=[],
        channel_ref=" ",
        message_ref="  ",
        at_ms=SHOWN_AT_MS,
        link=public_type("DecisionPresentationLink")(" ", DIGEST),
    )
    wire = value.to_dict()
    assert wire["audience"] == {"kind": "approver", "approver_id": " "}
    assert (wire["channel_ref"], wire["message_ref"]) == (" ", "  ")
    assert wire["link"]["reference"] == " "
    assert public_type("DecisionReviewerAudience")(" ").to_dict() == {
        "kind": "reviewer",
        "reviewer": " ",
    }


def test_a_part_size_is_at_least_one():
    with pytest.raises(ValueError) as refused:
        replace(presentation(), max_part_bytes=0)
    assert str(refused.value).startswith("max_part_bytes "), str(refused.value)
    assert replace(presentation(), max_part_bytes=1).to_dict()["max_part_bytes"] == 1
    assert "max_part_bytes" not in replace(presentation(), max_part_bytes=None).to_dict()


def test_what_only_the_gateway_can_say_is_not_refused_when_the_value_is_built():
    # The typed form mirrors the three rules above and no other. A reference
    # past the gateway's byte limit or with a control character, an approver
    # id with a space, a reviewer that is no principal key, a time of 0, a
    # part outside its own count and a presentation that shows nothing all
    # build: the gateway refuses each of them, in its own words.
    part = public_type("DecisionCanonicalPart")
    value = public_type("DecisionPresentation")(
        audience=public_type("DecisionApproverAudience")("team owners"),
        subject_digest=DIGEST,
        parts_shown=[part(5, 2, DIGEST)],
        channel_ref="c" * 2000,
        message_ref="line one\nline two",
        at_ms=0,
    )
    wire = value.to_dict()
    assert wire["audience"]["approver_id"] == "team owners"
    assert wire["parts_shown"] == [{"index": 5, "count": 2, "part_digest": DIGEST}]
    assert len(wire["channel_ref"]) == 2000
    assert wire["message_ref"] == "line one\nline two"
    assert wire["at_ms"] == 0
    assert public_type("DecisionReviewerAudience")("not a principal key").to_dict() == {
        "kind": "reviewer",
        "reviewer": "not a principal key",
    }
    nothing_shown = replace(presentation(), parts_shown=[])
    assert nothing_shown.to_dict()["parts_shown"] == []
    assert "link" not in nothing_shown.to_dict()


# ---------------------------------------------------------------------------
# From the answer of a rendering read
# ---------------------------------------------------------------------------


def from_rendering(rendering, **named):
    constructor = public_type("DecisionPresentation")
    build = getattr(constructor, "from_rendering", None)
    assert build is not None, "missing DecisionPresentation.from_rendering"
    return build(rendering, **named)


@pytest.mark.asyncio
async def test_from_rendering_carries_the_digest_the_part_size_and_the_parts_over():
    parts = [
        {"index": 0, "count": 2, "part_digest": DIGEST},
        {"index": 1, "count": 2, "part_digest": OTHER_DIGEST},
    ]
    answer = rendering_answer(max_part_bytes=8, parts=parts)
    value = from_rendering(answer, **shown())
    wire = {
        "audience": {"kind": "approver", "approver_id": "team:owners"},
        "subject_digest": DIGEST,
        "max_part_bytes": 8,
        "parts_shown": parts,
        "channel_ref": "chat:owners",
        "message_ref": "message-1",
        "at_ms": SHOWN_AT_MS,
    }
    assert value.to_dict() == wire
    # The answer is read, never changed or kept.
    assert answer == rendering_answer(max_part_bytes=8, parts=parts)
    parts[0]["part_digest"] = OTHER_DIGEST
    assert value.to_dict()["parts_shown"][0]["part_digest"] == DIGEST

    handle, calls = make_handle()
    await handle.decisions_present(DECISION_ID, value)
    await handle.decisions_decide(
        DECISION_ID, approve=True, presented_digest=DIGEST, attestation=attestation(value)
    )
    assert calls[0] == (
        "meta/decisions/present",
        {"decision_id": DECISION_ID, "presentation": value.to_dict()},
    )
    assert calls[1][1]["attestation"]["presentation"] == value.to_dict()


def test_from_rendering_of_an_answer_read_as_one_part_names_no_part_size():
    value = from_rendering(rendering_answer(), **shown())
    assert value.to_dict() == expected_wire()
    # A null part size reads as none, as an absent one does.
    with_null = dict(rendering_answer(), max_part_bytes=None)
    assert from_rendering(with_null, **shown()).to_dict() == expected_wire()


def test_from_rendering_takes_the_link_a_host_showed_beside_the_text():
    link = public_type("DecisionPresentationLink")("document:1", DIGEST)
    value = from_rendering(rendering_answer(), **shown(link=link))
    assert value.to_dict() == expected_wire(link=True)


@pytest.mark.parametrize("member", ["subject_digest", "parts_shown", "max_part_bytes"])
def test_from_rendering_takes_no_digest_parts_or_part_size_beside_the_answer(member):
    # The three come from the answer alone, so that they cannot disagree with
    # what was read: a part size that differs from the one the parts were
    # read with cannot be given. Each value here is one the constructor
    # takes, so the refusal is of the member, not of its value.
    beside = {
        "subject_digest": OTHER_DIGEST,
        "parts_shown": [public_type("DecisionCanonicalPart")(0, 1, DIGEST)],
        "max_part_bytes": 16,
    }
    public_type("DecisionPresentation")(**shown(**beside))
    with pytest.raises(TypeError):
        from_rendering(rendering_answer(max_part_bytes=8), **shown(**{member: beside[member]}))


def test_from_rendering_does_not_guess_parts_an_answer_does_not_hold():
    # An answer without parts builds a presentation that shows none. The SDK
    # adds nothing: whether that counts is the gateway's to say.
    value = from_rendering(rendering_answer(parts=[]), **shown())
    wire = value.to_dict()
    assert wire["parts_shown"] == []
    assert "link" not in wire


def test_from_rendering_reads_past_a_member_it_does_not_know():
    # The rendering answer's shape is the gateway's to grow.
    answer = rendering_answer(
        parts=[{"index": 0, "count": 1, "part_digest": DIGEST, "byte_length": 16}]
    )
    answer["rendered_at_ms"] = 7
    assert from_rendering(answer, **shown()).to_dict() == expected_wire()


@pytest.mark.parametrize(
    "answer,error,path",
    [
        (None, TypeError, "rendering "),
        ("a rendering", TypeError, "rendering "),
        ([], TypeError, "rendering "),
        ({"parts": []}, TypeError, "rendering.subject_digest "),
        ({"subject_digest": 7, "parts": []}, TypeError, "rendering.subject_digest "),
        ({"subject_digest": "sha256:1", "parts": []}, ValueError, "rendering.subject_digest "),
        ({"subject_digest": DIGEST}, TypeError, "rendering.parts "),
        ({"subject_digest": DIGEST, "parts": {}}, TypeError, "rendering.parts "),
        ({"subject_digest": DIGEST, "parts": "parts"}, TypeError, "rendering.parts "),
        ({"subject_digest": DIGEST, "parts": ["part"]}, TypeError, "rendering.parts[0] "),
        (
            {"subject_digest": DIGEST, "parts": [{"index": 0, "count": 1}]},
            TypeError,
            "rendering.parts[0].part_digest ",
        ),
        (
            {
                "subject_digest": DIGEST,
                "parts": [
                    {"index": 0, "count": 2, "part_digest": DIGEST},
                    {"index": 1, "count": 2, "part_digest": "sha256:1"},
                ],
            },
            ValueError,
            "rendering.parts[1].part_digest ",
        ),
        (
            {"subject_digest": DIGEST, "parts": [{"index": "0", "count": 1, "part_digest": DIGEST}]},
            TypeError,
            "rendering.parts[0].index ",
        ),
        (
            {"subject_digest": DIGEST, "parts": [], "max_part_bytes": "8"},
            TypeError,
            "rendering.max_part_bytes ",
        ),
        (
            {"subject_digest": DIGEST, "parts": [], "max_part_bytes": 0},
            ValueError,
            "rendering.max_part_bytes ",
        ),
    ],
)
def test_from_rendering_refuses_what_is_not_a_rendering_answer(answer, error, path):
    with pytest.raises(error) as refused:
        from_rendering(answer, **shown())
    assert str(refused.value).startswith(path), str(refused.value)


def test_from_rendering_checks_what_the_host_adds_as_the_constructor_does():
    with pytest.raises(TypeError) as refused:
        from_rendering(rendering_answer(), **shown(audience={"kind": "approver"}))
    assert str(refused.value).startswith("audience "), str(refused.value)
    with pytest.raises(ValueError) as refused:
        from_rendering(rendering_answer(), **shown(channel_ref=""))
    assert str(refused.value).startswith("channel_ref "), str(refused.value)
