"""The generated typed contract of `mob/retire` is the one the last release
had: its answer is typed `MobRetireResult`.

This module is written as a typed caller of the last release would write
it: it annotates the answer of the generated `mob/retire` overload with the
released class, and holds a double of that overload that answers the
released class.

Its `TYPE_CHECKING` block is judged by a type checker, not by pytest. The
check is:

    cd sdks/python
    python -m mypy --warn-unused-ignores --follow-imports=silent \
        tests/test_mob_retire_typed_contract.py

The test suite itself runs no type checker. Pytest runs the rows below: they
read the generated overload's annotation from the generated source and run
the same caller against the double.

The typed contract names the released class, whose member (`retired`) the
answer carries. The answer carries one more member, `reporting_members`,
which the contract does not type: `MobRetireMemberResult` types it, and
`MeerkatClient.retire_mob_member_with_result` and `Mob.retire_with_result`
answer that class.
"""

import ast
import asyncio
import inspect
from collections.abc import Awaitable
from typing import TYPE_CHECKING, Literal, Protocol

from meerkat.generated import rpc_contracts
from meerkat.generated.types import MobMemberParams, MobRetireResult


class RetireRequest(Protocol):
    """The `mob/retire` branch of the generated request protocol, as a caller
    of the last release types a double of it: it answers the released
    class."""

    def __call__(
        self,
        method: Literal["mob/retire"],
        params: MobMemberParams,
        /,
    ) -> Awaitable[MobRetireResult]: ...


async def retire(request: RetireRequest, mob_id: str, agent_identity: str) -> bool:
    """A typed caller: it annotates the answer with the released class."""
    answer: MobRetireResult = await request(
        "mob/retire", MobMemberParams(agent_identity=agent_identity, mob_id=mob_id)
    )
    return answer.retired


async def released_double(
    method: Literal["mob/retire"],
    params: MobMemberParams,
    /,
) -> MobRetireResult:
    """A double of the `mob/retire` branch that answers the released shape."""
    assert method == "mob/retire"
    assert params == MobMemberParams(agent_identity="worker-1", mob_id="mob-1")
    return MobRetireResult(retired=True)


def retire_overload_result() -> str:
    """The return annotation of the generated `mob/retire` overload, as the
    generated source writes it."""
    tree = ast.parse(inspect.getsource(rpc_contracts))
    found = []
    for node in ast.walk(tree):
        if not isinstance(node, ast.FunctionDef) or node.name != "__call__":
            continue
        for arg in node.args.posonlyargs + node.args.args:
            if arg.arg != "method" or arg.annotation is None:
                continue
            if ast.unparse(arg.annotation) == "Literal['mob/retire']":
                assert node.returns is not None
                found.append(ast.unparse(node.returns))
    assert len(found) == 1, found
    return found[0]


def test_the_generated_mob_retire_overload_answers_the_released_class() -> None:
    assert retire_overload_result() == "Awaitable[MobRetireResult]"
    # The name the generated module resolves is the released class itself.
    assert rpc_contracts.MobRetireResult is MobRetireResult


def test_the_released_class_has_its_released_members() -> None:
    assert [
        field.name for field in MobRetireResult.__dataclass_fields__.values()
    ] == ["retired"]


def test_a_typed_caller_of_the_last_release_runs_against_a_double() -> None:
    assert asyncio.run(retire(released_double, "mob-1", "worker-1")) is True


if TYPE_CHECKING:
    from typing import assert_type

    from meerkat.generated.rpc_contracts import RpcRequest

    # mypy with --warn-unused-ignores judges this block. Every line is meant
    # to pass: there is no `type: ignore` here, so a contract that names
    # another class for the answer fails the check at these lines.
    async def _answer_is_the_released_class(
        request: RpcRequest, params: MobMemberParams
    ) -> bool:
        answer = await request("mob/retire", params)
        assert_type(answer, MobRetireResult)
        annotated: MobRetireResult = await request("mob/retire", params)
        return answer.retired and annotated.retired

    def _the_generated_protocol_serves_a_released_double(
        request: RpcRequest,
    ) -> RetireRequest:
        # Where a caller holds a double typed for the released answer, the
        # generated protocol can stand in for it.
        return request

    async def _a_typed_caller_takes_the_generated_protocol(
        request: RpcRequest,
    ) -> bool:
        return await retire(request, "mob-1", "worker-1")
