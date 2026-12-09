"""The launch preview call of the long-term agents
(``meta/identity/launch_preview``).

The call sends its method with no parameter (the roster previewed is the
launch's own), its answer is typed, the words and reasons are closed
vocabularies mirrored from the gateway's, and a word this SDK does not know
is kept as the gateway sent it.
"""

import re
from pathlib import Path

import pytest

from meerkat_meta.errors import ContractMismatchError, RpcError

from .test_identity_family import make_identities

_LAUNCH_PREVIEW = (
    Path(__file__).resolve().parents[3]
    / "crates"
    / "meerkat-meta"
    / "src"
    / "identity_first"
    / "runtime"
    / "launch_preview.rs"
)

METHOD = "meta/identity/launch_preview"


def agent(name, kind, reason, state, why, *, stored=None, requested="worker"):
    role = {"requested": requested}
    if stored is not None:
        role["stored"] = stored
    return {
        "name": name,
        "change": {"kind": kind, "reason": reason, "detail": f"{name}: {reason}."},
        "role": role,
        "session": {"state": state, "reason": why, "detail": f"{name}: {why}."},
    }


@pytest.mark.asyncio
async def test_launch_preview_sends_no_parameter_and_reads_each_agent():
    from meerkat_meta import (
        LaunchChange,
        LaunchPreview,
        LaunchPreviewAgent,
        LaunchRole,
        LaunchSession,
    )

    identities, transport = make_identities(
        results={
            METHOD: {
                "identities": [
                    agent("desk", "keep", "kept", "resumable", "durable_copy_held", stored="worker"),
                    agent(
                        "reviewer",
                        "change_role",
                        "role_migration_held",
                        "unrestorable",
                        "durable_copy_missing",
                        stored="lead",
                    ),
                    agent("scout", "create", "seat_owed", "fresh", "no_stored_session"),
                ],
                "revision": 4,
            }
        }
    )
    preview = await identities.launch_preview()
    assert transport.calls == [(METHOD, {})]
    assert preview == LaunchPreview(
        identities=(
            LaunchPreviewAgent(
                name="desk",
                change=LaunchChange(kind="keep", reason="kept", detail="desk: kept."),
                role=LaunchRole(requested="worker", stored="worker"),
                session=LaunchSession(
                    state="resumable",
                    reason="durable_copy_held",
                    detail="desk: durable_copy_held.",
                ),
            ),
            LaunchPreviewAgent(
                name="reviewer",
                change=LaunchChange(
                    kind="change_role",
                    reason="role_migration_held",
                    detail="reviewer: role_migration_held.",
                ),
                role=LaunchRole(requested="worker", stored="lead"),
                session=LaunchSession(
                    state="unrestorable",
                    reason="durable_copy_missing",
                    detail="reviewer: durable_copy_missing.",
                ),
            ),
            LaunchPreviewAgent(
                name="scout",
                change=LaunchChange(kind="create", reason="seat_owed", detail="scout: seat_owed."),
                role=LaunchRole(requested="worker", stored=None),
                session=LaunchSession(
                    state="fresh",
                    reason="no_stored_session",
                    detail="scout: no_stored_session.",
                ),
            ),
        ),
        revision=4,
    )


@pytest.mark.asyncio
async def test_a_preview_without_a_revision_and_with_words_this_sdk_does_not_know():
    from meerkat_meta import LAUNCH_CHANGE_KINDS, LAUNCH_SESSION_STATES

    # A caller that is no administrator is answered no revision; a gateway
    # newer than this SDK may send a word it does not list.
    identities, _ = make_identities(
        results={
            METHOD: {
                "identities": [
                    agent("desk", "merge", "merged_by_host", "parked", "parked_by_host"),
                ]
            }
        }
    )
    preview = await identities.launch_preview()
    assert preview.revision is None
    (desk,) = preview.identities
    assert desk.change.kind == "merge" and desk.change.kind not in LAUNCH_CHANGE_KINDS
    assert desk.change.reason == "merged_by_host"
    assert desk.session.state == "parked" and desk.session.state not in LAUNCH_SESSION_STATES
    assert desk.session.reason == "parked_by_host"
    assert desk.role.stored is None

    empty, _ = make_identities(results={METHOD: {"identities": []}})
    assert (await empty.launch_preview()).identities == ()


