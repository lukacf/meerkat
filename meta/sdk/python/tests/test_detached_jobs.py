"""Detached callback jobs: private wire metadata and host control-plane behavior."""
from __future__ import annotations

import asyncio
from contextvars import Context
from typing import Any

import pytest

from meerkat_meta.agent_builder import CallbackDispatcher
from meerkat_meta.jobs import (
    DetachedJobContext,
    DetachedJobExecution,
    DetachedJobResult,
)
from meerkat_meta.models import SessionBuildOptions


AUTHORITY_1 = {"job_id": "job-1", "attempt_id": "attempt-1", "fence": 7}
AUTHORITY_2 = {"job_id": "job-1", "attempt_id": "attempt-2", "fence": 8}


def start_params(
    authority: dict[str, Any] = AUTHORITY_1,
    *,
    runner_handle: str = "callback:job-1:attempt:1",
) -> dict[str, Any]:
    return {
        "authority": dict(authority),
        "runner": {"name": "example.security_scan", "version": "1"},
        "restart_class": "non_resumable",
        "runner_handle": runner_handle,
        "runner_specification_ref": "blob-args",
        "arguments": {"target": "lan"},
        "credential_scopes": ["network.read"],
    }


class Builder:
    def __init__(self, runner: Any, *, profile_name: str = "network") -> None:
        self.runner = runner
        self.profile_name = profile_name

    async def build_agent(self, options: SessionBuildOptions) -> None:
        options.profile_name = self.profile_name
        options.register_tool(
            "security_scan",
            lambda _args: None,
            execution=DetachedJobExecution(
                runner="example.security_scan",
                version="1",
                restart_class="non_resumable",
                idempotency_scope="interaction_and_arguments",
                submission_timeout_ms=30_000,
                credential_scopes=("network.read",),
                handler=self.runner,
            ),
        )


async def register(
    dispatcher: CallbackDispatcher,
    runner: Any,
    *,
    profile_name: str = "network",
    scope_id: str = "build-1",
) -> dict[str, Any]:
    dispatcher.register_builder(Builder(runner, profile_name=profile_name))
    return await dispatcher.handle_callback(
        "callback/build_agent",
        {"options": {"scope_id": scope_id}},
    )


def test_detached_registration_emits_exact_private_execution_contract() -> None:
    async def runner(_context: DetachedJobContext) -> None:
        return None

    options = SessionBuildOptions(profile_name="network")
    options.register_tool(
        "security_scan",
        lambda _args: None,
        description="Scan the LAN",
        input_schema={"type": "object"},
        execution=DetachedJobExecution(
            runner="example.security_scan",
            version="1",
            restart_class="non_resumable",
            idempotency_scope="interaction_and_arguments",
            submission_timeout_ms=30_000,
            credential_scopes=("network.read",),
            handler=runner,
        ),
    )

    assert options.to_dict()["tools"] == [
        {
            "name": "security_scan",
            "description": "Scan the LAN",
            "input_schema": {"type": "object"},
            "execution": {
                "mode": "detached",
                "runner": {"name": "example.security_scan", "version": "1"},
                "restart_class": "non_resumable",
                "idempotency_scope": "interaction_and_arguments",
                "submission_timeout_ms": 30_000,
                "credential_scopes": ["network.read"],
            },
        }
    ]


