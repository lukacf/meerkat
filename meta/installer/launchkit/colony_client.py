"""Forge's private transport to the native colony planner and running host."""
from __future__ import annotations

import asyncio
from collections.abc import Awaitable, Callable
from concurrent.futures import Future
from contextlib import ExitStack, contextmanager, suppress
import hashlib
import json
import os
from pathlib import Path
import re
import selectors
import subprocess
from threading import Event, Thread
import time
from uuid import UUID

from .blueprint import MODEL
from .colony_providers import ColonyProviders
from .local_team import SelectedTeam, retained_file
from .meta_host_startup import ExactFile, _joined_filesystem, _json
from .schema import check_model_provider


REQUEST_LIMIT = 1 << 20
RESPONSE_LIMIT = 4 << 20
CATALOG_LIMIT = 64 << 10
CATALOG_TIMEOUT = 5
COMMAND_TIMEOUT = 315
# Include an active command (300 s), scheduler drain (900 s), Meta shutdown
# (377 s), and the native connection and acknowledgement deadlines.
CONTROL_TIMEOUT = {"status": 15, "stop": 28 * 60}
_WINDOWS = os.name == "nt"
_RECEIPT_TIMEOUT = 10


class ColonyError(RuntimeError):
    """A safe message for the local operator. Never include subprocess diagnostics."""


@contextmanager
def _transport(message="Could not confirm the local colony response. Check its status before retrying."):
    try:
        yield
    except (OSError, ValueError, TypeError, RecursionError, subprocess.SubprocessError):
        raise ColonyError(message) from None


def _uuid(value: str):
    if not isinstance(value, str) or str(UUID(value)) != value:
        raise ValueError


def _request(value: dict) -> bytes:
    data = json.dumps(value, separators=(",", ":"), ensure_ascii=False, allow_nan=False).encode() + b"\n"
    if len(data) > REQUEST_LIMIT:
        raise ValueError
    return data


async def _response(process: asyncio.subprocess.Process) -> dict:
    line = await process.stdout.readline()
    if not line.endswith(b"\n") or len(line) > RESPONSE_LIMIT + 1:
        raise ValueError
    result = _json(line.decode())
    if not isinstance(result, dict):
        raise ValueError
    return result


async def _plan_response(process: asyncio.subprocess.Process, fields: set[str]) -> dict:
    reply = await _response(process)
    # Only this exact native envelope contains an operator-safe explanation.
    if set(reply) == {"error"} and isinstance(reply["error"], str) and reply["error"]:
        raise ColonyError(reply["error"])
    if set(reply) != fields or not all(isinstance(item, dict) for item in reply.values()):
        raise ValueError
    return reply


async def _finish(process: asyncio.subprocess.Process):
    if await process.stdout.read(1) or await process.wait():
        raise ValueError


async def _close(process: asyncio.subprocess.Process):
    if process.stdin is not None:
        process.stdin.close()
        with suppress(TimeoutError):
            await asyncio.wait_for(process.wait(), 2)
            return
    # A read-only command has no input pipe to close on cancellation.
    with suppress(ProcessLookupError):
        process.kill()
    # An oversized response can pause the stdout transport and its exit notification.
    with suppress(TimeoutError):
        async with asyncio.timeout(2):
            while await process.stdout.read(65536):
                pass
            await process.wait()


class LaunchExit(Event):
    """Exit evidence from one detached child. Never expose its output to Forge."""
    returncode: int | None = None

    def detail(self) -> str:
        # Only pre-runtime rejections have a specific meaning (browser::LaunchFailure).
        return {
            41: "The host rejected the launch receipt. Review this team again before deploying.",
            42: "The host could not reopen this team or its model settings. Check the saved team and model access.",
            43: "The host could not reopen the reviewed service setup. Review the team and its saved sources again.",
            44: "The team or host inputs changed after review. Review the current team and services before deploying.",
        }.get(self.returncode, "The host exited before Forge confirmed startup. Check status before retrying.")