@pytest.mark.asyncio
@pytest.mark.parametrize(
    "answer",
    [
        {},
        {"identities": "desk"},
        {"identities": [{"name": "desk"}]},
        {"identities": [{**agent("desk", "keep", "kept", "fresh", "no_stored_session"), "name": 7}]},
        {
            "identities": [
                {**agent("desk", "keep", "kept", "fresh", "no_stored_session"), "session": None}
            ]
        },
        {
            "identities": [
                {
                    **agent("desk", "keep", "kept", "fresh", "no_stored_session"),
                    "change": {"kind": "keep", "reason": "kept"},
                }
            ]
        },
        {
            "identities": [
                {
                    **agent("desk", "keep", "kept", "fresh", "no_stored_session"),
                    "role": {"stored": "worker"},
                }
            ]
        },
    ],
)
async def test_a_malformed_preview_is_a_contract_mismatch(answer):
    identities, _ = make_identities(results={METHOD: answer})
    with pytest.raises(ContractMismatchError):
        await identities.launch_preview()


@pytest.mark.asyncio
async def test_a_refusal_of_the_preview_is_raised_as_the_gateway_sent_it():
    error = {"code": -32602, "message": "unsupported parameter: roster"}
    identities, _ = make_identities(errors={METHOD: error})
    with pytest.raises(RpcError) as raised:
        await identities.launch_preview()
    assert raised.value.code == -32602
    assert raised.value.method == METHOD
    assert "unsupported parameter: roster" in str(raised.value)


# ---------------------------------------------------------------------------
# The closed vocabularies are the gateway's
# ---------------------------------------------------------------------------


def _snake_case_tokens(source, enum):
    """The wire tokens of an enum the gateway serializes in snake case: its
    variants, in declaration order, each written as serde writes it."""
    head = f'#[serde(rename_all = "snake_case")]\n#[non_exhaustive]\npub enum {enum} {{\n'
    assert source.count(head) == 1, f"{enum} is not declared once as a snake_case enum"
    body = source.split(head, 1)[1].split("\n}\n", 1)[0]
    variants = re.findall(r"^    ([A-Z][A-Za-z]+),$", body, flags=re.MULTILINE)
    assert variants, f"{enum} lists no variant"
    tokens = [re.sub(r"(?<!^)(?=[A-Z])", "_", variant).lower() for variant in variants]
    assert len(tokens) == len(set(tokens)), f"{enum}: a token is listed twice"
    return tokens


def test_the_reader_of_a_snake_case_enum_reads_its_variants_as_serde_writes_them():
    listing = (
        "#[derive(Debug, Serialize)]\n"
        '#[serde(rename_all = "snake_case")]\n'
        "#[non_exhaustive]\n"
        "pub enum Kind {\n"
        "    /// One.\n"
        "    One,\n"
        "    /// Two words, on\n"
        "    /// two lines.\n"
        "    TwoWords,\n"
        "}\n"
    )
    assert _snake_case_tokens(listing, "Kind") == ["one", "two_words"]
    with pytest.raises(AssertionError, match="is not declared once"):
        _snake_case_tokens(listing, "Other")


def test_the_preview_vocabularies_are_the_gateways():
    from meerkat_meta import (
        LAUNCH_CHANGE_KINDS,
        LAUNCH_CHANGE_REASONS,
        LAUNCH_SESSION_REASONS,
        LAUNCH_SESSION_STATES,
    )

    source = _LAUNCH_PREVIEW.read_text(encoding="utf-8")
    assert LAUNCH_CHANGE_KINDS == frozenset(_snake_case_tokens(source, "LaunchChangeKind"))
    assert LAUNCH_CHANGE_KINDS == {"create", "keep", "change_role", "refused", "unknown"}
    assert LAUNCH_CHANGE_REASONS == frozenset(
        _snake_case_tokens(source, "LaunchChangeReason")
    ), (
        "meerkat_meta.identities.LAUNCH_CHANGE_REASONS and LaunchChangeReason differ: a "
        "reason is added or removed in both, and the change is Breaking"
    )
    assert len(LAUNCH_CHANGE_REASONS) == 20
    assert LAUNCH_SESSION_STATES == frozenset(_snake_case_tokens(source, "LaunchSessionState"))
    assert LAUNCH_SESSION_STATES == {
        "resumable",
        "fresh",
        "unrestorable",
        "unknown_until_launch",
    }
    assert LAUNCH_SESSION_REASONS == frozenset(
        _snake_case_tokens(source, "LaunchSessionReason")
    )
    assert len(LAUNCH_SESSION_REASONS) == 10