@pytest.mark.asyncio
async def test_start_returns_before_work_and_reports_with_exact_authority() -> None:
    entered = asyncio.Event()
    release = asyncio.Event()
    rpc_calls: list[tuple[str, dict[str, Any]]] = []
    resolver_calls: list[tuple[str | None, tuple[str, ...]]] = []

    async def resolve_credentials(
        profile_name: str | None,
        scopes: tuple[str, ...],
    ) -> dict[str, str]:
        resolver_calls.append((profile_name, scopes))
        return {"token": "secret-current-attempt"}

    async def rpc(method: str, params: dict[str, Any]) -> dict[str, Any]:
        rpc_calls.append((method, params))
        return {"job": {"job_id": "job-1"}}

    async def runner(context: DetachedJobContext) -> DetachedJobResult:
        assert context.arguments == {"target": "lan"}
        assert context.credentials == {"token": "secret-current-attempt"}
        await context.progress(1, "started", observed_at_ms=101)
        entered.set()
        await release.wait()
        return DetachedJobResult(result_ref="artifact:scan")

    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(rpc)
    dispatcher.register_job_credential_resolver(resolve_credentials)
    await register(dispatcher, runner)

    result = await asyncio.wait_for(
        dispatcher.handle_callback("callback/job/start", start_params()),
        timeout=0.2,
    )
    assert result == {
        "accepted": True,
        "runner_handle": "callback:job-1:attempt:1",
    }
    await asyncio.wait_for(entered.wait(), timeout=0.2)
    assert resolver_calls == [("network", ("network.read",))]
    assert rpc_calls[0] == (
        "meta/jobs/progress",
        {
            "authority": AUTHORITY_1,
            "cursor": 1,
            "detail": "started",
            "observed_at_ms": 101,
        },
    )

    release.set()
    await dispatcher.wait_for_job_tasks()
    assert rpc_calls[-1] == (
        "meta/jobs/complete",
        {
            "authority": AUTHORITY_1,
            "completed_at_ms": rpc_calls[-1][1]["completed_at_ms"],
            "result_ref": "artifact:scan",
        },
    )
    assert "secret-current-attempt" not in repr(rpc_calls)


@pytest.mark.asyncio
@pytest.mark.parametrize("wait_for_ack", [False, True])
async def test_cancel_before_first_step_skips_work_and_finishes_one_ack(
    wait_for_ack: bool,
) -> None:
    ack_started = asyncio.Event()
    release_ack = asyncio.Event()
    calls: list[str] = []

    async def rpc(method: str, params: dict[str, Any]) -> None:
        calls.append(method)
        assert params["authority"] == AUTHORITY_1
        ack_started.set()
        await release_ack.wait()
        calls.append("ack returned")

    class Runner:
        async def run(self, _context: DetachedJobContext) -> None:
            calls.append("ran")

        async def cancel(self, authority: dict[str, Any]) -> None:
            assert authority == AUTHORITY_1
            calls.append("cancel")
            if wait_for_ack:
                await asyncio.wait_for(ack_started.wait(), timeout=1)

    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(rpc)
    dispatcher.register_job_credential_resolver(lambda _profile, _scopes: {})
    await register(dispatcher, Runner())

    # Neither callback yields before cancellation is requested.
    started = await dispatcher.handle_callback("callback/job/start", start_params())
    assert started["accepted"]
    request = {"authority": AUTHORITY_1}
    for _ in range(2):
        assert await dispatcher.handle_callback("callback/job/cancel", request) == {
            "accepted": True
        }
    release_ack.set()
    await dispatcher.wait_for_job_tasks()
    assert calls == ["cancel", "meta/jobs/cancel_ack", "ack returned"]
    assert await dispatcher.handle_callback("callback/job/cancel", request) == {
        "accepted": False
    }


@pytest.mark.asyncio
async def test_duplicate_start_is_idempotent_and_newer_fence_supersedes_old() -> None:
    starts: list[int] = []
    releases = {7: asyncio.Event(), 8: asyncio.Event()}

    async def runner(context: DetachedJobContext) -> None:
        starts.append(context.authority.fence)
        try:
            await releases[context.authority.fence].wait()
        except asyncio.CancelledError:
            raise

    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(lambda _method, _params: asyncio.sleep(0))
    dispatcher.register_job_credential_resolver(
        lambda _profile, _scopes: {},
    )
    await register(dispatcher, runner)

    first = await dispatcher.handle_callback("callback/job/start", start_params())
    duplicate = await dispatcher.handle_callback("callback/job/start", start_params())
    await asyncio.sleep(0)
    assert first == duplicate
    assert starts == [7]

    second = await dispatcher.handle_callback(
        "callback/job/start",
        start_params(AUTHORITY_2, runner_handle="callback:job-1:attempt:2"),
    )
    await asyncio.sleep(0)
    assert second["accepted"] is True
    assert starts == [7, 8]

    stale = await dispatcher.handle_callback("callback/job/start", start_params())
    assert stale == {
        "accepted": False,
        "runner_handle": "callback:job-1:attempt:1",
    }
    releases[8].set()
    await dispatcher.wait_for_job_tasks()


