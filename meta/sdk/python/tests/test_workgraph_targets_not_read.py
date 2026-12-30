import pytest
from meerkat_meta import WorkGraphTargetsNotRead
from meerkat_meta.types import WorkGraphGoalResult, WorkGraphItem
from .test_rpc_method_names import make_mock_mob_handle

NOT_READ = {"cause": "read_failed_after_write"}
FINISH_BY = "2030-01-02T03:04:05Z"

ITEM_WRITES = {
    "claim": lambda handle: handle.workgraph_claim("work_test", 1, {"kind": "agent", "id": "a-worker"}),
    "release": lambda handle: handle.workgraph_release("work_test", 1),
    "close": lambda handle: handle.workgraph_close("work_test", 1),
    "block": lambda handle: handle.workgraph_block("work_test", 1),
    "unblock": lambda handle: handle.workgraph_unblock("work_test", 1),
    "evidence/add": lambda handle: handle.workgraph_add_evidence("work_test", 1, {"kind": "finding", "id": "e1"}),
    "policy/escalate": lambda handle: handle.workgraph_escalate_policy("binding_1", "work_test", 1, {"kind": "host_confirmed"}),
}

GOAL_WRITES = {
    "goal/confirm": lambda handle: handle.workgraph_goal_confirm("binding_1", 1),
    "goal/request_close": lambda handle: handle.workgraph_goal_request_close("binding_1", 1),
}


@pytest.mark.asyncio
@pytest.mark.parametrize("method", sorted(ITEM_WRITES))
async def test_an_item_write_carries_targets_not_read_when_its_answer_has_it(method):
    answer = {"item": {"id": "work_test", "revision": 2}, "targets_not_read": NOT_READ}
    handle, calls = make_mock_mob_handle({f"meta/workgraph/{method}": answer})
    item = await ITEM_WRITES[method](handle)
    assert item.targets_not_read == WorkGraphTargetsNotRead(cause="read_failed_after_write")
    assert item.finish_by is None  # not read: this does not say the item has none
    assert item.revision == 2
    assert len(calls) == 1  # The write happened: nothing repeats it.


@pytest.mark.asyncio
@pytest.mark.parametrize("method", sorted(ITEM_WRITES))
async def test_an_item_write_whose_targets_were_read_carries_none(method):
    answer = {"item": {"id": "work_test", "revision": 2, "finish_by": FINISH_BY}}
    handle, _calls = make_mock_mob_handle({f"meta/workgraph/{method}": answer})
    item = await ITEM_WRITES[method](handle)
    assert item.targets_not_read is None
    assert item.finish_by == FINISH_BY


@pytest.mark.asyncio
@pytest.mark.parametrize("method", sorted(GOAL_WRITES))
async def test_a_goal_write_carries_targets_not_read_beside_its_item_and_binding(method):
    answer = {
        "item": {"id": "work_goal", "revision": 4},
        "attention": {"binding_id": "binding_1"},
        "targets_not_read": NOT_READ,
    }
    handle, calls = make_mock_mob_handle({f"meta/workgraph/{method}": answer})
    result = await GOAL_WRITES[method](handle)
    assert result.targets_not_read == WorkGraphTargetsNotRead(cause="read_failed_after_write")
    assert result.item.id == "work_goal"
    assert result.item.finish_by is None
    assert result.attention.binding_id == "binding_1"
    assert len(calls) == 1

    read = {"item": {"id": "work_goal", "revision": 4, "finish_by": FINISH_BY}, "attention": {"binding_id": "binding_1"}}
    handle, _calls = make_mock_mob_handle({f"meta/workgraph/{method}": read})
    result = await GOAL_WRITES[method](handle)
    assert result.targets_not_read is None
    assert result.item.finish_by == FINISH_BY


def test_a_cause_the_sdk_does_not_know_is_read_past():
    result = WorkGraphGoalResult.from_dict({"item": {}, "attention": {}, "targets_not_read": {"cause": "a_later_cause"}})
    assert result.targets_not_read == WorkGraphTargetsNotRead(cause="a_later_cause")
    assert WorkGraphItem.written({"item": {"id": "work_test"}, "targets_not_read": {}}).targets_not_read == WorkGraphTargetsNotRead(cause="")


def test_an_item_that_is_read_carries_no_targets_not_read():
    assert WorkGraphItem.from_dict({"id": "work_test", "finish_by": FINISH_BY}).targets_not_read is None
    assert WorkGraphItem.written({"item": {"id": "work_test"}}).targets_not_read is None
    assert WorkGraphItem.written({"item": {"id": "work_test"}, "targets_not_read": None}).targets_not_read is None
