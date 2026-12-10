"""A decide the gateway refused for one field of its request.

``meta/gating/decide`` answers a request for an open question set or alert
that is at fault in one field with invalid params (``-32602``) and typed
data that names the field and the rule it breaks. Nothing is decided or
recorded for such a request, and the same ``pending_id`` takes the corrected
one. The SDK raises :class:`DecisionFieldInvalidError`. The transport is
mocked: each row says how the gateway's answer is read and what a corrected
request sends.
"""

from __future__ import annotations

import re
from pathlib import Path
from typing import Any
from unittest.mock import MagicMock

import meerkat_meta
import pytest
from meerkat_meta import GatingQuestionAnswer
from meerkat_meta.errors import RpcError
from meerkat_meta.runtime import MobHandle, _rpc_error_from_payload

SET_ID = "decision:" + "a" * 64
SET_DIGEST = "sha256:" + "b" * 64
SENTENCE = "Invalid params: the question `region` has no choice `mars`"
ANSWERED_WIRE = {
    "pending_id": SET_ID,
    "kind": "question_set",
    "outcome": "answered",
    "decided_at_ms": 1720000000123,
}
# The gateway's own declaration of the two vocabularies.
_DECIDE_FIELD_RS = (
    Path(__file__).resolve().parents[3]
    / "crates"
    / "meerkat-meta"
    / "src"
    / "ask_user"
    / "decide_field.rs"
)
FIELD_NAMES = ["decision", "presented_digest", "answers", "answer", "approver_id", "reason"]
FIELD_REASONS = [
    "required",
    "malformed",
    "not_accepted",
    "no_answers",
    "unknown_question",
    "repeated_question",
    "unanswered_given",
    "unknown_choice",
    "free_text_not_allowed",
    "empty_free_text",
    "free_text_too_long",
]


def _refused(
    field: Any = None, reason: Any = None, *, message: str = SENTENCE, **data: Any
) -> RpcError:
    """The gateway's answer to a request at fault in one field."""
    payload: dict[str, Any] = {"kind": "decision_field_invalid", **data}
    if field is not None:
        payload["field"] = field
    if reason is not None:
        payload["reason"] = reason
    return _rpc_error_from_payload(
        {"code": -32602, "message": message, "data": payload},
        request_id="r-1",
        method="meta/gating/decide",
    )


def _handle(answers: list[Any]) -> tuple[MobHandle, list[tuple[str, Any]]]:
    """A handle over a transport that records each request and gives each
    the next of ``answers``: a result, or an error to raise."""
    runtime = MagicMock()
    calls: list[tuple[str, Any]] = []
    pending = list(answers)

    async def rpc(method: str, params: Any = None, *, transport_timeout: Any = None) -> Any:
        calls.append((method, params))
        answer = pending.pop(0)
        if isinstance(answer, Exception):
            raise answer
        return answer

    runtime._rpc = rpc
    handle = MobHandle.__new__(MobHandle)
    handle._runtime = runtime
    return handle, calls


def _wire_tokens(source: str, enum: str) -> list[str]:
    """The wire tokens of a closed enum of the gateway, as its declaration
    lists the variants (``pub(crate) enum <enum> { Variant, ... }``): each
    variant's name in snake case, which is how the gateway writes it."""
    declared = source.split(f"pub(crate) enum {enum} {{")
    assert len(declared) == 2, f"enum {enum} is not declared exactly once"
    body = declared[1].split("\n}\n", 1)[0]
    variants = re.findall(r"^    ([A-Z][A-Za-z]+)\b", body, flags=re.MULTILINE)
    assert variants, f"enum {enum} declares no variant"
    return [re.sub(r"(?<!^)(?=[A-Z])", "_", variant).lower() for variant in variants]