@pytest.mark.asyncio
async def test_concurrent_duplicate_start_resolves_credentials_and_runs_once() -> None:
    resolver_entered = asyncio.Event()
    release_resolver = asyncio.Event()
    release_runner = asyncio.Event()
    resolver_calls = 0
    starts = 0

    async def resolve_credentials(
        _profile_name: str | None,
        _scopes: tuple[str, ...],
    ) -> dict[str, str]:
        nonlocal resolver_calls
        resolver_calls += 1
        resolver_entered.set()
        await release_resolver.wait()
        return {"token": "fresh"}

    async def runner(_context: DetachedJobContext) -> None:
        nonlocal starts
        starts += 1
        await release_runner.wait()

    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(lambda _method, _params: asyncio.sleep(0))
    dispatcher.register_job_credential_resolver(resolve_credentials)
    await register(dispatcher, runner)

    first = asyncio.create_task(
        dispatcher.handle_callback("callback/job/start", start_params())
    )
    await asyncio.wait_for(resolver_entered.wait(), timeout=0.2)
    duplicate = asyncio.create_task(
        dispatcher.handle_callback("callback/job/start", start_params())
    )
    await asyncio.sleep(0)
    release_resolver.set()
    first_result, duplicate_result = await asyncio.gather(first, duplicate)
    await asyncio.sleep(0)

    assert first_result == duplicate_result
    assert resolver_calls == 1
    assert starts == 1
    release_runner.set()
    await dispatcher.wait_for_job_tasks()


@pytest.mark.asyncio
async def test_reconcile_only_reports_exact_live_authority_and_never_starts_work() -> None:
    release = asyncio.Event()
    starts = 0
    rpc_calls: list[tuple[str, dict[str, Any]]] = []

    async def runner(_context: DetachedJobContext) -> None:
        nonlocal starts
        starts += 1
        await release.wait()

    async def rpc(method: str, params: dict[str, Any]) -> None:
        rpc_calls.append((method, params))

    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(rpc)
    dispatcher.register_job_credential_resolver(
        lambda _profile, _scopes: {},
    )
    await register(dispatcher, runner)
    await dispatcher.handle_callback("callback/job/start", start_params())
    await asyncio.sleep(0)

    result = await dispatcher.handle_callback(
        "callback/job/reconcile",
        {
            "attempts": [
                {
                    "authority": AUTHORITY_1,
                    "runner": {"name": "example.security_scan", "version": "1"},
                    "restart_class": "non_resumable",
                    "runner_handle": "callback:job-1:attempt:1",
                    "lease_expires_at_ms": 999,
                },
                {
                    "authority": {
                        "job_id": "job-missing",
                        "attempt_id": "attempt-missing",
                        "fence": 11,
                    },
                    "runner": {"name": "example.security_scan", "version": "1"},
                    "restart_class": "adoptable",
                    "runner_handle": "external:missing",
                    "lease_expires_at_ms": 999,
                },
            ]
        },
    )
    assert result == {"live_attempts": [AUTHORITY_1]}
    assert starts == 1
    heartbeat_method, heartbeat_params = rpc_calls[-1]
    assert heartbeat_method == "meta/jobs/heartbeat"
    assert heartbeat_params["authority"] == AUTHORITY_1
    assert heartbeat_params["lease_expires_at_ms"] > heartbeat_params["heartbeat_at_ms"]
    release.set()
    await dispatcher.wait_for_job_tasks()