def _detach_windows(args, env, receipt: bytes) -> LaunchExit:
    # Windows selectors only handle sockets. Give one worker exclusive use
    # of the unbuffered pipe. Closing the child's read end by killing it on
    # timeout releases a blocked write without a concurrent close or flush.
    delivered = Future()
    exited = LaunchExit()

    def send_and_reap():
        try:
            with host.stdin as pipe:
                pending = memoryview(receipt)
                while pending:
                    count = pipe.write(pending)
                    if not count:
                        raise BrokenPipeError
                    pending = pending[count:]
        except BaseException as error:
            delivered.set_exception(error)
            return
        delivered.set_result(None)
        exited.returncode = host.wait()
        exited.set()

    worker = Thread(target=send_and_reap, daemon=True)
    host = subprocess.Popen(
        args, env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL, bufsize=0,
        creationflags=subprocess.DETACHED_PROCESS | subprocess.CREATE_NEW_PROCESS_GROUP,
    )
    try:
        worker.start()
        delivered.result(timeout=_RECEIPT_TIMEOUT)
        return exited
    except BaseException:
        try:
            host.kill()
            host.wait(timeout=2)
        finally:
            if worker.ident is None:
                host.stdin.close()
            else:
                worker.join(timeout=2)
        raise


def _detach(args, env, receipt: bytes) -> LaunchExit:
    if _WINDOWS:
        return _detach_windows(args, env, receipt)
    # An asyncio subprocess transport can kill its live child at loop shutdown.
    # A daemon waiter reaps the host if it exits while Forge is still running.
    host = subprocess.Popen(args, env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL, start_new_session=True)
    exited = LaunchExit()

    def reap():
        exited.returncode = host.wait()
        exited.set()

    try:
        with host.stdin, selectors.DefaultSelector() as selector:
            os.set_blocking(host.stdin.fileno(), False)
            selector.register(host.stdin, selectors.EVENT_WRITE)
            deadline = time.monotonic() + _RECEIPT_TIMEOUT
            pending = memoryview(receipt)
            while pending:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not selector.select(remaining):
                    raise TimeoutError
                pending = pending[os.write(host.stdin.fileno(), pending):]
        Thread(target=reap, daemon=True).start()
        return exited
    except BaseException:
        host.kill()
        host.wait(timeout=2)
        raise