def test_the_reader_of_an_enum_reads_each_variant_once_in_snake_case():
    """The reader's own row: doc lines and a variant's members are not
    variants, and a second declaration of the enum fails."""
    source = (
        "pub(crate) enum Kind {\n"
        "    /// One. Not a variant: Two.\n"
        "    One,\n"
        "    TwoWords { member_id: String },\n"
        "    /// The last.\n"
        "    ThreeLongWords,\n"
        "}\n"
        "\n"
        "pub(crate) enum Other {\n"
        "    Four,\n"
        "}\n"
    )
    assert _wire_tokens(source, "Kind") == ["one", "two_words", "three_long_words"]
    assert _wire_tokens(source, "Other") == ["four"]
    with pytest.raises(AssertionError, match="is not declared exactly once"):
        _wire_tokens(source + source, "Kind")
    with pytest.raises(AssertionError, match="is not declared exactly once"):
        _wire_tokens(source, "Missing")


def test_the_field_vocabularies_are_the_gateways_closed_sets():
    from meerkat_meta import (
        DECISION_FIELD_INVALID_KIND,
        DECISION_FIELD_NAMES,
        DECISION_FIELD_REASONS,
    )

    assert DECISION_FIELD_INVALID_KIND == "decision_field_invalid"
    assert DECISION_FIELD_NAMES == frozenset(FIELD_NAMES)
    assert DECISION_FIELD_REASONS == frozenset(FIELD_REASONS)
    source = _DECIDE_FIELD_RS.read_text(encoding="utf-8")
    assert f'DECISION_FIELD_INVALID_KIND: &str = "{DECISION_FIELD_INVALID_KIND}";' in source
    assert _wire_tokens(source, "DecideField") == FIELD_NAMES, (
        "meerkat_meta.errors.DECISION_FIELD_NAMES and the gateway's DecideField "
        "differ: a field is added or removed in both, and the change is Breaking"
    )
    assert _wire_tokens(source, "DecideFieldReason") == FIELD_REASONS, (
        "meerkat_meta.errors.DECISION_FIELD_REASONS and the gateway's "
        "DecideFieldReason differ: a rule is added or removed in both, and the "
        "change is Breaking"
    )


def test_a_field_refusal_is_typed_with_the_field_the_question_and_the_rule():
    from meerkat_meta import DecisionFieldInvalidError

    refused = _refused({"name": "answer", "question_id": "region"}, "unknown_choice")

    assert type(refused) is DecisionFieldInvalidError
    assert isinstance(refused, RpcError)
    assert refused.code == -32602
    assert str(refused) == SENTENCE
    assert (refused.request_id, refused.method) == ("r-1", "meta/gating/decide")
    assert (refused.field, refused.question_id, refused.reason) == (
        "answer",
        "region",
        "unknown_choice",
    )
    # The gateway's data is kept as it was sent.
    assert refused.data == {
        "kind": "decision_field_invalid",
        "field": {"name": "answer", "question_id": "region"},
        "reason": "unknown_choice",
    }
    assert meerkat_meta.errors.DecisionFieldInvalidError is DecisionFieldInvalidError


@pytest.mark.parametrize("name", [name for name in FIELD_NAMES if name != "answer"])
def test_a_field_of_the_request_is_named_without_a_question(name: str):
    refused = _refused({"name": name}, "required")

    assert (refused.field, refused.question_id, refused.reason) == (name, None, "required")


@pytest.mark.parametrize("reason", FIELD_REASONS)
def test_every_rule_is_read_by_its_name(reason: str):
    assert _refused({"name": "answers"}, reason).reason == reason


def test_only_an_answer_carries_a_question():
    refused = _refused({"name": "answers", "question_id": "region"}, "malformed")

    assert (refused.field, refused.question_id) == ("answers", None)