@pytest.mark.asyncio
async def test_external_adoption_and_cancel_are_runner_owned_but_authority_exact() -> None:
    class AdoptableRunner:
        def __init__(self) -> None:
            self.cancelled: list[dict[str, Any]] = []

        async def run(self, _context: DetachedJobContext) -> None:
            raise AssertionError("reconcile must not start a fresh run")

        async def reconcile(self, attempt: dict[str, Any]) -> bool:
            return attempt["runner_handle"] == "external:still-live"

        async def cancel(self, authority: dict[str, Any]) -> None:
            self.cancelled.append(authority)

    runner = AdoptableRunner()
    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(lambda _method, _params: asyncio.sleep(0))
    await register(dispatcher, runner)

    offered = {
        "authority": AUTHORITY_1,
        "runner": {"name": "example.security_scan", "version": "1"},
        "restart_class": "adoptable",
        "runner_handle": "external:still-live",
        "lease_expires_at_ms": 999,
    }
    reconciled = await dispatcher.handle_callback(
        "callback/job/reconcile",
        {
            "attempts": [
                offered,
                {
                    "authority": {
                        "job_id": "job-replay",
                        "attempt_id": "attempt-replay",
                        "fence": 1,
                    },
                    "runner": {
                        "name": "example.security_scan",
                        "version": "1",
                    },
                    "restart_class": "replayable",
                    "runner_handle": "external:still-live",
                    "lease_expires_at_ms": 999,
                },
            ]
        },
    )
    assert reconciled == {"live_attempts": [AUTHORITY_1]}

    stale_cancel = await dispatcher.handle_callback(
        "callback/job/cancel",
        {"authority": AUTHORITY_2},
    )
    assert stale_cancel == {"accepted": False}

    exact_cancel = await dispatcher.handle_callback(
        "callback/job/cancel",
        {"authority": AUTHORITY_1},
    )
    assert exact_cancel == {"accepted": True}
    assert runner.cancelled == [AUTHORITY_1]


@pytest.mark.asyncio
@pytest.mark.parametrize("first_callback", ["start", "reconcile"])
async def test_reconcile_keeps_one_runner_across_registration_changes(
    first_callback: str,
) -> None:
    entered = asyncio.Event()
    release = asyncio.Event()
    calls: list[str] = []

    async def resolve(_profile: str | None, _scopes: tuple[str, ...]) -> dict[str, str]:
        entered.set()
        await release.wait()
        return {}

    class Runner:
        def __init__(self, name: str) -> None:
            self.name = name

        async def run(self, _context: DetachedJobContext) -> None:
            calls.append(f"ran {self.name}")
            await asyncio.Event().wait()

        async def reconcile(self, _attempt: dict[str, Any]) -> bool:
            calls.append(f"adopt {self.name}")
            entered.set()
            await release.wait()
            return True

        async def cancel(self, _authority: dict[str, Any]) -> None:
            calls.append(f"cancel {self.name}")

    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(lambda _method, _params: asyncio.sleep(0))
    dispatcher.register_job_credential_resolver(resolve)
    await register(dispatcher, Runner("original"))
    offered = {**start_params(), "restart_class": "adoptable"}

    async def reconcile(**changes: Any) -> Any:
        return await dispatcher.handle_callback(
            "callback/job/reconcile", {"attempts": [{**offered, **changes}]}
        )

    first = asyncio.create_task(
        dispatcher.handle_callback("callback/job/start", offered)
        if first_callback == "start"
        else reconcile()
    )
    await asyncio.wait_for(entered.wait(), timeout=1)
    await register(dispatcher, Runner("replacement"), scope_id="build-2")
    duplicate = asyncio.create_task(reconcile())
    await asyncio.sleep(0)  # Queue the duplicate while the first hook is suspended.
    release.set()
    result, renewed = await asyncio.gather(first, duplicate)
    assert renewed == {"live_attempts": [AUTHORITY_1]}
    if first_callback == "start":
        assert result["accepted"]
    else:
        assert result == renewed
    assert await reconcile(runner_handle="different") == {"live_attempts": []}
    assert await dispatcher.handle_callback(
        "callback/job/cancel", {"authority": AUTHORITY_1}
    ) == {"accepted": True}
    await asyncio.wait_for(dispatcher.wait_for_job_tasks(), timeout=1)
    expected = "ran original" if first_callback == "start" else "adopt original"
    assert calls == [expected, "cancel original"]


