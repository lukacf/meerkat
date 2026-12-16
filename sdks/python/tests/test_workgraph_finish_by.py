import dataclasses

import pytest
from meerkat.generated.types import WorkItem, WorkItemView
from meerkat.errors import MeerkatError

TIMESTAMP = "2026-11-18T08:00:00Z"
TARGET = "2030-01-02T03:04:05Z"
RAW = {
    "id": "finish-by-item", "realm_id": "test", "namespace": "default",
    "title": "Informational target", "status": "open", "priority": "medium",
    "completion_policy": {"kind": "self_attest"},
    "failed_child_join_policy": "require_success", "cancelled_child_join_policy": "require_success",
    "machine_state": {}, "revision": 1, "created_at": TIMESTAMP, "updated_at": TIMESTAMP,
}


def test_generated_work_item_view_preserves_finish_by_and_legacy_activation():
    parsed = WorkItemView.from_wire({**RAW, "due_at": TIMESTAMP, "finish_by": TARGET})
    assert parsed.finish_by == TARGET
    assert parsed.due_at == TIMESTAMP
    assert WorkItemView.from_wire(RAW).finish_by is None
    assert WorkItemView.from_wire({**RAW, "finish_by": None}).finish_by is None
    with pytest.raises(MeerkatError) as error:
        WorkItemView.from_wire({**RAW, "finish_by": 42})
    assert "finish_by" in str(error.value)


def test_a_view_holds_every_member_of_the_released_item_and_the_target():
    item_members = [field.name for field in dataclasses.fields(WorkItem)]
    view_members = [field.name for field in dataclasses.fields(WorkItemView)]
    assert sorted(view_members) == sorted([*item_members, "finish_by", "wait_note"])
    answer = {**RAW, "due_at": TIMESTAMP, "labels": ["a"], "finish_by": TARGET}
    item, view = WorkItem.from_wire(answer), WorkItemView.from_wire(answer)
    for name in item_members:
        assert getattr(view, name) == getattr(item, name), name


def test_the_released_work_item_reads_an_answer_that_carries_finish_by_and_loses_nothing_else():
    """`WorkItem` is the type of the last release: it has no `finish_by`. A
    client that reads an answer of this release through it reads past the
    target and keeps every member it knows."""
    assert "finish_by" not in {field.name for field in dataclasses.fields(WorkItem)}
    without = {**RAW, "due_at": TIMESTAMP, "labels": ["a"]}
    assert WorkItem.from_wire({**without, "finish_by": TARGET}) == WorkItem.from_wire(without)


def test_wait_note_is_optional_and_separate_from_readiness():
    note = {"reason": "Await a package", "resume_when": "A reviewer attaches the package"}
    answer = {**RAW, "finish_by": TARGET, "wait_note": note}
    view = WorkItemView.from_wire(answer)
    assert view.wait_note is not None
    assert view.wait_note.reason == note["reason"]
    assert view.wait_note.resume_when == note["resume_when"]
    assert view.finish_by == TARGET
    assert view.snoozed_until is None
    assert WorkItemView.from_wire(RAW).wait_note is None
    assert WorkItemView.from_wire({**RAW, "wait_note": None}).wait_note is None
    assert WorkItem.from_wire(answer) == WorkItem.from_wire(RAW)
    for invalid in (42, {}, {"reason": "Waiting"}, {**note, "resume_when": 42}):
        with pytest.raises(MeerkatError):
            WorkItemView.from_wire({**RAW, "wait_note": invalid})