@pytest.mark.parametrize(
    ("field", "reason"),
    [
        # A rule a later gateway writes, for a field this SDK lists.
        ({"name": "answer", "question_id": "region"}, "too_many_words"),
        # A field a later gateway writes, with a rule this SDK lists.
        ({"name": "attachment", "later_member": 1}, "unknown_choice"),
        # Both.
        ({"name": "attachment"}, "too_many_words"),
        # No field, no rule, or members of another type.
        (None, None),
        (None, "required"),
        ({"name": "answers"}, None),
        ({"name": 7, "question_id": ["region"]}, "required"),
        ("answers", "required"),
        ({"name": "answers"}, {"kind": "required"}),
        ({"name": "answers"}, "Required"),
        # An answer that does not say which question it answers.
        ({"name": "answer"}, "unknown_choice"),
        ({"name": "answer", "question_id": 7}, "unknown_choice"),
    ],
)
def test_a_field_or_a_rule_this_sdk_does_not_list_stays_the_plain_error(
    field: Any, reason: Any
):
    """A later gateway may name a field or a rule this SDK does not list.
    Its answer is read as the refusal it was before fields were named: the
    plain error, never a typed one that reads the token as another, and
    never a failure to read the answer."""
    refused = _refused(field, reason)

    assert type(refused) is RpcError
    assert refused.code == -32602
    assert str(refused) == SENTENCE
    assert (refused.request_id, refused.method) == ("r-1", "meta/gating/decide")
    # The gateway's data is kept as it was sent, for a caller who reads it.
    sent: dict[str, Any] = {"kind": "decision_field_invalid"}
    if field is not None:
        sent["field"] = field
    if reason is not None:
        sent["reason"] = reason
    assert refused.data == sent


def test_the_typed_form_is_read_from_the_plain_error_or_not_at_all():
    from meerkat_meta import DecisionFieldInvalidError

    data = {
        "kind": "decision_field_invalid",
        "field": {"name": "answer", "question_id": "region"},
        "reason": "unknown_choice",
    }
    typed = DecisionFieldInvalidError.from_rpc_error(
        RpcError(-32602, SENTENCE, request_id="r-2", method="meta/gating/decide", data=data)
    )
    assert type(typed) is DecisionFieldInvalidError
    assert (typed.field, typed.question_id, typed.reason) == ("answer", "region", "unknown_choice")
    assert (str(typed), typed.code, typed.request_id, typed.method, typed.data) == (
        SENTENCE,
        -32602,
        "r-2",
        "meta/gating/decide",
        data,
    )
    # The same data under another code, and data that is no object.
    assert DecisionFieldInvalidError.from_rpc_error(RpcError(-32603, SENTENCE, data=data)) is None
    assert DecisionFieldInvalidError.from_rpc_error(RpcError(-32602, SENTENCE)) is None
    assert DecisionFieldInvalidError.from_rpc_error(RpcError(-32602, SENTENCE, data=[data])) is None
    # A field and a rule of the vocabularies under another kind, or under
    # none: the kind is what says the data names a field.
    for kind in ("decision_refused", "invalid_params", "", None):
        other = {**data, "kind": kind}
        assert (
            DecisionFieldInvalidError.from_rpc_error(RpcError(-32602, SENTENCE, data=other))
            is None
        ), kind
    unkinded = {name: member for name, member in data.items() if name != "kind"}
    assert (
        DecisionFieldInvalidError.from_rpc_error(RpcError(-32602, SENTENCE, data=unkinded))
        is None
    )


