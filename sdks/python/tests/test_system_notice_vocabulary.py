"""System-notice rows Core writes must parse through the client's history readers.

The rows below carry the wire shape Core serializes: the block values are the
ones Core's own serialization tests pin (``crates/meerkat-core/src/tool_process.rs``
and ``crates/meerkat-core/src/fork_notice.rs``), and every row is checked
against the generated TypedDicts before it is parsed, so a fixture that drifts
from the generated wire types fails here rather than passing a parse it should
not reach.
"""

from __future__ import annotations

import copy
from typing import Any, get_args, get_origin, get_type_hints

import pytest

from meerkat import MeerkatClient
from meerkat.generated import types as generated

_RUN_ID = "0192f1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b"
_CHILD_SESSION_ID = "0192f1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1c"
_SOURCE_SESSION_ID = "0192f1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1d"


def _recovery_notice_row() -> dict[str, Any]:
    """A notice of kind tool_process_recovery, as Core's restart recovery writes it."""
    return {
        "role": "system_notice",
        "kind": "tool_process_recovery",
        "created_at": "2026-12-10T18:00:00Z",
        "blocks": [
            {
                "type": "tool_process_interrupted",
                "run_id": _RUN_ID,
                "tool_call_id": "call-1",
                "spawner": {"kind": "background_job", "job_id": "job-1"},
                "cessation": {"kind": "killed_by_recovery", "members": 2},
                "disposition": {
                    "kind": "inputs_settled",
                    "inputs": 2,
                    "unrestored": ["peer"],
                },
            }
        ],
    }


def _fork_notice_row() -> dict[str, Any]:
    """The generic notice a fork child's transcript starts with."""
    return {
        "role": "system_notice",
        "kind": "generic",
        "created_at": "2026-12-10T18:00:00Z",
        "blocks": [
            {
                "type": "fork_boundary",
                "child_session_id": _CHILD_SESSION_ID,
                "fork": "transcript",
                "source": {"session_id": _SOURCE_SESSION_ID},
                "source_system_prompt": "not_carried",
                "summary": "This session is a fork of another session.",
                "tools": {"comparison": "not_compared", "reason": "source_not_live"},
            }
        ],
    }


def _typed_dict_members(union: Any) -> list[Any]:
    return [member for member in get_args(union) if hasattr(member, "__required_keys__")]


def _required_keys(typed_dict: Any) -> set[str]:
    # The generated module postpones its annotations and declares
    # total=False, so __required_keys__ is empty; read Required[...] from the
    # resolved hints instead.
    hints = get_type_hints(typed_dict, include_extras=True)
    return {name for name, hint in hints.items() if get_origin(hint) is generated.Required}


def _assert_conforms(value: dict[str, Any], typed_dict: Any) -> None:
    keys = set(value)
    allowed = set(typed_dict.__annotations__)
    assert keys <= allowed, f"{typed_dict.__name__}: fields outside the wire type {keys - allowed}"
    required = _required_keys(typed_dict)
    assert required, f"{typed_dict.__name__}: no required field read from the generated type"
    missing = required - keys
    assert not missing, f"{typed_dict.__name__}: required fields missing {missing}"


def _block_type(block: dict[str, Any]) -> Any:
    for member in _typed_dict_members(generated.SystemNoticeBlock):
        if block["type"] in get_args_flat(get_type_hints(member)["type"]):
            return member
    raise AssertionError(f"no generated block type {block['type']!r}")


def _assert_row_is_wire_shaped(row: dict[str, Any]) -> None:
    _assert_conforms(row, generated.WireSessionMessageSystemNotice)
    assert row["kind"] in get_args_flat(generated.SystemNoticeKind)
    for block in row["blocks"]:
        _assert_conforms(block, _block_type(block))


def get_args_flat(literal_type: Any) -> set[Any]:
    values: set[Any] = set()
    args = get_args(literal_type)
    for arg in args:
        if isinstance(arg, str):
            values.add(arg)
        else:
            values |= get_args_flat(arg)
    return values