@pytest.mark.asyncio
@pytest.mark.parametrize("renewal_fails", [False, True])
async def test_cancel_during_adoption_heartbeat_preserves_delivery(renewal_fails: bool) -> None:
    entered = asyncio.Event()
    release = asyncio.Event()
    calls: list[str] = []

    async def rpc(method: str, _params: dict[str, Any]) -> None:
        assert method == "meta/jobs/heartbeat"
        entered.set()
        await release.wait()
        if renewal_fails:
            raise RuntimeError("heartbeat failed")

    class Runner:
        async def run(self, _context: DetachedJobContext) -> None:
            calls.append("ran")

        async def reconcile(self, _attempt: dict[str, Any]) -> bool:
            calls.append("adopt")
            return True

        async def cancel(self, _authority: dict[str, Any]) -> None:
            calls.append("cancel")

    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(rpc)
    await register(dispatcher, Runner())
    offered = {**start_params(), "restart_class": "adoptable"}
    reconcile = asyncio.create_task(
        dispatcher.handle_callback("callback/job/reconcile", {"attempts": [offered]})
    )
    await asyncio.wait_for(entered.wait(), timeout=1)
    request = {"authority": AUTHORITY_1}
    assert await dispatcher.handle_callback("callback/job/cancel", request) == {"accepted": True}
    release.set()
    assert await reconcile == {"live_attempts": []}
    assert await dispatcher.handle_callback("callback/job/cancel", request) == {"accepted": True}
    assert calls == ["adopt", "cancel"]


@pytest.mark.asyncio
async def test_reentrant_cancel_accepts_request_but_hook_failure_remains_retryable() -> None:
    dispatcher = CallbackDispatcher()
    request = {"authority": AUTHORITY_1}
    reports: list[str] = []
    deliveries = 0

    async def rpc(method: str, _params: dict[str, Any]) -> None:
        reports.append(method)

    async def cancel() -> Any:
        return await dispatcher.handle_callback("callback/job/cancel", request)

    class Runner:
        async def run(self, _context: DetachedJobContext) -> None:
            raise AssertionError("reconcile must not start work")

        async def reconcile(self, _attempt: dict[str, Any]) -> bool:
            return True

        async def cancel(self, authority: dict[str, Any]) -> None:
            nonlocal deliveries
            assert authority == AUTHORITY_1
            deliveries += 1
            if deliveries == 1:
                assert await cancel() == {"accepted": True}
                # A gateway round trip dispatches a separate callback with
                # none of the hook's local task context.
                nested = Context().run(asyncio.create_task, cancel())
                assert await nested == {"accepted": True}
                raise RuntimeError("hook failed after nested cancellation")

    dispatcher.register_job_rpc(rpc)
    await register(dispatcher, Runner())
    offered = {**start_params(), "restart_class": "adoptable"}
    await dispatcher.handle_callback("callback/job/reconcile", {"attempts": [offered]})
    with pytest.raises(RuntimeError, match="hook failed after nested cancellation"):
        await asyncio.wait_for(cancel(), timeout=1)
    assert deliveries == 1
    assert await cancel() == {"accepted": True}
    assert await cancel() == {"accepted": True}
    assert deliveries == 2
    assert reports == ["meta/jobs/heartbeat"]


@pytest.mark.asyncio
@pytest.mark.parametrize("retry_renewal", [False, True])
async def test_failed_first_renewal_keeps_runner_for_cancel_and_retry(
    retry_renewal: bool,
) -> None:
    calls: list[str] = []
    heartbeats = 0

    async def rpc(method: str, params: dict[str, Any]) -> None:
        nonlocal heartbeats
        assert method == "meta/jobs/heartbeat"
        assert params["authority"] == AUTHORITY_1
        heartbeats += 1
        if heartbeats == 1:
            raise RuntimeError("renewal failed")

    class Runner:
        def __init__(self, name: str) -> None:
            self.name = name

        async def run(self, _context: DetachedJobContext) -> None:
            calls.append(f"run {self.name}")

        async def reconcile(self, _attempt: dict[str, Any]) -> bool:
            calls.append(f"adopt {self.name}")
            return True

        async def cancel(self, _authority: dict[str, Any]) -> None:
            calls.append(f"cancel {self.name}")

    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(rpc)
    await register(dispatcher, Runner("original"))
    offered = {**start_params(), "restart_class": "adoptable"}
    offer = {"attempts": [offered]}
    assert await dispatcher.handle_callback("callback/job/reconcile", offer) == {
        "live_attempts": []
    }
    await register(dispatcher, Runner("replacement"), scope_id="build-2")
    assert not (await dispatcher.handle_callback("callback/job/start", offered))["accepted"]
    if retry_renewal:
        assert await dispatcher.handle_callback("callback/job/reconcile", offer) == {
            "live_attempts": [AUTHORITY_1]
        }
        assert (await dispatcher.handle_callback("callback/job/start", offered))["accepted"]
    assert await dispatcher.handle_callback(
        "callback/job/cancel", {"authority": AUTHORITY_1}
    ) == {"accepted": True}
    assert heartbeats == (2 if retry_renewal else 1)
    assert calls == ["adopt original", "cancel original"]