@pytest.mark.parametrize(
    "payload",
    [
        # Invalid params that name no field: an id that is not pending.
        {"code": -32602, "message": "gating decision failed"},
        # The decision's own refusal: a set that is no longer open.
        {
            "code": -32602,
            "message": f"decision {SET_ID} refused the input: not_open",
            "data": {"kind": "decision_refused", "decision_refusal": {"kind": "not_open"}},
        },
        {
            "code": -32602,
            "message": f"decision {SET_ID} refused the input: expired",
            "data": {"kind": "decision_refused", "decision_refusal": {"kind": "expired"}},
        },
        # The kind on another code is not this refusal.
        {
            "code": -32603,
            "message": "internal",
            "data": {"kind": "decision_field_invalid", "field": {"name": "answers"}},
        },
        # Nor is it with a field and a rule this SDK lists.
        {
            "code": -32603,
            "message": "internal",
            "data": {
                "kind": "decision_field_invalid",
                "field": {"name": "answer", "question_id": "region"},
                "reason": "unknown_choice",
            },
        },
        # A listed field and rule under another kind name no field.
        {
            "code": -32602,
            "message": f"decision {SET_ID} refused the input: not_open",
            "data": {
                "kind": "decision_refused",
                "decision_refusal": {"kind": "not_open"},
                "field": {"name": "answer", "question_id": "region"},
                "reason": "unknown_choice",
            },
        },
        # A candidate launch refuses the decide whole.
        {
            "code": -32047,
            "message": "meta/gating/decide is refused: this gateway is a candidate launch",
            "data": {"kind": "candidate_launch"},
        },
    ],
)
def test_every_other_refusal_of_a_decide_names_no_field(payload: dict[str, Any]):
    from meerkat_meta import DecisionFieldInvalidError

    refused = _rpc_error_from_payload(payload, request_id="r-1", method="meta/gating/decide")

    assert not isinstance(refused, DecisionFieldInvalidError)
    assert refused.data == payload.get("data")


@pytest.mark.asyncio
async def test_the_corrected_answer_goes_to_the_same_request():
    from meerkat_meta import DecisionFieldInvalidError

    handle, calls = _handle([
        _refused({"name": "answer", "question_id": "region"}, "unknown_choice"),
        ANSWERED_WIRE,
    ])
    answers = [
        GatingQuestionAnswer.choice("region", "mars"),
        GatingQuestionAnswer.free_text("start", "After the freeze"),
    ]

    with pytest.raises(DecisionFieldInvalidError) as raised:
        await handle.gating_answer(
            SET_ID, approver_id="desk", presented_digest=SET_DIGEST, answers=answers
        )

    # The refusal names the answer to correct; the other answer stands.
    assert (raised.value.field, raised.value.question_id) == ("answer", "region")
    corrected = [
        GatingQuestionAnswer.choice("region", "eu")
        if answer.question_id == raised.value.question_id
        else answer
        for answer in answers
    ]
    result = await handle.gating_answer(
        SET_ID, approver_id="desk", presented_digest=SET_DIGEST, answers=corrected
    )

    assert result.outcome == "answered"
    assert [method for method, _ in calls] == ["meta/gating/decide"] * 2
    assert [(params["pending_id"], params["presented_digest"]) for _, params in calls] == [
        (SET_ID, SET_DIGEST)
    ] * 2
    assert [params["answers"] for _, params in calls] == [
        [
            {"question_id": "region", "answer": {"kind": "choice", "choice_id": "mars"}},
            {"question_id": "start", "answer": {"kind": "free_text", "text": "After the freeze"}},
        ],
        [
            {"question_id": "region", "answer": {"kind": "choice", "choice_id": "eu"}},
            {"question_id": "start", "answer": {"kind": "free_text", "text": "After the freeze"}},
        ],
    ]


@pytest.mark.asyncio
async def test_an_acknowledgement_and_a_dismissal_raise_the_same_typed_refusal():
    from meerkat_meta import DecisionFieldInvalidError

    handle, calls = _handle([
        _refused({"name": "presented_digest"}, "malformed", message="Invalid params: invalid presented_digest"),
        _refused({"name": "presented_digest"}, "malformed", message="Invalid params: invalid presented_digest"),
    ])

    with pytest.raises(DecisionFieldInvalidError) as acknowledged:
        await handle.gating_acknowledge(SET_ID, approver_id="desk", presented_digest="abc")
    with pytest.raises(DecisionFieldInvalidError) as dismissed:
        await handle.gating_dismiss(SET_ID, approver_id="desk", presented_digest="abc")

    for raised in (acknowledged, dismissed):
        assert (raised.value.field, raised.value.question_id, raised.value.reason) == (
            "presented_digest",
            None,
            "malformed",
        )
    assert len(calls) == 2