@pytest.mark.parametrize(
    "row_factory",
    [_recovery_notice_row, _fork_notice_row],
    ids=["tool_process_recovery", "fork_boundary"],
)
def test_a_session_message_parse_accepts_the_notice(row_factory):
    row = row_factory()
    _assert_row_is_wire_shaped(row)
    message = MeerkatClient._parse_session_message(copy.deepcopy(row))
    assert message.role == "system_notice"


@pytest.mark.parametrize(
    "row_factory",
    [_recovery_notice_row, _fork_notice_row],
    ids=["tool_process_recovery", "fork_boundary"],
)
def test_a_mob_member_history_page_accepts_the_notice(row_factory):
    row = row_factory()
    _assert_row_is_wire_shaped(row)
    result = MeerkatClient._parse_mob_member_history_result(
        {
            "page": {
                "from_index": 0,
                "messages": [copy.deepcopy(row)],
                "message_count": 1,
                "complete": True,
            },
            "generation": 1,
            "provenance": "controlling_host_verified",
        }
    )
    assert len(result.page.messages) == 1


def _generated_block_types() -> set[str]:
    return {
        tag
        for member in _typed_dict_members(generated.SystemNoticeBlock)
        for tag in get_args_flat(get_type_hints(member)['type'])
    }


def test_the_kind_list_equals_the_generated_vocabulary():
    from meerkat.client import _SYSTEM_NOTICE_KINDS

    assert set(_SYSTEM_NOTICE_KINDS) == get_args_flat(generated.SystemNoticeKind)


def test_the_block_type_list_equals_the_generated_vocabulary():
    from meerkat.client import _SYSTEM_NOTICE_BLOCK_TYPES

    generated_types = _generated_block_types()
    assert len(generated_types) == len(_typed_dict_members(generated.SystemNoticeBlock))
    assert set(_SYSTEM_NOTICE_BLOCK_TYPES) == generated_types


@pytest.mark.parametrize(
    ('row_factory', 'field'),
    [
        (_recovery_notice_row, 'run_id'),
        (_recovery_notice_row, 'cessation'),
        (_fork_notice_row, 'child_session_id'),
        (_fork_notice_row, 'tools'),
    ],
)
def test_a_new_block_without_a_required_field_is_still_refused(row_factory, field):
    from meerkat.errors import MeerkatError

    row = row_factory()
    del row['blocks'][0][field]
    with pytest.raises(MeerkatError) as raised:
        MeerkatClient._parse_session_message(row)
    assert raised.value.code == 'INVALID_RESPONSE'


def test_a_newer_tag_inside_an_interrupted_block_is_not_refused():
    # Core decodes a variant it does not know as unknown; the SDK keeps the row.
    row = _recovery_notice_row()
    row['blocks'][0]['cessation'] = {'kind': 'a_cessation_from_a_later_release'}
    message = MeerkatClient._parse_session_message(row)
    assert message.role == 'system_notice'


@pytest.mark.parametrize(
    'row_factory',
    [_recovery_notice_row, _fork_notice_row],
    ids=['tool_process_recovery', 'fork_boundary'],
)
def test_a_session_history_page_accepts_the_notice(row_factory):
    row = row_factory()
    _assert_row_is_wire_shaped(row)
    history = MeerkatClient._parse_session_history(
        {
            'session_id': 'session-1',
            'message_count': 1,
            'offset': 0,
            'has_more': False,
            'messages': [copy.deepcopy(row)],
        }
    )
    assert [message.role for message in history.messages] == ['system_notice']


def test_the_direction_list_equals_the_generated_vocabulary():
    from meerkat.client import _SYSTEM_NOTICE_DIRECTIONS

    assert set(_SYSTEM_NOTICE_DIRECTIONS) == get_args_flat(generated.SystemNoticeDirection)


