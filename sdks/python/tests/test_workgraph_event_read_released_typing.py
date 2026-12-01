"""A consumer typed against the WorkGraph event read as the last release published it.

Nothing here names an item newer than that release. The runtime tests hold the
released members of the event and of the event page answer; the ``TYPE_CHECKING``
block is the consumer's own code, which a type checker reads against the SDK.
Direct mypy with ``--warn-unused-ignores`` verifies it: every line type-checks, and
the two lines that reach for a member the released event does not have are errors
(their ignores would be reported as unused if they stopped failing).
"""

import dataclasses
from typing import TYPE_CHECKING, Any, Optional

from meerkat import MeerkatClient
from meerkat.generated.types import (
    WorkEventsResult,
    WorkGraphEvent,
    WorkGraphEventFilter,
    WorkGraphEventsResponse,
)


def test_the_event_holds_its_released_members_in_their_released_order() -> None:
    assert [field.name for field in dataclasses.fields(WorkGraphEvent)] == [
        "at",
        "kind",
        "namespace",
        "realm_id",
        "facts",
        "item_id",
        "payload",
        "seq",
    ]


def test_the_event_page_answer_holds_its_released_members() -> None:
    assert [field.name for field in dataclasses.fields(WorkGraphEventsResponse)] == [
        "events",
        "event_high_water_mark",
        "next_after_seq",
        "truncated",
    ]
    assert [field.name for field in dataclasses.fields(WorkEventsResult)] == [
        "events",
        "event_high_water_mark",
        "next_after_seq",
        "truncated",
    ]


def test_a_released_event_is_built_by_position_and_by_name() -> None:
    by_position = WorkGraphEvent(
        "2026-11-30T10:00:00Z", "created", "default", "example", None, None, None, 7
    )
    by_name = WorkGraphEvent(
        at="2026-11-30T10:00:00Z",
        kind="created",
        namespace="default",
        realm_id="example",
        seq=7,
    )
    assert by_position == by_name


if TYPE_CHECKING:
    from typing import assert_type

    async def _read(client: MeerkatClient) -> list[str]:
        result = await client.list_workgraph_events(
            WorkGraphEventFilter(realm_id="example", limit=10)
        )
        assert_type(result, WorkEventsResult)
        assert_type(result.events, list[Any])
        assert_type(result.truncated, Optional[bool])
        assert_type(result.next_after_seq, Optional[int])
        assert_type(result.event_high_water_mark, Optional[int])
        lines: list[str] = []
        for entry in result.events:
            event: WorkGraphEvent = entry
            lines.append(f"{event.seq} {event.kind} {event.at}")
        return lines

    def _members(event: WorkGraphEvent) -> None:
        assert_type(event.at, str)
        assert_type(event.namespace, str)
        assert_type(event.realm_id, str)
        assert_type(event.facts, Optional[list[Any]])
        assert_type(event.item_id, Optional[str])
        assert_type(event.payload, Optional[Any])
        assert_type(event.seq, Optional[int])

    def _answer(page: WorkGraphEventsResponse) -> list[WorkGraphEvent]:
        assert_type(page.events, list[WorkGraphEvent])
        assert_type(page.truncated, Optional[bool])
        return page.events

    def _built() -> WorkGraphEvent:
        return WorkGraphEvent(
            "2026-11-30T10:00:00Z", "created", "default", "example", None, None, None, 7
        )

    def _no_newer_member(event: WorkGraphEvent) -> None:
        # The released event has no actor: reading one and building with one
        # are both errors for this consumer.
        event.actor  # type: ignore[attr-defined]
        WorkGraphEvent(  # type: ignore[call-arg]
            at="2026-11-30T10:00:00Z",
            kind="created",
            namespace="default",
            realm_id="example",
            actor=None,
        )