@pytest.mark.asyncio
async def test_repeated_cancel_stays_with_its_runner_and_only_success_suppresses_retry() -> None:
    calls: list[dict[str, Any]] = []

    class Runner:
        async def run(self, _context: DetachedJobContext) -> None:
            raise AssertionError("reconciliation must not start work")

        async def reconcile(self, _attempt: dict[str, Any]) -> bool:
            return True

        async def cancel(self, authority: dict[str, Any]) -> None:
            calls.append(authority)
            await asyncio.sleep(0)
            if len(calls) == 1:
                raise RuntimeError("temporary refusal")

    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(lambda _method, _params: asyncio.sleep(0))
    await register(dispatcher, Runner())
    offered = {
        **start_params(),
        "restart_class": "adoptable",
        "lease_expires_at_ms": 999,
    }
    await dispatcher.handle_callback("callback/job/reconcile", {"attempts": [offered]})

    # A later build reuses the runner key. The original attempt keeps its hook.
    async def replacement(_context: DetachedJobContext) -> None:
        raise AssertionError("replacement must not run")

    await register(dispatcher, replacement, scope_id="build-2")

    async def cancel() -> Any:
        return await dispatcher.handle_callback(
            "callback/job/cancel", {"authority": AUTHORITY_1}
        )

    with pytest.raises(RuntimeError, match="temporary refusal"):
        await cancel()
    assert await asyncio.gather(cancel(), cancel()) == [{"accepted": True}] * 2
    assert await cancel() == {"accepted": True}
    assert calls == [AUTHORITY_1, AUTHORITY_1]


@pytest.mark.asyncio
async def test_credentials_are_re_resolved_per_attempt_and_profile_conflicts_fail() -> None:
    resolved: list[str] = []
    attempt_done = asyncio.Event()

    async def resolver(
        profile_name: str | None,
        _scopes: tuple[str, ...],
    ) -> dict[str, str]:
        token = f"{profile_name}-{len(resolved) + 1}"
        resolved.append(token)
        return {"token": token}

    async def runner(_context: DetachedJobContext) -> None:
        attempt_done.set()

    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(lambda _method, _params: asyncio.sleep(0))
    dispatcher.register_job_credential_resolver(resolver)
    await register(dispatcher, runner)
    await dispatcher.handle_callback("callback/job/start", start_params())
    await asyncio.wait_for(attempt_done.wait(), timeout=0.2)
    await dispatcher.wait_for_job_tasks()

    attempt_done.clear()
    await dispatcher.handle_callback(
        "callback/job/start",
        start_params(AUTHORITY_2, runner_handle="callback:job-1:attempt:2"),
    )
    await asyncio.wait_for(attempt_done.wait(), timeout=0.2)
    await dispatcher.wait_for_job_tasks()
    assert resolved == ["network-1", "network-2"]

    with pytest.raises(ValueError, match="already bound to profile 'network'"):
        await register(
            dispatcher,
            runner,
            profile_name="security",
            scope_id="build-2",
        )


@pytest.mark.asyncio
async def test_scoped_credential_resolution_failure_rejects_start_cleanly() -> None:
    dispatcher = CallbackDispatcher()
    dispatcher.register_job_rpc(lambda _method, _params: asyncio.sleep(0))
    await register(dispatcher, lambda _context: None)

    assert await dispatcher.handle_callback(
        "callback/job/start",
        start_params(),
    ) == {
        "accepted": False,
        "runner_handle": "callback:job-1:attempt:1",
    }
