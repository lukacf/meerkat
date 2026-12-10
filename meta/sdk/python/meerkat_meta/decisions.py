"""Durable decisions on the stdio gateway (``meta/decisions/*``).

The host reads, presents and withdraws the durable decisions of the
runtime's persistent state directory through the ``MobHandle`` wrappers
(``decisions_list``, ``decisions_get``, ``decisions_rendering``,
``decisions_present``, ``decisions_withdraw``, ``decisions_decide``). A
``decisions_decide`` without an attestation is the stdio operator's; with a
:class:`DecisionAttestation`, a decision ingress the launch declares
(``runtime_options.decisions``) attests the person who decided.

What a host showed is a :class:`DecisionPresentation`: built from named
fields, checked when it is built, and accepted by ``decisions_present`` and
as the ``presentation`` of a :class:`DecisionAttestation`. A mapping in the
gateway's own request shape is accepted in both places as well, and is sent
as it is.

``decisions_decide`` refuses while this SDK serves a host tool callback
(:class:`~meerkat_meta.errors.DecideInsideToolCallbackError`): an agent's
tool call never becomes a decision.
"""

from __future__ import annotations

import re
from contextvars import ContextVar, Token
from dataclasses import dataclass
from typing import Any, Mapping, Sequence, TypeAlias

from .errors import DecideInsideToolCallbackError

_SERVING_TOOL_CALLBACK: ContextVar[bool] = ContextVar(
    "meerkat_meta_serving_tool_callback", default=False
)


def _enter_tool_callback() -> Token[bool]:
    """Mark the current context (and the tasks it starts) as serving a host
    tool callback."""
    return _SERVING_TOOL_CALLBACK.set(True)


def _leave_tool_callback(token: Token[bool]) -> None:
    _SERVING_TOOL_CALLBACK.reset(token)


def _refuse_inside_tool_callback() -> None:
    if _SERVING_TOOL_CALLBACK.get():
        raise DecideInsideToolCallbackError()


def _text(member: str, value: object) -> None:
    """``value`` is a string, the type of a text member of the request."""
    if not isinstance(value, str):
        raise TypeError(f"{member} must be a string")


def _unsigned(member: str, value: object, bits: int) -> None:
    """``value`` is an integer the request carries as an unsigned number of
    ``bits`` bits. A ``bool`` is not one."""
    if isinstance(value, bool) or not isinstance(value, int):
        raise TypeError(f"{member} must be an integer")
    if not 0 <= value < 2**bits:
        raise ValueError(f"{member} must be an unsigned {bits}-bit integer")


# The three value rules of a typed presentation follow. Each mirrors a rule
# the gateway applies to the value alone, whatever decision is held, and
# answers as invalid params without naming the member; none is stricter than
# the gateway's. Every other rule is the gateway's alone: the byte limits,
# control and whitespace characters, the form of a principal key, a time of
# 0, and all that depends on the held decision.

_SHA256_DIGEST = re.compile(r"sha256:[0-9a-f]{64}")


def _digest_rule(member: str, value: str) -> None:
    # Mirrors the gateway's digest rule: `is_sha256` in
    # crates/meerkat-core/src/approval/decision/keys.rs, which
    # `Sha256Digest::new` applies when `presentation_from_wire`
    # (crates/meerkat-runtime/src/decision/wire.rs) reads a presentation.
    if _SHA256_DIGEST.fullmatch(value) is None:
        raise ValueError(f'{member} must be "sha256:" and 64 lowercase hex digits')


def _not_empty_rule(member: str, value: str) -> None:
    # Mirrors the "not empty" part of the gateway's rules for the five texts
    # of a presentation: `is_reference` (the channel, the message and a
    # link's reference), `is_approver_id` and `is_principal_key` (a
    # reviewer) in crates/meerkat-core/src/approval/decision/keys.rs, which
    # `presentation_from_wire` (crates/meerkat-runtime/src/decision/wire.rs)
    # applies through each type's `new`.
    if value == "":
        raise ValueError(f"{member} must not be empty")


def _part_size_rule(member: str, value: int) -> None:
    # Mirrors the gateway's part size rule: `presentation_from_wire` in
    # crates/meerkat-runtime/src/decision/wire.rs refuses a part size of 0.
    if value < 1:
        raise ValueError(f"{member} must be at least 1")


@dataclass(frozen=True)
class DecisionApproverAudience:
    """The audience of a presentation shown to whoever acts for the
    decision's approver id."""

    approver_id: str

    def __post_init__(self) -> None:
        _text("approver_id", self.approver_id)
        _not_empty_rule("approver_id", self.approver_id)

    def to_dict(self) -> dict[str, Any]:
        return {"kind": "approver", "approver_id": self.approver_id}