class ColonyClient:
    def __init__(self, root: Path, operator: Path | ExactFile, config: Path | None, *,
                 colony_env: dict[str, str]):
        self._root = root.absolute()
        self._operator = operator
        self._config = config
        self._env = dict(colony_env)
        self._catalog_env = {"RKAT_WORKER_THREADS": "2"}
        self._command_options = {}
        if _WINDOWS:
            # Windows environment names are case insensitive. Capture the
            # system directory once, without forwarding host inputs to models.
            self._env = {key.upper(): value for key, value in self._env.items()}
            system_root = self._env.get("SYSTEMROOT") or os.environ.get("SYSTEMROOT")
            if not system_root:
                raise ValueError("Windows needs a system directory to launch the colony host.")
            self._catalog_env["SYSTEMROOT"] = self._env["SYSTEMROOT"] = system_root
            self._env.setdefault("HOME", self._env.get("USERPROFILE", ""))
            self._command_options = {"creationflags": subprocess.CREATE_NO_WINDOW}
        # Every browser status/stop request starts a short-lived native process.
        # Keep the previous two-worker footprint even on large hosts, leaving
        # stack sizing and validation of explicit settings to Core.
        if "TOKIO_WORKER_THREADS" not in self._env:
            self._env.setdefault("RKAT_WORKER_THREADS", "2")

    def _destination(self, digest: str) -> list:
        home = Path(self._env.get("HOME", ""))
        if not home.is_absolute() or not re.fullmatch("[0-9a-f]{64}", digest):
            raise ValueError
        if _WINDOWS:
            from .windows_launcher_storage import _require_local_drive
            _require_local_drive(home)
            if ".." in home.parts:
                raise ValueError
        state = home / ".local/state/meerkat/portable-teams" / digest
        return ["--state-dir", state, "--approved-sha256", digest]

    async def _executable(self, pins: ExitStack) -> Path:
        if not isinstance(self._operator, ExactFile):
            return self._operator
        if not _WINDOWS:
            await asyncio.to_thread(self._operator.verify, executable=True)
            return self._operator.path
        # Hash off the event loop. Even on cancellation the worker must finish
        # registering the handles before the caller's stack can release them.
        path, cancelled = await _joined_filesystem(
            pins.enter_context, self._operator.pinned_executable())
        if cancelled:
            raise asyncio.CancelledError
        return path

    async def _pipe(self, executable: Path, action: str, args: list, env: dict[str, str]):
        return await asyncio.create_subprocess_exec(
            executable, action, *args, env=env, stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL, limit=RESPONSE_LIMIT,
            **self._command_options)

    async def guide_models(self) -> dict[str, list[str]]:
        """Read Core's ordered model IDs before selecting a team or credentials."""
        with _transport("Could not load Guide models. Check the installed colony version."):
            async with asyncio.timeout(CATALOG_TIMEOUT):
                with ExitStack() as pins:
                    process = await asyncio.create_subprocess_exec(
                        await self._executable(pins), "browser-models", env=self._catalog_env,
                        stdin=asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.PIPE,
                        stderr=asyncio.subprocess.DEVNULL, limit=CATALOG_LIMIT, **self._command_options)
                try:
                    catalog = await _response(process)
                    await _finish(process)
                except BaseException:
                    await _close(process)
                    raise
            if set(catalog) != {"anthropic", "openai", "gemini"}:
                raise ValueError
            for provider, models in catalog.items():
                if not isinstance(models, list) or not models:
                    raise ValueError
                for model in models:
                    if not isinstance(model, str) or len(model) > 100 or not re.fullmatch(MODEL, model):
                        raise ValueError
                    check_model_provider(provider, model)
                if len(set(models)) != len(models):
                    raise ValueError
            return catalog

    def _selection(self, team: SelectedTeam) -> tuple[dict, dict[str, str]]:
        if self._config is not None:
            return {"host_configured": True, "providers": []}, self._env
        return ColonyProviders(self._root, team, self._env).selection()

    async def _launch_inputs(self, pins: ExitStack, team: SelectedTeam) -> tuple[Path, dict[str, str]]:
        executable = await self._executable(pins)
        if _WINDOWS and isinstance(self._operator, ExactFile):
            # A cancelled selection must also finish before releasing the pin.
            (_, env), cancelled = await _joined_filesystem(self._selection, team)
            if cancelled:
                raise asyncio.CancelledError
        else:
            _, env = await asyncio.to_thread(self._selection, team)
        return executable, env

    async def providers(self, team: SelectedTeam) -> dict:
        with _transport():
            status, _ = await asyncio.to_thread(self._selection, team)
            return status

    async def _change(self, team: SelectedTeam, provider: str, **change) -> dict:
        if self._config is not None:
            raise ColonyError("The launcher supplied model settings for this host.")
        with _transport():
            settings = ColonyProviders(self._root, team, self._env)
            # Join the write even on cancellation, before the API releases its startup lock.
            result, cancelled = await _joined_filesystem(settings.change, provider, **change)
            if cancelled:
                raise asyncio.CancelledError
            return result

    async def save_provider(self, team: SelectedTeam, provider: str, api_key: str) -> dict:
        return await self._change(team, provider, api_key=api_key)

    async def remove_provider(self, team: SelectedTeam, provider: str) -> dict:
        return await self._change(team, provider, remove=True)

    async def plan(self, team: SelectedTeam) -> ColonyPlan:
        with _transport():
            destination = self._destination(team.digest)
            if hashlib.sha256(team.content).hexdigest() != team.digest:
                raise ValueError
            path = await asyncio.to_thread(retained_file, self._root, team)
            args = ["--team", path, "--project", team.project, *destination]
            if self._config is not None:
                args.extend(["--meerkat-config", self._config])
            with ExitStack() as pins:
                # Hold the Windows program while reading destination settings.
                # Unix verifies immediately before spawning, as before.
                if _WINDOWS:
                    executable, env = await self._launch_inputs(pins, team)
                else:
                    _, env = await asyncio.to_thread(self._selection, team)
                    executable = await self._executable(pins)
                process = await self._pipe(executable, "browser-plan", args, env)
            try:
                async with asyncio.timeout(COMMAND_TIMEOUT):
                    response = await _plan_response(process, {"services"})
                    return ColonyPlan(self, process, args, response["services"], team, env)
            except BaseException:
                await _close(process)
                raise

    async def control(self, digest: str, command: dict, instance: str | None = None) -> dict:
        with _transport():
            request = {"command": command}
            if not isinstance(command, dict) or not isinstance(command.get("action"), str):
                raise ValueError
            if instance is not None:
                _uuid(instance)
                request["instance"] = instance
            elif command != {"action": "status"}:
                raise ValueError
            data = _request(request)
            args = self._destination(digest)
            with ExitStack() as pins:
                process = await self._pipe(await self._executable(pins), "browser-control", args, self._env)
            try:
                async with asyncio.timeout(CONTROL_TIMEOUT.get(command["action"], COMMAND_TIMEOUT)):
                    process.stdin.write(data)
                    await process.stdin.drain()
                    process.stdin.close()
                    response = await _response(process)
                    await _finish(process)
                    return response
            finally:
                await _close(process)