def test_the_transcript_role_list_equals_the_generated_vocabulary():
    from meerkat.client import _TRANSCRIPT_USER_ROLES

    assert set(_TRANSCRIPT_USER_ROLES) == get_args_flat(generated.TranscriptUserRole)


@pytest.mark.parametrize('source_kind', ['spoken', 'spoken_unmeasured'])
def test_an_assistant_voice_snapshot_without_a_stop_reason_is_accepted(source_kind):
    # Core writes a nonterminal voice snapshot with no stop_reason and its
    # transcript marked spoken_unmeasured; the generated type has stop_reason
    # optional.
    row = {
        'role': 'block_assistant',
        'created_at': '2026-12-10T18:00:00Z',
        'blocks': [
            {
                'block_type': 'transcript',
                'data': {'text': 'still speaking', 'source': {'kind': source_kind}},
            }
        ],
    }
    _assert_conforms(row, generated.WireSessionMessageBlockAssistant)
    message = MeerkatClient._parse_session_message(row)
    assert message.role == 'block_assistant'


def test_the_transcript_source_list_equals_the_generated_vocabulary():
    from meerkat.client import _TRANSCRIPT_SOURCE_KINDS

    tags = {
        tag
        for member in _typed_dict_members(generated.WireTranscriptSource)
        for tag in get_args_flat(get_type_hints(member)['kind'])
    }
    assert set(_TRANSCRIPT_SOURCE_KINDS) == tags


def test_the_stop_reason_list_equals_the_generated_vocabulary():
    from meerkat.client import _WIRE_STOP_REASONS

    assert set(_WIRE_STOP_REASONS) == get_args_flat(generated.WireStopReason)


def test_an_unknown_block_type_is_still_refused():
    # The closed block-type rule is kept: only values the generated union
    # names pass; an unknown inner variant of a known block is a different rule.
    from meerkat.errors import MeerkatError

    row = _fork_notice_row()
    row['blocks'][0]['type'] = 'a_block_from_a_later_release'
    with pytest.raises(MeerkatError) as raised:
        MeerkatClient._parse_session_message(row)
    assert raised.value.code == 'INVALID_RESPONSE'
    assert 'unsupported system-notice block' in str(raised.value)


def test_an_unknown_stop_reason_is_still_refused():
    # stop_reason is optional now, not unchecked.
    from meerkat.errors import MeerkatError

    row = {
        'role': 'block_assistant',
        'created_at': '2026-12-10T18:00:00Z',
        'blocks': [{'block_type': 'text', 'data': {'text': 'done'}}],
        'stop_reason': 'a_reason_from_a_later_release',
    }
    with pytest.raises(MeerkatError) as raised:
        MeerkatClient._parse_session_message(row)
    assert raised.value.code == 'INVALID_RESPONSE'
    assert 'unsupported stop_reason' in str(raised.value)


def _assistant_row(**extra):
    row = {
        'role': 'block_assistant',
        'created_at': '2026-12-10T18:00:00Z',
        'blocks': [{'block_type': 'text', 'data': {'text': 'done'}}],
    }
    row.update(extra)
    return row


def _user_row(**extra):
    row = {'role': 'user', 'created_at': '2026-12-10T18:00:00Z', 'content': 'hello'}
    row.update(extra)
    return row


@pytest.mark.parametrize(
    'row',
    [
        pytest.param(_assistant_row(stop_reason=['end_turn']), id='stop_reason-list'),
        pytest.param(_assistant_row(stop_reason={'kind': 'end_turn'}), id='stop_reason-object'),
        pytest.param(_assistant_row(stop_reason=7), id='stop_reason-number'),
        pytest.param(_user_row(transcript_role=['conversational']), id='transcript_role-list'),
        pytest.param(_user_row(transcript_role={'x': 1}), id='transcript_role-object'),
    ],
)
def test_a_non_string_closed_value_is_refused_as_invalid_response(row):
    from meerkat.errors import MeerkatError

    with pytest.raises(MeerkatError) as raised:
        MeerkatClient._parse_session_message(row)
    assert raised.value.code == 'INVALID_RESPONSE'


