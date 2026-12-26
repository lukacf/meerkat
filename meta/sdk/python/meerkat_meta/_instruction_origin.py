"""One host archive decision scope per private stdio instruction edit or read."""

from __future__ import annotations

import asyncio
import hashlib
import inspect
import re
from collections.abc import Awaitable, Callable
from concurrent.futures import ThreadPoolExecutor
from contextvars import ContextVar, copy_context
from copy import deepcopy
from threading import BoundedSemaphore
from time import monotonic
from typing import Any

from .errors import IDENTITY_REFUSAL_KINDS, RpcError, TransportError
from .identities import INSTRUCTION_NEXT_SESSION_REASONS, INSTRUCTION_OUTCOME_KINDS

Archive = Callable[[dict[str, Any]], dict[str, Any] | Awaitable[dict[str, Any]]]
ARCHIVE_METHOD = "meta/instruction_origin/archive"
RESERVE = "meta/identity/instruction_origin/reserve"
COMPLETE = "meta/identity/instruction_origin/complete"
VERIFY = "meta/identity/instruction_origin/verify"
# The transport supplies the callback envelope id, never a parameter supplied
# to the archive. A callback coroutine gets its own context on the reader loop.
CALLBACK: ContextVar[tuple[str, float]] = ContextVar(
    "instruction_origin_callback", default=("", 0.0)
)
# Start the local budget on receipt, including time waiting for the event loop.
# The gateway starts its own three-second deadline before writing the frame.
CALLBACK_SECONDS = 3.0
# send_async occupies a default executor worker waiting for the gateway.
# Archive decisions must progress even if every default worker is in send_sync.
# Keep room for one queued batch. Overload denies without blocking the loop.
_WORKERS = 4
_ARCHIVES = ThreadPoolExecutor(
    max_workers=_WORKERS, thread_name_prefix="meerkat-archive"
)
_SLOTS = BoundedSemaphore(_WORKERS * 2)
_UNAVAILABLE = "instruction_origin_unavailable"
_KINDS = IDENTITY_REFUSAL_KINDS | {
    _UNAVAILABLE,
    "instruction_origin_sections_unsupported",
    "candidate_launch",
}


def _fields(v: Any, required: str, optional: str = "") -> bool:
    keys = set(required.split())
    return type(v) is dict and keys <= v.keys() <= keys.union(optional.split())


def _text(v: Any) -> bool:
    return type(v) is str and bool(v) and v == v.strip() and v.isprintable()


def _uint(v: Any, minimum: int = 1) -> bool:
    return type(v) is int and minimum <= v < 2**64


def _digest(v: Any) -> bool:
    return type(v) is str and re.fullmatch("sha256:[0-9a-f]{64}", v) is not None


def _human(v: Any) -> bool:
    return (
        _fields(v, "kind id qualification")
        and v["kind"] == "human"
        and _text(v["id"])
        and _fields(v["qualification"], "kind trust_domain_id")
        and v["qualification"]["kind"] == "qualified"
        and _text(v["qualification"]["trust_domain_id"])
    )


def _source(v: Any) -> bool:
    return (
        _fields(
            v,
            "speaker channel message_id message_revision authored_at content_sha256 body_bytes",
        )
        and _human(v["speaker"])
        and all(
            _text(v[k])
            for k in ("channel", "message_id", "message_revision", "authored_at")
        )
        and _digest(v["content_sha256"])
        and _uint(v["body_bytes"])
    )


def _edit(v: Any) -> bool:
    if not _fields(
        v,
        "operation_id request_digest requester previous_spec_revision previous_spec_digest "
        "source mob_id incarnation member life session_id spec_revision spec_digest "
        "target_generation applied",
    ):
        return False
    member, slot = v["member"], v["applied"]
    return (
        v["requester"] == {"kind": "host", "surface": "rpc"}
        and _source(v["source"])
        and all(
            _text(v[k])
            for k in ("operation_id", "mob_id", "incarnation", "life", "session_id")
        )
        and re.fullmatch(r"[0-9]+\.[0-9]+", v["life"]) is not None
        and re.fullmatch(r"host\.[0-9a-f]{32}\..+", v["operation_id"]) is not None
        and all(
            _digest(v[k])
            for k in ("request_digest", "previous_spec_digest", "spec_digest")
        )
        and _uint(v["previous_spec_revision"])
        and _uint(v["spec_revision"])
        and v["spec_revision"] == v["previous_spec_revision"] + 1
        and _uint(v["target_generation"])
        and _fields(member, "identity generation")
        and _text(member["identity"])
        and _uint(member["generation"], 0)
        and _fields(slot, "namespace key revision content_sha256 body_bytes")
        and slot["namespace"] == "meerkat.identity.instructions"
        and _text(slot["key"])
        and _uint(slot["revision"])
        and _digest(slot["content_sha256"])
        and _uint(slot["body_bytes"])
    )