class ColonyPlan:
    """Serialize each request with its reply. A broken exchange retires this planner."""

    def __init__(self, client, process, args, services, team, env):
        self._client = client
        self._team = team
        self._env = env
        self._process = process
        self._args = args
        self._lock = asyncio.Lock()
        self.services = services

    @property
    def closed(self) -> bool:
        return self._process.returncode is not None or self._process.stdin.is_closing()

    async def close(self):
        await _close(self._process)

    async def _exchange(self, request: dict, fields: set[str]) -> dict:
        if self.closed:
            raise ColonyError("Review this team again to restart setup.")
        data = _request(request)
        try:
            async with asyncio.timeout(COMMAND_TIMEOUT):
                self._process.stdin.write(data)
                await self._process.stdin.drain()
                reply = await _plan_response(self._process, fields)
                if "receipt" in reply:
                    self._process.stdin.close()
                    await _finish(self._process)
                return reply
        except ColonyError:
            raise
        except BaseException:
            await self.close()
            raise

    async def setup(self, command: dict) -> dict:
        async with self._lock:
            with _transport():
                if not isinstance(command, dict):
                    raise ValueError
                reply = await self._exchange({"action": "setup", "command": command}, {"services", "result"})
                self.services = reply["services"]
                return reply

    async def deploy(self, launch: str, *, before_launch: Callable[[], Awaitable[None]] | None = None) -> LaunchExit:
        """Return an exit signal. Only a status reply identifying this launch confirms startup."""
        async with self._lock:
            with ExitStack() as pins:
                with _transport():
                    _uuid(launch)
                    reply = await self._exchange({"action": "deploy", "launch": launch}, {"receipt"})
                    receipt = _request(reply["receipt"])
                    # Pin the exact reviewed environment through the handoff. A second
                    # Forge may have changed its private settings during setup.
                    executable, current = await self._client._launch_inputs(pins, self._team)
                    if current != self._env:
                        raise ColonyError("Destination model settings changed. Review this team again.")
                    args = [executable, "browser-host", *self._args]
                if before_launch is not None:
                    await before_launch()
                with _transport():
                    exited, cancelled = await _joined_filesystem(_detach, args, self._env, receipt)
                    if cancelled:
                        raise asyncio.CancelledError
                    return exited