@dataclass(frozen=True)
class DecisionReviewerAudience:
    """The audience of a presentation shown to the decision's named
    reviewer, a principal key."""

    reviewer: str

    def __post_init__(self) -> None:
        _text("reviewer", self.reviewer)
        _not_empty_rule("reviewer", self.reviewer)

    def to_dict(self) -> dict[str, Any]:
        return {"kind": "reviewer", "reviewer": self.reviewer}


# Who a presentation was shown to.
DecisionAudience: TypeAlias = DecisionApproverAudience | DecisionReviewerAudience


@dataclass(frozen=True)
class DecisionCanonicalPart:
    """One canonical part of a rendering, as ``decisions_rendering`` answers
    it: its position from 0, how many parts the split has, and the digest
    of the part's bytes."""

    index: int
    count: int
    part_digest: str

    def __post_init__(self) -> None:
        _unsigned("index", self.index, 32)
        _unsigned("count", self.count, 32)
        _text("part_digest", self.part_digest)
        _digest_rule("part_digest", self.part_digest)

    def to_dict(self) -> dict[str, Any]:
        return {"index": self.index, "count": self.count, "part_digest": self.part_digest}


@dataclass(frozen=True)
class DecisionPresentationLink:
    """The link a summary carried to the full presentation, and the digest
    of the rendering that link served."""

    reference: str
    served_digest: str

    def __post_init__(self) -> None:
        _text("reference", self.reference)
        _not_empty_rule("reference", self.reference)
        _text("served_digest", self.served_digest)
        _digest_rule("served_digest", self.served_digest)

    def to_dict(self) -> dict[str, Any]:
        return {"reference": self.reference, "served_digest": self.served_digest}