def _link(v: Any) -> bool:
    return (
        _fields(v, "edit receipt_digest")
        and _edit(v["edit"])
        and _digest(v["receipt_digest"])
    )


def _valid_params(method: str, p: dict[str, Any]) -> bool:
    if method == COMPLETE:
        return _link(p["pending"])
    if method == VERIFY:
        return _human(p["reader"]) and _link(p["link"])
    if p["include_forks"] is not True or not _source(p["source"]):
        return False
    if type(p["words"]) is not str or not p["words"]:
        return False
    raw = p["words"].encode("utf-8")
    return (
        _text(p["name"])
        and _text(p["request_id"])
        and _digest(p["expected_spec_digest"])
        and len(raw) == p["source"]["body_bytes"]
        and "sha256:" + hashlib.sha256(raw).hexdigest() == p["source"]["content_sha256"]
    )


def _change(v: Any, name: str, edit: dict[str, Any], *, linked: bool) -> bool:
    if not (
        _fields(v, "outcome operation_id agents")
        and v["outcome"] == "done"
        and v["operation_id"] == edit["operation_id"]
        and type(v["agents"]) is list
        and len(v["agents"]) == 1
    ):
        return False
    agent = v["agents"][0]
    if not (
        _fields(
            agent, "name state spec_revision spec_digest", "session_id instructions"
        )
        and agent["name"] == name
        and agent["state"] == "committed"
        and _uint(agent["spec_revision"])
        # Other edits can restore the expected digest while reserve waits.
        # A later revision can report a commit, but cannot carry this link.
        and agent["spec_revision"] >= edit["spec_revision"]
        and (not linked or agent["spec_revision"] == edit["spec_revision"])
        and agent["spec_digest"] == edit["spec_digest"]
        and agent.get("session_id", edit["session_id"]) == edit["session_id"]
    ):
        return False
    if "instructions" not in agent:
        return True
    step = agent["instructions"]
    if not _fields(step, "kind", "reason"):
        return False
    if type(step["kind"]) is not str:
        return False
    if step["kind"] == "applies_at_next_session":
        return (
            type(step.get("reason")) is str
            and step["reason"] in INSTRUCTION_NEXT_SESSION_REASONS
        )
    return step["kind"] in INSTRUCTION_OUTCOME_KINDS and "reason" not in step