def _handle_over_transport(responses: list[dict[str, Any]]) -> tuple[MobHandle, list[Any]]:
    """A handle over the runtime's own request path (``MetaRuntime._rpc``),
    with only the transport replaced: each request is recorded and gets the
    next of ``responses``, a JSON-RPC response as the gateway writes one. The
    runtime itself reads the response and raises what it reads."""
    from meerkat_meta.runtime import MetaRuntime

    sent: list[Any] = []
    pending = list(responses)

    class Transport:
        async def send_async(self, request: Any, timeout: Any = None) -> dict[str, Any]:
            sent.append(request)
            return pending.pop(0)

    runtime = MetaRuntime.__new__(MetaRuntime)
    runtime._transport = Transport()
    handle = MobHandle.__new__(MobHandle)
    handle._runtime = runtime
    return handle, sent


def _refused_on_the_wire(field: Any, reason: Any) -> dict[str, Any]:
    """The gateway's response to a request at fault in one field."""
    return {
        "error": {
            "code": -32602,
            "message": SENTENCE,
            "data": {"kind": "decision_field_invalid", "field": field, "reason": reason},
        }
    }


@pytest.mark.asyncio
async def test_a_field_refusal_is_typed_by_the_runtimes_own_request_path():
    """The typed refusal is raised by the path every call takes, from the
    response the transport hands the runtime: no row's own error object."""
    from meerkat_meta import DecisionFieldInvalidError

    handle, sent = _handle_over_transport([
        _refused_on_the_wire({"name": "answer", "question_id": "region"}, "unknown_choice"),
    ])

    with pytest.raises(DecisionFieldInvalidError) as raised:
        await handle.gating_answer(
            SET_ID,
            approver_id="desk",
            presented_digest=SET_DIGEST,
            answers=[GatingQuestionAnswer.choice("region", "mars")],
        )

    assert (raised.value.field, raised.value.question_id, raised.value.reason) == (
        "answer",
        "region",
        "unknown_choice",
    )
    assert (raised.value.code, str(raised.value), raised.value.method) == (
        -32602,
        SENTENCE,
        "meta/gating/decide",
    )
    assert len(sent) == 1


@pytest.mark.asyncio
@pytest.mark.parametrize(
    ("field", "reason"),
    [
        # A rule a later gateway writes, for a field this SDK lists.
        ({"name": "answer", "question_id": "region"}, "too_many_words"),
        # A field a later gateway writes, with a rule this SDK lists.
        ({"name": "attachment"}, "unknown_choice"),
        # Both.
        ({"name": "attachment"}, "too_many_words"),
    ],
)
async def test_a_token_this_sdk_does_not_list_passes_through_a_call_as_the_plain_error(
    field: Any, reason: Any
):
    """A field or a rule a later gateway writes reaches the caller of a
    gating call as the plain error it was before fields were named, with the
    gateway's data kept: through the runtime's own request path, for the
    three calls that decide."""
    from meerkat_meta import DecisionFieldInvalidError

    data = {"kind": "decision_field_invalid", "field": field, "reason": reason}
    handle, sent = _handle_over_transport([_refused_on_the_wire(field, reason)] * 3)

    raised = []
    with pytest.raises(RpcError) as answered:
        await handle.gating_answer(
            SET_ID,
            approver_id="desk",
            presented_digest=SET_DIGEST,
            answers=[GatingQuestionAnswer.choice("region", "mars")],
        )
    raised.append(answered.value)
    with pytest.raises(RpcError) as dismissed:
        await handle.gating_dismiss(SET_ID, approver_id="desk", presented_digest=SET_DIGEST)
    raised.append(dismissed.value)
    with pytest.raises(RpcError) as acknowledged:
        await handle.gating_acknowledge(SET_ID, approver_id="desk", presented_digest=SET_DIGEST)
    raised.append(acknowledged.value)

    for error in raised:
        assert type(error) is RpcError
        assert not isinstance(error, DecisionFieldInvalidError)
        assert (error.code, str(error), error.method) == (-32602, SENTENCE, "meta/gating/decide")
        assert error.data == data
    assert len(sent) == 3