def _set_path(row, path, value):
    target = row
    for key in path[:-1]:
        target = target[key]
    target[path[-1]] = value


@pytest.mark.parametrize(
    ('row_factory', 'path', 'value', 'needle'),
    [
        (_recovery_notice_row, ('kind',), 'not_a_kind', 'unsupported system-notice kind'),
        (_fork_notice_row, ('blocks', 0, 'type'), 'not_a_block', 'unsupported system-notice block'),
    ],
)
def test_an_invented_notice_value_is_refused(row_factory, path, value, needle):
    from meerkat.errors import MeerkatError

    row = row_factory()
    _set_path(row, path, value)
    with pytest.raises(MeerkatError) as raised:
        MeerkatClient._parse_session_message(row)
    assert needle in str(raised.value)


def test_each_closed_list_is_consulted():
    # Every value a list holds is accepted and an invented one is refused, so
    # a validator that stops consulting its list turns this red.
    from meerkat.errors import MeerkatError

    def refused(row):
        try:
            MeerkatClient._parse_session_message(row)
        except MeerkatError as error:
            assert error.code == 'INVALID_RESPONSE'
            return True
        return False

    for kind in get_args_flat(generated.SystemNoticeKind):
        assert not refused({'role': 'system_notice', 'kind': kind, 'created_at': 'x'}), kind
    assert refused({'role': 'system_notice', 'kind': 'not_a_kind', 'created_at': 'x'})

    def comms(direction):
        return {
            'role': 'system_notice', 'kind': 'comms', 'created_at': 'x',
            'blocks': [{'type': 'comms', 'direction': direction, 'kind': 'message'}],
        }
    for direction in get_args_flat(generated.SystemNoticeDirection):
        assert not refused(comms(direction)), direction
    assert refused(comms('sideways'))

    def voice(kind):
        source = {'kind': kind, 'debug': 'later'} if kind == 'unknown' else {'kind': kind}
        return _assistant_row(
            blocks=[{'block_type': 'transcript', 'data': {'text': 't', 'source': source}}],
            stop_reason='end_turn',
        )
    source_kinds = {
        tag
        for member in _typed_dict_members(generated.WireTranscriptSource)
        for tag in get_args_flat(get_type_hints(member)['kind'])
    }
    for kind in source_kinds:
        assert not refused(voice(kind)), kind
    assert refused(voice('not_a_source'))

    for role in get_args_flat(generated.TranscriptUserRole):
        assert not refused(_user_row(transcript_role=role)), role
    assert refused(_user_row(transcript_role='not_a_role'))

    for reason in get_args_flat(generated.WireStopReason):
        assert not refused(_assistant_row(stop_reason=reason)), reason
    assert refused(_assistant_row(stop_reason='not_a_reason'))


@pytest.mark.parametrize(
    ('row_factory', 'path'),
    [
        (_recovery_notice_row, ('spawner',)),
        (_recovery_notice_row, ('disposition',)),
        (_recovery_notice_row, ('cessation', 'kind')),
        (_recovery_notice_row, ('spawner', 'kind')),
        (_fork_notice_row, ('summary',)),
        (_fork_notice_row, ('fork',)),
        (_fork_notice_row, ('source_system_prompt',)),
        (_fork_notice_row, ('source',)),
        (_fork_notice_row, ('tools', 'comparison')),
    ],
    ids=lambda value: '.'.join(map(str, value)) if isinstance(value, tuple) else value.__name__,
)
def test_each_required_field_of_the_new_blocks_is_required(row_factory, path):
    from meerkat.errors import MeerkatError

    row = row_factory()
    target = row['blocks'][0]
    for key in path[:-1]:
        target = target[key]
    del target[path[-1]]
    with pytest.raises(MeerkatError) as raised:
        MeerkatClient._parse_session_message(row)
    assert raised.value.code == 'INVALID_RESPONSE'