class Call:
    """A single-use callback sequence. Only acknowledged facts can be returned."""

    def __init__(self, method: str, params: dict[str, Any], archive: Archive):
        valid = False
        try:
            valid = callable(archive) and _valid_params(method, params)
        except (UnicodeError, TypeError, ValueError):
            pass
        if not valid:
            raise ValueError("invalid private instruction origin request")
        self.method = method
        self.params = deepcopy(params)
        self._archive = archive
        # Restore this caller's context across the transport reader thread.
        self._context = copy_context()
        self._next = {RESERVE: "reserve", COMPLETE: "complete", VERIFY: "disclose"}[
            method
        ]
        self._reserved: dict[str, Any] | None = None
        self._accepted: dict[str, Any] | None = None
        self._last_callback_id = ""
        self._active = False
        self._in_flight: asyncio.Task | None = None

    def _matches(self, action: str, event: dict[str, Any]) -> bool:
        p = self.params
        if action == "reserve":
            if not _fields(event, "action edit") or not _edit(event["edit"]):
                return False
            edit = event["edit"]
            return (
                edit["source"] == p["source"]
                and edit["applied"]["key"]
                in (
                    p["name"],
                    "sha256:" + hashlib.sha256(p["name"].encode()).hexdigest(),
                )
                and edit["previous_spec_digest"] == p["expected_spec_digest"]
                and edit["operation_id"].split(".", 2)[2] == p["request_id"]
                and edit["mob_id"] == p.get("mob_id", edit["mob_id"])
            )
        if not _link(event.get("link")):
            return False
        if action == "disclose":
            return (
                _fields(event, "action link reader")
                and _human(event["reader"])
                and event["reader"] == p["reader"]
                and event["link"] == p["link"]
            )
        if not _fields(event, "action link"):
            return False
        if action == "committed":
            return event["link"]["edit"] == self._reserved
        return event["link"] == p["pending"]

    async def _decide(self, event: dict[str, Any], deadline: float) -> Any:
        def invoke():
            # Check again on the worker, after any queue delay. Once a host
            # write starts, cancellation can only discard its acknowledgement.
            if not self._active or monotonic() >= deadline:
                return None
            return self._archive(event)

        if inspect.iscoroutinefunction(self._archive):
            decision = invoke()
        else:
            slots = _SLOTS
            if not slots.acquire(blocking=False):
                return None
            try:
                pending = _ARCHIVES.submit(copy_context().run, invoke)
            except BaseException:
                slots.release()
                raise
            # A timed-out write still occupies its slot until the worker exits.
            pending.add_done_callback(lambda _: slots.release())
            decision = await asyncio.wrap_future(pending)
        if inspect.isawaitable(decision):
            return await decision
        return decision

    async def accept(
        self, callback_id: str, deadline: float, event: dict[str, Any]
    ) -> bool:
        if not self._active or not self._next or callback_id == self._last_callback_id:
            return False
        self._last_callback_id = callback_id
        action, self._next = self._next, ""
        try:
            if (
                type(event) is not dict
                or event.get("action") != action
                or not self._matches(action, event)
            ):
                return False
            self._in_flight = asyncio.current_task()
            # Host code may mutate its argument or throw with private details.
            decision = await asyncio.wait_for(
                self._context.run(
                    asyncio.create_task, self._decide(deepcopy(event), deadline)
                ),
                timeout=deadline - monotonic(),
            )
            if (
                not self._active
                or monotonic() >= deadline
                or not _fields(decision, "accepted")
                or decision["accepted"] is not True
            ):
                return False
            if action == "reserve":
                self._reserved = event["edit"]
                self._next = "committed"
            else:
                self._accepted = event["link"]
            return True
        except (Exception, asyncio.CancelledError):  # noqa: BLE001 - private host errors
            # No application exception, archive data or arbitrary host answer
            # reaches the transport's generic callback logging/error path.
            return False
        finally:
            self._in_flight = None

    def _valid_result(self, result: Any) -> bool:
        if self.method == RESERVE:
            return (
                _fields(result, "change pending")
                and self._reserved is not None
                and _change(
                    result["change"],
                    self.params["name"],
                    self._reserved,
                    linked=result["pending"] is not None,
                )
                and (
                    result["pending"] is None
                    or (
                        _link(result["pending"]) and result["pending"] == self._accepted
                    )
                )
            )
        if self._accepted is None:
            return False
        if self.method == COMPLETE:
            return (
                _fields(result, "link")
                and _link(result["link"])
                and result["link"] == self._accepted
            )
        return _fields(result, "verified") and result["verified"] is True

    async def send(
        self, transport: Any, calls: dict[str, Call], request: dict[str, Any]
    ) -> dict[str, Any]:
        rid = request["id"]
        if "mob_id" in request["params"]:
            mob_id = request["params"]["mob_id"]
            if self.method == RESERVE:
                self.params["mob_id"] = mob_id
            else:
                link = self.params["pending" if self.method == COMPLETE else "link"]
                if link["edit"]["mob_id"] != mob_id:
                    raise ValueError(
                        "private instruction origin belongs to another mob"
                    )
        calls[rid] = self
        self._active = True
        failure: Exception
        try:
            reply = await transport.send_async(request)
            code, kind = -32004, _UNAVAILABLE
            if (
                type(reply) is dict
                and reply.get("id") == rid
                and reply.get("jsonrpc") == "2.0"
            ):
                if _fields(reply, "jsonrpc id result") and self._valid_result(
                    reply["result"]
                ):
                    return reply["result"]
                if _fields(reply, "jsonrpc id error") and type(reply["error"]) is dict:
                    error = reply["error"]
                    if type(error.get("code")) is int:
                        code = error["code"]
                    data = error.get("data")
                    if (
                        type(data) is dict
                        and type(data.get("kind")) is str
                        and data["kind"] in _KINDS
                    ):
                        kind = data["kind"]
            failure = RpcError(
                code,
                "private instruction origin unavailable",
                method=self.method,
                data={"kind": kind},
            )
        except Exception:  # noqa: BLE001 - redact transport errors including chained details
            failure = TransportError("private instruction origin outcome unknown")
        finally:
            calls.pop(rid, None)
            self._active = False
            if self._in_flight is not None:
                self._in_flight.cancel()
        raise failure


async def dispatch(calls: dict[str, Call], event: dict[str, Any]) -> dict[str, bool]:
    callback_id, deadline = CALLBACK.get()
    # A task started by host code must not inherit the envelope id.
    CALLBACK.set(("", 0.0))
    match = re.fullmatch(r"cb-origin-[0-9]+-(.+)", callback_id)
    call = calls.get(match[1]) if match else None
    return {
        "accepted": await call.accept(callback_id, deadline, event)
        if call is not None
        else False
    }