@dataclass(frozen=True)
class DecisionPresentation:
    """What a host showed of a decision's rendering: who it was shown to,
    the digest of the rendering, the parts shown, where and when.

    ``audience`` is a :class:`DecisionApproverAudience` or a
    :class:`DecisionReviewerAudience`. ``subject_digest`` is the digest of
    the rendering that was shown. ``parts_shown`` are the parts shown;
    ``max_part_bytes`` is the part size they were read with, ``None`` when
    the rendering was read as one part. ``channel_ref`` and ``message_ref``
    say where it was shown, in the host's own terms, and ``at_ms`` when, by
    the host's clock in UNIX milliseconds. ``link`` is set for a summary a
    surface with a size limit showed.

    :meth:`from_rendering` builds one from the answer of
    ``decisions_rendering`` for a host that showed the whole text.

    Accepted by ``MobHandle.decisions_present`` and as the ``presentation``
    of a :class:`DecisionAttestation`. It is a statement of what was shown
    and grants nothing: the gateway decides whether it counts.

    Checked when it is built, before anything is sent, and not changed
    afterwards: the value is frozen and keeps its parts as a tuple. A member
    of the wrong type raises ``TypeError``; a wrong value raises
    ``ValueError``: an integer outside the width the request carries, a
    digest that is not ``sha256:`` and 64 lowercase hex digits, an empty
    ``approver_id``, ``reviewer``, ``channel_ref``, ``message_ref`` or link
    ``reference``, or a ``max_part_bytes`` of 0. The message begins with the
    member at fault, as the class that raises names it. Everything else is
    the gateway's to say, and it answers with an
    :class:`~meerkat_meta.errors.RpcError`: the length and characters of a
    text, the form of a reviewer's principal key, and whether the
    presentation counts for the held decision.
    """

    audience: DecisionAudience
    subject_digest: str
    parts_shown: Sequence[DecisionCanonicalPart]
    channel_ref: str
    message_ref: str
    at_ms: int
    max_part_bytes: int | None = None
    link: DecisionPresentationLink | None = None

    def __post_init__(self) -> None:
        if not isinstance(self.audience, (DecisionApproverAudience, DecisionReviewerAudience)):
            raise TypeError(
                "audience must be a DecisionApproverAudience or a DecisionReviewerAudience"
            )
        _text("subject_digest", self.subject_digest)
        _digest_rule("subject_digest", self.subject_digest)
        if isinstance(self.parts_shown, (str, bytes, bytearray)) or not isinstance(
            self.parts_shown, Sequence
        ):
            raise TypeError("parts_shown must be a sequence of DecisionCanonicalPart values")
        for position, part in enumerate(self.parts_shown):
            if not isinstance(part, DecisionCanonicalPart):
                raise TypeError(f"parts_shown[{position}] must be a DecisionCanonicalPart")
        # Keep the parts as they were given now, not the caller's list.
        object.__setattr__(self, "parts_shown", tuple(self.parts_shown))
        _text("channel_ref", self.channel_ref)
        _not_empty_rule("channel_ref", self.channel_ref)
        _text("message_ref", self.message_ref)
        _not_empty_rule("message_ref", self.message_ref)
        _unsigned("at_ms", self.at_ms, 64)
        if self.max_part_bytes is not None:
            _unsigned("max_part_bytes", self.max_part_bytes, 32)
            _part_size_rule("max_part_bytes", self.max_part_bytes)
        if self.link is not None and not isinstance(self.link, DecisionPresentationLink):
            raise TypeError("link must be a DecisionPresentationLink or None")

    @classmethod
    def from_rendering(
        cls,
        rendering: Mapping[str, Any],
        *,
        audience: DecisionAudience,
        channel_ref: str,
        message_ref: str,
        at_ms: int,
        link: DecisionPresentationLink | None = None,
    ) -> DecisionPresentation:
        """The presentation of a rendering that was shown whole.

        ``rendering`` is the answer of ``MobHandle.decisions_rendering``. Its
        ``subject_digest``, its ``max_part_bytes`` (none when the rendering
        was read as one part) and its ``parts`` are carried over as they
        are, so that the three cannot disagree with what was read; the
        caller adds who was shown it, where and when, and the link when the
        host showed one beside the text.

        Nothing is added to the answer and nothing is guessed: an answer
        that holds no part builds a presentation that shows none, which the
        gateway refuses without a link (``presentation_incomplete``). A
        member of the answer this SDK does not know is passed over. The
        digest, the part size and the parts are not taken beside the answer.
        An answer that is not a rendering answer raises ``TypeError`` or
        ``ValueError`` as the constructor does, the message naming the
        answer's own member under ``rendering``
        (``rendering.parts[1].part_digest``).

        For a summary that showed no part, build the presentation directly
        with ``parts_shown=[]`` and its ``link``.
        """
        if not isinstance(rendering, Mapping):
            raise TypeError("rendering must be the answer of decisions_rendering: a mapping")
        subject_digest = rendering.get("subject_digest")
        _text("rendering.subject_digest", subject_digest)
        _digest_rule("rendering.subject_digest", subject_digest)
        max_part_bytes = rendering.get("max_part_bytes")
        if max_part_bytes is not None:
            _unsigned("rendering.max_part_bytes", max_part_bytes, 32)
            _part_size_rule("rendering.max_part_bytes", max_part_bytes)
        parts = rendering.get("parts")
        if isinstance(parts, (str, bytes, bytearray)) or not isinstance(parts, Sequence):
            raise TypeError("rendering.parts must be a list")
        parts_shown: list[DecisionCanonicalPart] = []
        for position, part in enumerate(parts):
            if not isinstance(part, Mapping):
                raise TypeError(f"rendering.parts[{position}] must be a mapping")
            try:
                parts_shown.append(
                    DecisionCanonicalPart(
                        index=part.get("index"),
                        count=part.get("count"),
                        part_digest=part.get("part_digest"),
                    )
                )
            except (TypeError, ValueError) as fault:
                raise type(fault)(f"rendering.parts[{position}].{fault}") from None
        return cls(
            audience=audience,
            subject_digest=subject_digest,
            parts_shown=parts_shown,
            channel_ref=channel_ref,
            message_ref=message_ref,
            at_ms=at_ms,
            max_part_bytes=max_part_bytes,
            link=link,
        )

    def to_dict(self) -> dict[str, Any]:
        """The presentation as the gateway's request object. The two options
        are left out when they are ``None``."""
        presentation: dict[str, Any] = {
            "audience": self.audience.to_dict(),
            "subject_digest": self.subject_digest,
            "parts_shown": [part.to_dict() for part in self.parts_shown],
            "channel_ref": self.channel_ref,
            "message_ref": self.message_ref,
            "at_ms": self.at_ms,
        }
        if self.max_part_bytes is not None:
            presentation["max_part_bytes"] = self.max_part_bytes
        if self.link is not None:
            presentation["link"] = self.link.to_dict()
        return presentation


@dataclass(frozen=True)
class DecisionAttestation:
    """A host ingress's attestation of the person who decided.

    ``ingress`` names a decision ingress the launch declares; ``subject`` is
    the person it authenticated; ``scope`` the authentication scope (for
    example the chat session); ``event_ref`` the ingress's reference of the
    decide event, which no other decision may use; ``observed_at_ms`` the
    time the ingress observed it. ``presentation`` is what the ingress showed
    the person, when it showed the decision itself: a
    :class:`DecisionPresentation`, or a mapping in the ``meta/decisions/present``
    shape, which is sent as it is.
    """

    ingress: str
    subject: str
    scope: str
    event_ref: str
    observed_at_ms: int
    presentation: DecisionPresentation | dict[str, Any] | None = None

    def to_dict(self) -> dict[str, Any]:
        attestation: dict[str, Any] = {
            "ingress": self.ingress,
            "subject": self.subject,
            "scope": self.scope,
            "event_ref": self.event_ref,
            "observed_at_ms": self.observed_at_ms,
        }
        if self.presentation is not None:
            attestation["presentation"] = (
                self.presentation.to_dict()
                if isinstance(self.presentation, DecisionPresentation)
                else self.presentation
            )
        return attestation
