"""Real loopback HTTP and private child fixtures, not native deployment proof."""
import asyncio
from copy import deepcopy
import json
import os
import sys
import time
from types import SimpleNamespace

import pytest

from launchkit.deployment import materialize, read_receipt, update_receipt
from launchkit.deployment_worker import Supervisor
from test_deployment import Guide, Implementation, Service, submit


TOKEN = "private-health-fixture-token"
# A Console check that passes ends when the Console answers well, so a wide
# window costs a row nothing: it only has to outlast a slow host. A row whose
# outcome is the end of that window brings the end about itself.
CONSOLE_START_WINDOW = 30


class ConsoleFixture:
    def __init__(self, responses, *, blocked=False, delay=0):
        self.responses = responses
        self.blocked = blocked
        # Seconds between a request's arrival and its answer: a slow host.
        self.delay = delay
        self.requests = []
        self.admitted = asyncio.Event()
        self.release = asyncio.Event()
        self.handlers = set()

    async def handle(self, reader, writer):
        task = asyncio.current_task()
        self.handlers.add(task)
        try:
            request = await reader.readuntil(b"\r\n\r\n")
            self.requests.append(request)
            self.admitted.set()
            if self.blocked:
                await self.release.wait()
            if self.delay:
                await asyncio.sleep(self.delay)
            response = self.responses[min(len(self.requests) - 1, len(self.responses) - 1)]
            status, payload = response
            if b"Authorization: Bearer " + TOKEN.encode() not in request:
                status, payload = 401, {"private": "untrusted token must not be logged"}
            body = json.dumps(payload).encode()
            writer.write((f"HTTP/1.1 {status} fixture\r\nContent-Type: application/json\r\n"
                          f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n").encode() + body)
            await writer.drain()
        except (asyncio.IncompleteReadError, ConnectionError):
            pass
        finally:
            writer.close()
            await writer.wait_closed()
            self.handlers.discard(task)

    async def close(self):
        self.release.set()
        for task in list(self.handlers):
            task.cancel()
        await asyncio.gather(*self.handlers, return_exceptions=True)


@pytest.fixture
async def fixture(tmp_path, monkeypatch):
    import launchkit.deployment_worker as module
    import launchkit.deployment as deployment
    # This fixture's HTTP listener stands in for an already-booted Console;
    # the separate dummy child does not bind it. Keep startup health assertions
    # independent of the real prelaunch bind observation.
    available = lambda port: {"scope": "local-console-port-observation", "port": port,
        "status": "available", "observed_at": "2026-10-03T08:00:00+00:00"}
    monkeypatch.setattr(module, "require_available_console_port", available)
    monkeypatch.setattr(deployment, "require_available_console_port", available)
    monkeypatch.setattr(module, "CONSOLE_START_TIMEOUT", CONSOLE_START_WINDOW)
    monkeypatch.setattr(module, "CONSOLE_START_RETRY_INTERVAL", 0.01)
    monkeypatch.setattr(module, "console_health_headers", lambda destination: {"Authorization": "Bearer " + TOKEN})
    consoles, servers, supervisors = [], [], []

    async def create(responses, *, blocked=False, child_release=False, readiness_extra=None, console_delay=0):
        console = ConsoleFixture(responses, blocked=blocked, delay=console_delay)
        server = await asyncio.start_server(console.handle, "127.0.0.1", 0)
        consoles.append(console)
        servers.append(server)
        port = server.sockets[0].getsockname()[1]
        guide = Guide()
        implementation = Implementation(guide)
        definition = deepcopy(implementation.definition)
        definition["port"] = implementation.definition["port"] = port
        service = Service(tmp_path / str(port) / "private", guide, implementation)
        destination = tmp_path / str(port) / "application"
        await submit(service, destination)
        directory = service._directory(guide.identity)
        materialize(directory)
        await service.shutdown()
        interpreter = destination / ".venv/bin/python"
        interpreter.parent.mkdir(parents=True)
        interpreter.symlink_to(sys.executable)
        settings = destination / ".env"
        settings.write_text(settings.read_text().replace("MOBKIT_PORT=18088", "MOBKIT_PORT=" + str(port)))
        bootstrap = {"complete": True, "ready": True, "counts": {"broken": 0}, "identities": {"lead:main": {}}}
        # With child_release the child lives until the row creates this file.
        release = destination / "release-child"
        (destination / "app.py").write_text(
            "import json,os,time\n"
            f"payload={{'pid':os.getpid(),'bootstrap':{bootstrap!r},'console_url':'http://127.0.0.1:{port}/console',"
            f"**{dict(readiness_extra or {})!r}}}\n"
            "fd=int(os.environ['MOBKIT_LAUNCH_READY_FD'])\n"
            "os.write(fd,(json.dumps(payload)+'\\n').encode())\nos.close(fd)\n"
            + (f"while not os.path.exists({str(release)!r}):\n time.sleep(.01)\n" if child_release
               else "time.sleep(60)\n"))
        supervisor = Supervisor(directory)
        supervisors.append(supervisor)
        return supervisor, definition, console

    yield create
    for supervisor in supervisors:
        supervisor.stop.set()
        if supervisor.child:
            await supervisor.terminate()
    for server in servers:
        server.close()
    for console in consoles:
        await console.close()
    for server in servers:
        await server.wait_closed()


def assert_unready(supervisor):
    receipt = read_receipt(supervisor.directory)
    assert receipt["status"] == "starting"
    assert receipt["health"] == "unknown" and receipt["console_url"] is None
    assert supervisor.child is None
    assert TOKEN not in json.dumps(receipt)
    return receipt


async def reported_pending(supervisor, task):
    """The receipt once the worker has recorded its child's pending admission.

    A wait on that record, not on a number of polls: the child may take as
    long to start as a slow host makes it.
    """
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if task.done():
            await task
        receipt = read_receipt(supervisor.directory)
        if receipt.get("health") == "pending":
            return receipt
        await asyncio.sleep(.01)
    pytest.fail("The owned child never reported pending admission")


@pytest.mark.parametrize("reported", [392_000, None], ids=["reported", "unreported"])
async def test_pending_admission_waits_for_later_native_ready_before_console_probe(fixture, monkeypatch, reported):
    from test_admission_health import pending_payload
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    pending = pending_payload()
    pending["console_url"] = f"http://127.0.0.1:{definition['port']}/console"
    ready = deepcopy(pending)
    ready.pop("admission")
    ready["bootstrap"]["identities"]["project:one"] = {"state": "active"}
    ready["bootstrap"].update(ready=True, counts={"broken": 0})
    if reported is not None:
        ready["gateway_shutdown_horizon_ms"] = reported
    supervisor.service_owned = True
    widened = []
    async def widen(horizon):
        widened.append((horizon, read_receipt(supervisor.directory)["admission_health"]))
    monkeypatch.setattr(supervisor, "widen_service_stop_budget", widen)
    release = supervisor.destination / "release-fixture"
    (supervisor.destination / "app.py").write_text(
        "import json,os,time\n"
        f"pending={pending!r}\nready={ready!r}\n"
        "fd=int(os.environ['MOBKIT_LAUNCH_READY_FD'])\n"
        "pending['pid']=ready['pid']=os.getpid()\n"
        "os.write(fd,(json.dumps(pending)+'\\n').encode())\n"
        f"while not os.path.exists({str(release)!r}):\n"
        " time.sleep(.25)\n os.write(fd,(json.dumps(pending)+'\\n').encode())\n"
        "os.write(fd,(json.dumps(ready)+'\\n').encode())\nos.close(fd)\ntime.sleep(60)\n")
    # The child has seconds to start and seconds between its reports, so a
    # slow host cannot use either window up. The pending phase below outlasts
    # both windows.
    monkeypatch.setattr(worker, "START_TIMEOUT", 3)
    monkeypatch.setattr(worker, "PENDING_HEALTH_WINDOW", 3)
    published = []
    def on_ready():
        published.append(True)
        supervisor.stop.set()
    task = asyncio.create_task(supervisor.start(definition, on_ready=on_ready))
    try:
        receipt = await reported_pending(supervisor, task)
        assert receipt["status"] == "starting" and receipt["bootstrap"] == pending["bootstrap"]
        assert receipt["admission_health"] == {"attempt_id": receipt["startup_attempt_id"], **pending["admission"]}
        assert receipt["console_url"] is None and console.requests == [] and published == []
        assert receipt["gateway_shutdown_horizon_ms"] is None
        assert widened == [(None, receipt["admission_health"])]
        # A known pending condition is not an absent startup handshake.
        await asyncio.sleep(3.25)
        assert not task.done() and console.requests == []
        release.touch()
        await asyncio.wait_for(task, 3)
        receipt = read_receipt(supervisor.directory)
        assert published == [True] and receipt["health"] == "ready"
        assert receipt["admission_health"] is None and len(console.requests) == 1
        assert receipt["gateway_shutdown_horizon_ms"] == supervisor.gateway_shutdown_horizon_ms == reported
        assert widened == [(None, {"attempt_id": receipt["startup_attempt_id"], **pending["admission"]}),
                           (reported, None)]
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


@pytest.mark.parametrize("linger", [0, 60], ids=["exiting", "live"])
async def test_pending_admission_preserves_later_child_refusal(fixture, linger):
    from test_admission_health import pending_payload
    supervisor, definition, console = await fixture([])
    pending = pending_payload()
    pending["console_url"] = f"http://127.0.0.1:{definition['port']}/console"
    refusal = "The original application source changed during native admission."
    release = supervisor.destination / "release-refusal"
    (supervisor.destination / "app.py").write_text(
        "import json,os,sys,time\n"
        f"payload={pending!r}\npayload['pid']=os.getpid()\n"
        "fd=int(os.environ['MOBKIT_LAUNCH_READY_FD'])\n"
        "os.write(fd,(json.dumps(payload)+'\\n').encode())\n"
        f"while not os.path.exists({str(release)!r}):\n time.sleep(.01)\n"
        f"os.write(fd,(json.dumps({{'refused':{refusal!r}}})+'\\n').encode())\n"
        f"time.sleep({linger!r})\nsys.exit(1)\n")
    published = []
    task = asyncio.create_task(supervisor.start(definition, on_ready=lambda: published.append(True)))
    try:
        await reported_pending(supervisor, task)
        release.touch()
        with pytest.raises(RuntimeError) as raised:
            await asyncio.wait_for(task, 3)
        assert str(raised.value) == "The application refused to start: " + refusal
        receipt = read_receipt(supervisor.directory)
        assert receipt["status"] == "starting" and receipt["health"] == "pending"
        assert receipt["console_url"] is None and supervisor.child is None
        assert console.requests == [] and published == []
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_exit_observed_before_refusal_pipe_delivery_preserves_the_refusal(fixture, monkeypatch):
    from test_admission_health import pending_payload
    supervisor, definition, console = await fixture([])
    pending = pending_payload()
    pending["console_url"] = f"http://127.0.0.1:{definition['port']}/console"
    refusal = "The retained source changed before admission could finish."
    refusal_line = (json.dumps({"refused": refusal}) + "\n").encode()
    release = supervisor.destination / "release-exit-refusal"
    (supervisor.destination / "app.py").write_text(
        "import json,os,sys,time\n"
        f"payload={pending!r}\npayload['pid']=os.getpid()\n"
        "fd=int(os.environ['MOBKIT_LAUNCH_READY_FD'])\n"
        "os.write(fd,(json.dumps(payload)+'\\n').encode())\n"
        f"while not os.path.exists({str(release)!r}):\n time.sleep(.01)\n"
        f"os.write(fd,{refusal_line!r})\nsys.exit(1)\n")
    exit_observed = asyncio.Event()
    delivered = []
    original_exit = supervisor.parent_exit
    original_readline = asyncio.StreamReader.readline

    async def observe_exit(process):
        result = await original_exit(process)
        exit_observed.set()
        return result

    async def delayed_refusal(reader):
        line = await original_readline(reader)
        if line == refusal_line:
            # Model the pipe reader lagging process-exit observation. The
            # ordinary per-frame branch cannot consume this refusal first.
            await exit_observed.wait()
            await asyncio.sleep(.02)
            delivered.append(True)
        return line

    monkeypatch.setattr(supervisor, "parent_exit", observe_exit)
    monkeypatch.setattr(asyncio.StreamReader, "readline", delayed_refusal)
    task = asyncio.create_task(supervisor.start(definition, on_ready=lambda: pytest.fail("Refusal is not ready")))
    try:
        await reported_pending(supervisor, task)
        release.touch()
        with pytest.raises(RuntimeError) as raised:
            await asyncio.wait_for(task, 3)
        assert str(raised.value) == "The application refused to start: " + refusal
        assert exit_observed.is_set() and delivered == [True]
        assert supervisor.child is None and console.requests == []
        assert read_receipt(supervisor.directory)["console_url"] is None
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_pending_child_must_keep_reporting_within_frame_deadline(fixture, monkeypatch):
    from test_admission_health import pending_payload
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([])
    pending = pending_payload()
    pending["console_url"] = f"http://127.0.0.1:{definition['port']}/console"
    (supervisor.destination / "app.py").write_text(
        "import json,os,time\n"
        f"payload={pending!r}\npayload['pid']=os.getpid()\n"
        "fd=int(os.environ['MOBKIT_LAUNCH_READY_FD'])\n"
        "os.write(fd,(json.dumps(payload)+'\\n').encode())\ntime.sleep(60)\n")
    monkeypatch.setattr(worker, "PENDING_HEALTH_WINDOW", .15, raising=False)
    task = asyncio.create_task(supervisor.start(definition))
    try:
        # The wait is as long as a slow host needs to start the child; the
        # worker's own deadline ends it 0.15 seconds after the one report.
        with pytest.raises(TimeoutError):
            await asyncio.wait_for(asyncio.shield(task), 30)
        assert task.done(), "The worker frame deadline must expire without test cancellation"
        assert supervisor.child is None and console.requests == []
    finally:
        supervisor.stop.set()
        await asyncio.wait_for(asyncio.gather(task, return_exceptions=True), 3)


async def test_pending_admission_can_be_stopped_without_publishing_ready(fixture):
    from test_admission_health import pending_payload
    supervisor, definition, console = await fixture([])
    pending = pending_payload()
    pending["console_url"] = f"http://127.0.0.1:{definition['port']}/console"
    (supervisor.destination / "app.py").write_text(
        "import json,os,time\n"
        f"payload={pending!r}\npayload['pid']=os.getpid()\n"
        "fd=int(os.environ['MOBKIT_LAUNCH_READY_FD'])\n"
        "os.write(fd,(json.dumps(payload)+'\\n').encode())\ntime.sleep(60)\n")
    task = asyncio.create_task(supervisor.start(definition, on_ready=lambda: pytest.fail("Pending is not ready")))
    try:
        await reported_pending(supervisor, task)
        supervisor.stop.set()
        with pytest.raises(asyncio.CancelledError):
            await asyncio.wait_for(task, 3)
        assert supervisor.child is None and console.requests == []
        assert read_receipt(supervisor.directory)["health"] == "pending"
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


@pytest.mark.parametrize("widening", ["widened", "refused", "reload-failed", "unchanged"])
async def test_pending_admission_stop_uses_the_first_frame_service_budget(fixture, monkeypatch, widening):
    from test_admission_health import pending_payload
    from launchkit import deployment_service, deployment_worker as worker
    from launchkit.deployment_deadlines import shutdown_budget
    supervisor, definition, console = await fixture([])
    pending = pending_payload()
    pending["console_url"] = f"http://127.0.0.1:{definition['port']}/console"
    update_receipt(supervisor.directory, service={"manager": "systemd-user", "stop_timeout_seconds": 45})
    supervisor.own_service()
    (supervisor.destination / "app.py").write_text(
        "import json,os,time\n"
        f"payload={pending!r}\npayload['pid']=os.getpid()\n"
        "fd=int(os.environ['MOBKIT_LAUNCH_READY_FD'])\n"
        "while True:\n os.write(fd,(json.dumps(payload)+'\\n').encode())\n time.sleep(.02)\n")
    attempts, windows = [], []
    def widen(directory, horizon_ms):
        assert directory == supervisor.directory
        attempts.append(horizon_ms)
        if widening == "refused":
            raise deployment_service.DraftConflict("The owned unit changed.")
        return None if widening == "unchanged" else ["/usr/bin/systemctl", "--user", "daemon-reload"]

    class Manager:
        async def command(self, arguments, **kwargs):
            if widening == "reload-failed":
                raise RuntimeError("The unit reload failed.")
            return 0, ""

    actual_wait = asyncio.wait_for
    async def observe(awaitable, timeout):
        if getattr(getattr(awaitable, "cr_code", None), "co_name", None) == "parent_exit":
            windows.append(timeout)
        return await actual_wait(awaitable, timeout)

    monkeypatch.setattr(deployment_service, "widen_service_stop_budget", widen)
    monkeypatch.setattr(deployment_service, "UserServiceManager", Manager)
    monkeypatch.setattr(worker.asyncio, "wait_for", observe)
    task = asyncio.create_task(supervisor.start(definition, on_ready=lambda: pytest.fail("Pending is not ready")))
    try:
        await reported_pending(supervisor, task)
        # Repeated pending frames must not repeatedly reload the service.
        await asyncio.sleep(.1)
        supervisor.stop.set()
        with pytest.raises(asyncio.CancelledError):
            await actual_wait(task, 3)
        expected = shutdown_budget()["application"] if widening == "widened" else 15
        assert windows and set(windows) == {expected}
        assert attempts == [None]
        assert supervisor.child is None and console.requests == []
        receipt = read_receipt(supervisor.directory)
        assert receipt["health"] == "pending" and receipt["console_url"] is None
        assert receipt["gateway_shutdown_horizon_ms"] is None
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_delayed_authenticated_console_and_complete_identities_gate_ready(fixture):
    supervisor, definition, console = await fixture([
        (503, {"private": "response content must never be persisted"}),
        (200, {"identities": []}),
        (200, {"identities": [{"identity": "lead:main"}]}),
    ])
    published = []

    def ready():
        receipt = read_receipt(supervisor.directory)
        assert len(console.requests) == 3 and receipt["health"] == "unknown"
        assert receipt["status"] == "starting" and receipt["console_url"] is None
        published.append(True)
        supervisor.stop.set()

    await asyncio.wait_for(supervisor.start(definition, on_ready=ready), 3)
    receipt = read_receipt(supervisor.directory)
    assert published == [True]
    assert receipt["startup_console_health"]["status"] == "pass"
    assert receipt["startup_console_health"]["attempts"] == 3
    assert receipt["startup_console_health"]["attempt_id"] == receipt["startup_attempt_id"]
    assert receipt["health"] == "ready"
    assert all(request.startswith(b"GET /console/identities ") for request in console.requests)
    assert TOKEN not in json.dumps(receipt) and "response content" not in json.dumps(receipt)
    assert supervisor.child is None


async def test_a_console_that_answers_late_still_gates_ready(fixture):
    # A loaded host answers correctly, only late: here 0.3 seconds after the
    # probe arrives. The start is healthy and waits for that answer.
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})],
        console_delay=0.3)
    published = []

    def ready():
        published.append(True)
        supervisor.stop.set()

    await asyncio.wait_for(supervisor.start(definition, on_ready=ready), 5)
    receipt = read_receipt(supervisor.directory)
    assert published == [True] and receipt["health"] == "ready"
    assert receipt["startup_console_health"]["status"] == "pass"
    assert receipt["startup_console_health"]["attempts"] == 1 and len(console.requests) == 1
    assert supervisor.child is None


def launchd_unit(supervisor, *, pid):
    import uuid
    receipt = read_receipt(supervisor.directory)
    service = {"manager": "launchd", "domain": "gui/501", "label": "ai.mobkit.launch." + receipt["deployment_id"],
        "unit_path": "/Users/fixture/Library/LaunchAgents/ai.mobkit.launch.plist",
        "interpreter": "/Users/fixture/Documents/MetaForge/.venv/bin/python",
        "receipt_directory": str(supervisor.directory), "stop_timeout_seconds": 45}
    instance = str(uuid.uuid4())
    update_receipt(supervisor.directory, service=service, service_supervisor_pid=pid,
                   service_instance_id=instance, service_cleanup_confirmed=False)
    supervisor.own_service()
    return service, instance, receipt["destination"]


async def test_a_launchd_unit_records_folder_evidence_when_it_reaches_ready(fixture, monkeypatch):
    # The registered instance itself records that it read its own folders.
    from launchkit import deployment_service
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    service, instance, destination = launchd_unit(supervisor, pid=os.getpid())
    monkeypatch.setattr(deployment_service, "widen_service_stop_budget", lambda directory, horizon_ms: None)
    await asyncio.wait_for(supervisor.start(definition, on_ready=supervisor.stop.set), 3)
    stored = read_receipt(supervisor.directory)
    assert stored["health"] == "ready"
    assert stored.get("service_folder_evidence") == {"instance_id": instance, "manager": "launchd", "domain": "gui/501",
        "label": service["label"], "unit_path": service["unit_path"], "interpreter": service["interpreter"],
        "receipt_directory": service["receipt_directory"], "destination": destination}


async def test_another_process_reaching_ready_records_no_folder_evidence(fixture, monkeypatch):
    from launchkit import deployment_service
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    launchd_unit(supervisor, pid=os.getpid() + 100000)
    monkeypatch.setattr(deployment_service, "widen_service_stop_budget", lambda directory, horizon_ms: None)
    await asyncio.wait_for(supervisor.start(definition, on_ready=supervisor.stop.set), 3)
    stored = read_receipt(supervisor.directory)
    assert stored["health"] == "ready" and stored.get("service_folder_evidence") is None


async def test_pre_bootstrap_eof_cannot_retain_previous_ready_health(fixture):
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    update_receipt(supervisor.directory, health="ready", health_checked_at="2026-09-30T23:00:00+00:00")
    (supervisor.destination / "app.py").write_text(
        "import os,time\n"
        "os.close(int(os.environ['MOBKIT_LAUNCH_READY_FD']))\n"
        "time.sleep(60)\n")
    published = []
    with pytest.raises(RuntimeError, match="closed its startup verification channel"):
        await asyncio.wait_for(supervisor.start(definition, on_ready=lambda: published.append(True)), 3)
    receipt = assert_unready(supervisor)
    assert receipt["health_checked_at"] is None
    assert receipt["startup_console_health"] is None
    assert not published and not console.requests


@pytest.mark.parametrize("status,payload,category", [
    (503, {"private": TOKEN}, "http_status"),
    (200, {"identities": [{"identity": "foreign:main"}]}, "missing_identities"),
    (200, {"identities": [{}]}, "invalid_response"),
])
async def test_never_ready_is_bounded_and_reports_only_safe_diagnostic(fixture, monkeypatch, status, payload, category):
    supervisor, definition, console = await fixture([(status, payload)])
    import launchkit.deployment_worker as module
    loop = asyncio.get_running_loop()

    class ProbeClock:
        # The row decides when the window ends. Once the Console has been
        # asked twice, the worker's startup deadline clock is past the window,
        # however long the host took over the two probes. asyncio's own timers
        # keep their real clock.
        def time(self):
            return loop.time() + (2 * CONSOLE_START_WINDOW if len(console.requests) >= 2 else 0)

        def __getattr__(self, name):
            return getattr(loop, name)

    clock = ProbeClock()
    monkeypatch.setattr(asyncio, "get_running_loop", lambda: clock)
    original = module.update_receipt
    observed = []
    def capture(directory, **changes):
        if "startup_console_health" in changes:
            observed.append(changes["startup_console_health"])
        return original(directory, **changes)
    monkeypatch.setattr(module, "update_receipt", capture)
    published = []
    before = time.monotonic()
    with pytest.raises(RuntimeError, match="actual Console identities health check failed") as error:
        await asyncio.wait_for(supervisor.start(definition, on_ready=lambda: published.append(True)), 3)
    # The worker gives up at its first look at the clock after the window
    # ended, and probes no more.
    assert time.monotonic() - before < 2 and len(console.requests) == 2
    receipt = assert_unready(supervisor)
    assert not published and receipt["startup_console_health"]["status"] == "fail"
    assert receipt["startup_console_health"]["attempts"] == 2
    assert receipt["startup_console_health"]["category"] == category
    assert any(value.get("category") == category for value in observed)
    if status != 200:
        assert any(value.get("http_status") == status for value in observed)
    assert TOKEN not in str(error.value) and "127.0.0.1" not in str(error.value)


@pytest.mark.parametrize("status", [401, 403])
async def test_authentication_rejection_does_not_retry_or_publish_ready(fixture, status):
    supervisor, definition, console = await fixture([(status, {"detail": TOKEN})])
    with pytest.raises(RuntimeError, match=f"authentication, HTTP {status}"):
        await asyncio.wait_for(supervisor.start(definition, on_ready=lambda: pytest.fail("must not publish ready")), 3)
    receipt = assert_unready(supervisor)
    assert len(console.requests) == 1
    assert receipt["startup_console_health"]["category"] == "authentication"
    assert receipt["startup_console_health"]["attempt_id"] == receipt["startup_attempt_id"]


async def test_private_authorization_failure_is_safe_and_never_sends(fixture, monkeypatch):
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    def invalid(destination):
        raise ValueError(TOKEN)
    monkeypatch.setattr("launchkit.deployment_worker.console_health_headers", invalid)
    with pytest.raises(RuntimeError, match="authorization_configuration") as error:
        await asyncio.wait_for(supervisor.start(definition), 3)
    receipt = assert_unready(supervisor)
    assert not console.requests and receipt["startup_console_health"]["category"] == "authorization_configuration"
    assert TOKEN not in str(error.value)


async def test_deadline_cancels_inflight_probe_and_reaps_owned_child(fixture, monkeypatch):
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})], blocked=True)
    actual_wait = asyncio.wait
    armed = []

    async def wait(tasks, **options):
        tasks = set(tasks)
        if any(getattr(getattr(getattr(task, "get_coro", lambda: None)(), "cr_code", None), "co_name", None) == "probe"
               for task in tasks):
            # The row decides when the window ends. The wait the worker armed
            # for its probe runs out once the Console holds that probe,
            # however long the host took to deliver it.
            armed.append(options["timeout"])
            await console.admitted.wait()
            options["timeout"] = 0
        return await actual_wait(tasks, **options)

    monkeypatch.setattr(asyncio, "wait", wait)
    with pytest.raises(RuntimeError, match="health check failed \\(timeout\\)"):
        await asyncio.wait_for(supervisor.start(definition), 3)
    receipt = assert_unready(supervisor)
    assert len(console.requests) == 1 and receipt["startup_console_health"]["category"] == "timeout"
    # The worker waited on the probe once, for what was left of the window.
    assert len(armed) == 1 and 0 < armed[0] <= CONSOLE_START_WINDOW


async def test_successful_identity_response_parsed_after_deadline_never_publishes_ready(fixture, monkeypatch):
    import httpx
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    loop = asyncio.get_running_loop()
    offset = 0

    class ProbeClock:
        def time(self):
            return loop.time() + offset

        def __getattr__(self, name):
            return getattr(loop, name)

    clock = ProbeClock()
    original = httpx.Response.json

    def parsed_after_budget(response, *args, **kwargs):
        nonlocal offset
        payload = original(response, *args, **kwargs)
        # The HTTP response is genuinely successful. Advance only the host's
        # startup deadline clock as if synchronous parsing delayed completion;
        # asyncio's transport and cancellation timers keep their real clock.
        offset = 60
        return payload

    monkeypatch.setattr(asyncio, "get_running_loop", lambda: clock)
    monkeypatch.setattr(httpx.Response, "json", parsed_after_budget)
    with pytest.raises(RuntimeError, match="health check failed \\(timeout\\)"):
        await asyncio.wait_for(supervisor.start(definition, on_ready=lambda: pytest.fail("late success must not publish ready")), 3)
    receipt = assert_unready(supervisor)
    assert len(console.requests) == 1
    assert receipt["startup_console_health"]["status"] == "fail"
    assert receipt["startup_console_health"]["category"] == "timeout"


async def test_stop_interrupts_inflight_probe_without_waiting_for_deadline(fixture):
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})], blocked=True)
    task = asyncio.create_task(supervisor.start(definition, on_ready=lambda: pytest.fail("must not publish ready")))
    await asyncio.wait_for(console.admitted.wait(), 30)
    supervisor.stop.set()
    with pytest.raises(asyncio.CancelledError):
        await asyncio.wait_for(task, 2)
    receipt = assert_unready(supervisor)
    assert receipt["startup_console_health"]["status"] == "interrupted"


async def test_child_exit_interrupts_inflight_probe_without_readiness(fixture):
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})], blocked=True,
        child_release=True)
    task = asyncio.create_task(supervisor.start(definition, on_ready=lambda: pytest.fail("must not publish ready")))
    try:
        await asyncio.wait_for(console.admitted.wait(), 30)
        # The child exits only now, while the Console holds its probe.
        (supervisor.destination / "release-child").touch()
        with pytest.raises(RuntimeError, match="child_exited"):
            await asyncio.wait_for(task, 3)
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)
    receipt = assert_unready(supervisor)
    assert len(console.requests) == 1 and receipt["startup_console_health"]["category"] == "child_exited"


async def test_task_cancellation_reaps_child_and_does_not_publish_ready(fixture):
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})], blocked=True)
    task = asyncio.create_task(supervisor.start(definition, on_ready=lambda: pytest.fail("must not publish ready")))
    await asyncio.wait_for(console.admitted.wait(), 30)
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await asyncio.wait_for(task, 2)
    assert_unready(supervisor)


@pytest.fixture
def delayed_local_admission(tmp_path, monkeypatch):
    """No actual child or signals: admission and cleanup advance independently."""
    from launchkit import deployment_worker as worker
    admitted, release, cleanup, settled, drained = (asyncio.Event() for _ in range(5))
    calls, cancelled_spawns, journals = [], [], []
    process = SimpleNamespace(pid=7777777, returncode=None)

    class Pipe:
        async def read(self, size):
            await drained.wait()
            return b""

    process.stdout, process.stderr = Pipe(), Pipe()
    supervisor = Supervisor.__new__(Supervisor)
    supervisor.directory = tmp_path
    supervisor.destination = tmp_path
    supervisor.environment = {}
    supervisor.stop = asyncio.Event()
    supervisor.child = None
    supervisor.port = 18088
    supervisor.record_log = lambda *args: None
    failures = []

    async def spawn(*args, **options):
        assert options["start_new_session"] is True
        calls.append((args, options))
        admitted.set()
        try:
            await release.wait()
        except asyncio.CancelledError:
            cancelled_spawns.append(True)
            raise
        return process

    async def terminate(timeout=None):
        assert supervisor.child is process
        cleanup.set()
        await settled.wait()
        if failures:
            process.returncode = 0  # Parent exit alone is not confirmed group cleanup.
            drained.set()
            raise failures[0]
        process.returncode = 0
        drained.set()

    async def wait():
        await drained.wait()
        return process.returncode

    process.wait = wait
    supervisor.terminate = terminate
    monkeypatch.setattr(asyncio, "create_subprocess_exec", spawn)
    monkeypatch.setattr(os, "killpg", lambda *_: pytest.fail("Inert admission controls cannot signal an OS group."))
    monkeypatch.setattr(worker, "read_receipt", lambda _: {
        "deployment_id": "inert-admission", "package_sha256": "a" * 64})
    monkeypatch.setattr(worker, "journal", lambda *args, **fields: journals.append(fields))
    monkeypatch.setattr(worker, "require_available_console_port", lambda port: {"status": "available"})

    def operation(mode):
        if mode == "start":
            return supervisor.start({"agents": []}, on_ready=lambda: pytest.fail("Interrupted admission cannot publish Ready."))
        if mode == "query":
            return supervisor.query(["inert-inspection"])
        return supervisor.command(["inert-command"], "inert", 1, raw_outcome=mode == "raw")

    return SimpleNamespace(supervisor=supervisor, process=process, admitted=admitted,
        release=release, cleanup=cleanup, settled=settled, drained=drained,
        calls=calls, cancelled_spawns=cancelled_spawns, journals=journals,
        failures=failures, operation=operation)


@pytest.mark.parametrize("mode", ["command", "raw", "query", "start"])
@pytest.mark.parametrize("trigger", ["cancel", "stop"])
async def test_delayed_local_child_admission_keeps_custody_through_interruption(delayed_local_admission, mode, trigger):
    fixture = delayed_local_admission
    task = asyncio.create_task(fixture.operation(mode))
    try:
        await asyncio.wait_for(fixture.admitted.wait(), 30)
        if trigger == "cancel":
            task.cancel()
            await asyncio.sleep(0)
            task.cancel()
            await asyncio.sleep(0)
            assert not task.done(), "Entered admission must return its actual child before cancellation escapes."
            assert not fixture.cancelled_spawns
        else:
            fixture.supervisor.stop.set()
        fixture.release.set()
        await asyncio.wait_for(fixture.cleanup.wait(), 30)
        assert fixture.supervisor.child is fixture.process
        assert len(fixture.calls) == 1 and not fixture.cancelled_spawns
        # Cleanup is an entered operation too. A second caller cancellation
        # must join it rather than abandon custody or spawn a successor.
        task.cancel()
        await asyncio.sleep(0)
        task.cancel()
        await asyncio.sleep(0)
        assert not task.done()
        assert fixture.supervisor.child is fixture.process
        fixture.settled.set()
        with pytest.raises(asyncio.CancelledError):
            await asyncio.wait_for(task, 1)
        assert fixture.supervisor.child is None and fixture.process.returncode == 0
        assert not any(item.get("status") == "running" for item in fixture.journals)
    finally:
        fixture.release.set()
        fixture.settled.set()
        fixture.drained.set()
        fixture.process.returncode = 0
        if not task.done():
            task.cancel()
        await asyncio.gather(task, return_exceptions=True)


def exception_leaves(error):
    if isinstance(error, BaseExceptionGroup):
        return [leaf for child in error.exceptions for leaf in exception_leaves(child)]
    return [error]


@pytest.mark.parametrize("mode", ["command", "raw", "query", "start"])
async def test_failed_local_admission_cleanup_preserves_cancellation_and_exact_child(delayed_local_admission, mode):
    fixture = delayed_local_admission
    failure = PermissionError("Inert group cleanup could not be confirmed.")
    fixture.failures.append(failure)
    task = asyncio.create_task(fixture.operation(mode))
    try:
        await asyncio.wait_for(fixture.admitted.wait(), 30)
        task.cancel()
        await asyncio.sleep(0)
        fixture.release.set()
        await asyncio.wait_for(fixture.cleanup.wait(), 30)
        task.cancel()
        await asyncio.sleep(0)
        fixture.settled.set()
        with pytest.raises(BaseExceptionGroup) as caught:
            await asyncio.wait_for(task, 1)
        leaves = exception_leaves(caught.value)
        assert failure in leaves and any(isinstance(item, asyncio.CancelledError) for item in leaves)
        assert fixture.supervisor.child is fixture.process
        assert fixture.process.returncode == 0 and len(fixture.calls) == 1
        # A reaped parent with unconfirmed cleanup cannot be overwritten by
        # another command, query or start selected on this same owner.
        with pytest.raises(RuntimeError, match="previous owned child"):
            await fixture.operation(mode)
        assert fixture.supervisor.child is fixture.process and len(fixture.calls) == 1
    finally:
        fixture.release.set()
        fixture.settled.set()
        fixture.drained.set()
        fixture.process.returncode = 0
        if not task.done():
            task.cancel()
        await asyncio.gather(task, return_exceptions=True)


async def test_local_query_observes_stop_after_admission(delayed_local_admission):
    fixture = delayed_local_admission
    reading = asyncio.Event()
    original = fixture.process.stdout.read

    async def read(size):
        reading.set()
        return await original(size)

    fixture.process.stdout.read = read
    fixture.release.set()
    task = asyncio.create_task(fixture.operation("query"))
    try:
        await asyncio.wait_for(reading.wait(), 30)
        fixture.supervisor.stop.set()
        await asyncio.wait_for(fixture.cleanup.wait(), 30)
        fixture.settled.set()
        with pytest.raises(asyncio.CancelledError):
            await asyncio.wait_for(task, 1)
        assert fixture.supervisor.child is None and len(fixture.calls) == 1
    finally:
        fixture.settled.set()
        fixture.drained.set()
        fixture.process.returncode = 0
        if not task.done():
            task.cancel()
        await asyncio.gather(task, return_exceptions=True)


async def test_local_query_preserves_original_failure_and_cleanup_cancellation(delayed_local_admission):
    fixture = delayed_local_admission
    original = ValueError("Inert inspection stream failure.")
    cleanup_failure = PermissionError("Inert group cleanup could not be confirmed.")
    fixture.failures.append(cleanup_failure)

    async def read(size):
        raise original

    fixture.process.stdout.read = read
    fixture.release.set()
    task = asyncio.create_task(fixture.operation("query"))
    try:
        await asyncio.wait_for(fixture.cleanup.wait(), 30)
        task.cancel()
        await asyncio.sleep(0)
        task.cancel()
        await asyncio.sleep(0)
        fixture.settled.set()
        with pytest.raises(BaseExceptionGroup) as caught:
            await asyncio.wait_for(task, 1)
        leaves = exception_leaves(caught.value)
        assert original in leaves and cleanup_failure in leaves
        assert any(isinstance(item, asyncio.CancelledError) for item in leaves)
        assert fixture.supervisor.child is fixture.process and len(fixture.calls) == 1
    finally:
        fixture.settled.set()
        fixture.drained.set()
        fixture.process.returncode = 0
        if not task.done():
            task.cancel()
        await asyncio.gather(task, return_exceptions=True)


@pytest.mark.parametrize("mode", ["command", "raw", "query", "start"])
async def test_already_stopped_local_supervisor_does_not_enter_child_admission(delayed_local_admission, mode):
    fixture = delayed_local_admission
    fixture.supervisor.stop.set()
    with pytest.raises(asyncio.CancelledError):
        await fixture.operation(mode)
    assert not fixture.calls and fixture.supervisor.child is None


@pytest.mark.parametrize("first_mode", ["command", "raw", "query", "start"])
@pytest.mark.parametrize("second_mode", ["command", "raw", "query", "start"])
async def test_local_admission_slot_is_reserved_before_spawn_yields(delayed_local_admission, first_mode, second_mode):
    fixture = delayed_local_admission
    first = asyncio.create_task(fixture.operation(first_mode))
    second = None
    try:
        await asyncio.wait_for(fixture.admitted.wait(), 30)
        second = asyncio.create_task(fixture.operation(second_mode))
        done, _ = await asyncio.wait({second}, timeout=.05)
        assert len(fixture.calls) == 1, "One Supervisor cannot admit a second child while its first handle is pending."
        assert second in done, "A concurrent caller must be refused before waiting for the first admission."
        with pytest.raises(RuntimeError, match="admission is still in progress"):
            await second
        first.cancel()
        await asyncio.sleep(0)
        fixture.release.set()
        await asyncio.wait_for(fixture.cleanup.wait(), 30)
        fixture.settled.set()
        with pytest.raises(asyncio.CancelledError):
            await asyncio.wait_for(first, 1)
        assert fixture.supervisor.child is None and len(fixture.calls) == 1
    finally:
        fixture.release.set()
        fixture.settled.set()
        fixture.drained.set()
        fixture.process.returncode = 0
        tasks = [task for task in (first, second) if task is not None]
        for task in tasks:
            if not task.done():
                task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)


@pytest.mark.parametrize("mode", ["command", "raw", "query", "start"])
async def test_failed_local_spawn_releases_only_its_admission_slot(delayed_local_admission, monkeypatch, mode):
    fixture = delayed_local_admission
    original_spawn = asyncio.create_subprocess_exec
    failure = OSError("Inert admission failure before any child handle.")
    attempts = []

    async def spawn(*args, **options):
        attempts.append(True)
        if len(attempts) == 1:
            raise failure
        return await original_spawn(*args, **options)

    monkeypatch.setattr(asyncio, "create_subprocess_exec", spawn)
    with pytest.raises(OSError) as caught:
        await fixture.operation(mode)
    assert caught.value is failure
    assert fixture.supervisor._child_admission is None and fixture.supervisor.child is None
    task = asyncio.create_task(fixture.operation(mode))
    try:
        await asyncio.wait_for(fixture.admitted.wait(), 30)
        task.cancel()
        await asyncio.sleep(0)
        fixture.release.set()
        await asyncio.wait_for(fixture.cleanup.wait(), 30)
        fixture.settled.set()
        with pytest.raises(asyncio.CancelledError):
            await asyncio.wait_for(task, 1)
        assert fixture.supervisor.child is None and fixture.supervisor._child_admission is None
        assert len(attempts) == 2 and len(fixture.calls) == 1
    finally:
        fixture.release.set()
        fixture.settled.set()
        fixture.drained.set()
        fixture.process.returncode = 0
        if not task.done():
            task.cancel()
        await asyncio.gather(task, return_exceptions=True)


@pytest.mark.parametrize("mode", ["command", "raw", "query", "start"])
async def test_cancelled_late_spawn_failure_preserves_errors_then_releases_local_slot(delayed_local_admission, monkeypatch, mode):
    fixture = delayed_local_admission
    original_spawn = asyncio.create_subprocess_exec
    failure = OSError("Inert late admission failure without a returned child.")
    attempts = []

    async def spawn(*args, **options):
        attempts.append(True)
        if len(attempts) == 1:
            fixture.admitted.set()
            await fixture.release.wait()
            raise failure
        return await original_spawn(*args, **options)

    monkeypatch.setattr(asyncio, "create_subprocess_exec", spawn)
    task = asyncio.create_task(fixture.operation(mode))
    retry = None
    try:
        await asyncio.wait_for(fixture.admitted.wait(), 30)
        task.cancel("first-admission-cancellation")
        await asyncio.sleep(0)
        task.cancel("second-admission-cancellation")
        await asyncio.sleep(0)
        assert not task.done()
        fixture.release.set()
        with pytest.raises(BaseExceptionGroup) as caught:
            await asyncio.wait_for(task, 1)
        leaves = exception_leaves(caught.value)
        assert failure in leaves
        assert any(isinstance(error, asyncio.CancelledError) and error.args == ("first-admission-cancellation",)
                   for error in leaves)
        assert fixture.supervisor.child is None and fixture.supervisor._child_admission is None
        assert not fixture.cleanup.is_set()  # No actual handle was returned to clean.

        fixture.admitted.clear()
        fixture.release.clear()
        retry = asyncio.create_task(fixture.operation(mode))
        await asyncio.wait_for(fixture.admitted.wait(), 30)
        retry.cancel()
        await asyncio.sleep(0)
        fixture.release.set()
        await asyncio.wait_for(fixture.cleanup.wait(), 30)
        fixture.settled.set()
        with pytest.raises(asyncio.CancelledError):
            await asyncio.wait_for(retry, 1)
        assert fixture.supervisor.child is None and fixture.supervisor._child_admission is None
        assert len(attempts) == 2 and len(fixture.calls) == 1
    finally:
        fixture.release.set()
        fixture.settled.set()
        fixture.drained.set()
        fixture.process.returncode = 0
        tasks = [current for current in (task, retry) if current is not None]
        for current in tasks:
            if not current.done():
                current.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)


@pytest.mark.parametrize("linger", [0, 60])
async def test_a_child_custody_refusal_is_the_reported_start_failure(fixture, linger):
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    refusal = ("Forge's saved native runtime inventory /private/native-prefix-receipt-x.json differs from "
        "the copy receipt.json names. Remove that file and start again: the Start then runs the full "
        "native runtime verification and saves a new one.")
    (supervisor.destination / "app.py").write_text(
        "import json,os,sys,time\n"
        "fd=int(os.environ['MOBKIT_LAUNCH_READY_FD'])\n"
        f"os.write(fd,(json.dumps({{'refused':{refusal!r}}})+'\\n').encode())\n"
        f"time.sleep({linger!r})\nsys.exit(1)\n")
    with pytest.raises(RuntimeError) as raised:
        await asyncio.wait_for(supervisor.start(definition), 5)
    assert str(raised.value) == "The application refused to start: " + refusal
    assert_unready(supervisor)
    assert not console.requests


@pytest.mark.parametrize("reported", [392_000, None], ids=["reported", "unreported"])
async def test_readiness_records_the_reported_gateway_horizon_and_the_stop_waits_for_it(fixture, monkeypatch, reported):
    from test_gateway_shutdown_horizon import gateway_horizon_ms, TRANSPORT_AND_ADAPTER_MARGIN
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})],
        readiness_extra={} if reported is None else {"gateway_shutdown_horizon_ms": reported})
    import launchkit.deployment_worker as module
    actual_wait = asyncio.wait_for
    windows = []
    async def observe(awaitable, timeout):
        if getattr(getattr(awaitable, "cr_code", None), "co_name", None) == "parent_exit":
            windows.append(timeout)
        return await actual_wait(awaitable, timeout)
    monkeypatch.setattr(module.asyncio, "wait_for", observe)
    recorded = []
    def ready():
        recorded.append((getattr(supervisor, "gateway_shutdown_horizon_ms", None),
            read_receipt(supervisor.directory).get("gateway_shutdown_horizon_ms", "absent")))
        supervisor.stop.set()
    await actual_wait(supervisor.start(definition, on_ready=ready), 3)
    assert recorded == [(reported, reported)]
    horizon = gateway_horizon_ms() if reported is None else reported
    assert windows and set(windows) == {horizon // 1000 + TRANSPORT_AND_ADAPTER_MARGIN}


@pytest.mark.parametrize("horizon", ["392000", True, 0, -1, 1.5, 2_147_483_648], ids=str)
async def test_readiness_refuses_a_malformed_gateway_horizon(fixture, horizon):
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})],
        readiness_extra={"gateway_shutdown_horizon_ms": horizon})
    published = []
    with pytest.raises(ValueError, match="gateway shutdown horizon"):
        await asyncio.wait_for(supervisor.start(definition, on_ready=lambda: published.append(True)), 3)
    assert not published and read_receipt(supervisor.directory).get("gateway_shutdown_horizon_ms") is None


@pytest.mark.parametrize("reported", [432_000, None], ids=["reported", "unreported"])
@pytest.mark.parametrize("service_owned", [True, False], ids=["service", "interactive"])
async def test_service_worker_widens_its_unit_to_the_reported_horizon_at_readiness(fixture, monkeypatch, service_owned,
                                                                                   reported):
    # The service-run worker is the owner that observes readiness while Forge
    # may be closed; it widens its own unit before any stop needs the budget.
    # An application that reports nothing is sized for the unreported horizon.
    from launchkit import deployment_service
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})],
        readiness_extra={} if reported is None else {"gateway_shutdown_horizon_ms": reported})
    supervisor.service_owned = service_owned
    widened, reloads = [], []
    def widen(directory, horizon_ms):
        widened.append((directory, horizon_ms))
        return ["/usr/bin/systemctl", "--user", "daemon-reload"]
    class Manager:
        async def command(self, arguments, **kwargs):
            reloads.append(arguments)
            return 0, ""
    monkeypatch.setattr(deployment_service, "widen_service_stop_budget", widen, raising=False)
    monkeypatch.setattr(deployment_service, "UserServiceManager", Manager)
    await asyncio.wait_for(supervisor.start(definition, on_ready=supervisor.stop.set), 3)
    # Only the service-run worker owns the unit; an interactive run has none.
    assert widened == ([(supervisor.directory, reported)] if service_owned else [])
    assert reloads == ([["/usr/bin/systemctl", "--user", "daemon-reload"]] if service_owned else [])


@pytest.mark.parametrize("manager, widening", [("launchd", "none"), ("systemd-user", "refused"),
                                               ("systemd-user", "reload-failed"), ("systemd-user", "widened")])
async def test_a_service_run_stops_within_the_budget_its_manager_enforces(fixture, monkeypatch, manager, widening):
    # A unit an earlier Forge wrote enforces 397 seconds until this run's own
    # widening and manager reload succeed: the application stop, the force
    # reap and the worker's margin fit inside it.
    from launchkit import deployment_service
    from test_gateway_shutdown_horizon import gateway_horizon_ms, TRANSPORT_AND_ADAPTER_MARGIN
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    update_receipt(supervisor.directory, service={"manager": manager, "stop_timeout_seconds": 397})
    supervisor.own_service()
    def widen(directory, horizon_ms):
        if widening == "refused":
            raise deployment_service.DraftConflict("The owned service definition changed. No service was controlled.")
        return None if manager == "launchd" else ["/usr/bin/systemctl", "--user", "daemon-reload"]
    class Manager:
        async def command(self, arguments, **kwargs):
            if widening == "reload-failed":
                raise RuntimeError("The service manager could not reload its units.")
            return 0, ""
    monkeypatch.setattr(deployment_service, "widen_service_stop_budget", widen)
    monkeypatch.setattr(deployment_service, "UserServiceManager", Manager)
    import launchkit.deployment_worker as module
    actual_wait = asyncio.wait_for
    windows = []
    async def observe(awaitable, timeout):
        if getattr(getattr(awaitable, "cr_code", None), "co_name", None) == "parent_exit":
            windows.append(timeout)
        return await actual_wait(awaitable, timeout)
    monkeypatch.setattr(module.asyncio, "wait_for", observe)
    await actual_wait(supervisor.start(definition, on_ready=supervisor.stop.set), 3)
    unreported = gateway_horizon_ms() // 1000 + TRANSPORT_AND_ADAPTER_MARGIN
    assert windows and set(windows) == {unreported if widening == "widened" else 397 - 10 - 5 - 15}
    # An interactive run has no unit to fit.
    supervisor.service_owned, supervisor.enforced_stop_budget = False, None
    assert supervisor.application_stop_window() == unreported


@pytest.mark.parametrize("failure", ["refused", "unexpected", "reload-timed-out"])
async def test_a_failed_stop_budget_widening_is_logged_and_never_blocks_readiness(fixture, monkeypatch, failure):
    import subprocess
    from launchkit import deployment_service
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})],
        readiness_extra={"gateway_shutdown_horizon_ms": 432_000})
    supervisor.service_owned = True
    reload = ["/usr/bin/systemctl", "--user", "daemon-reload"]
    def widen(directory, horizon_ms):
        if failure == "refused":
            raise deployment_service.DraftConflict("The owned service definition changed. No service was controlled.")
        if failure == "unexpected":
            raise KeyError("unit_path")
        return reload
    class Manager:
        async def command(self, arguments, **kwargs):
            raise subprocess.TimeoutExpired(arguments, 60)
    monkeypatch.setattr(deployment_service, "widen_service_stop_budget", widen, raising=False)
    monkeypatch.setattr(deployment_service, "UserServiceManager", Manager)
    published = []
    def ready():
        published.append(True)
        supervisor.stop.set()
    await asyncio.wait_for(supervisor.start(definition, on_ready=ready), 3)
    assert published == [True]
    assert any("stop budget" in item["text"] for item in read_receipt(supervisor.directory)["logs"])


async def test_each_child_is_stopped_as_unreported_until_it_reports_a_horizon(fixture, monkeypatch):
    # A horizon the previous child reported never sizes a stop before the next
    # child's own readiness: neither the worker's stop nor the host's wait.
    from launchkit import deployment
    from test_gateway_shutdown_horizon import gateway_horizon_ms, TRANSPORT_AND_ADAPTER_MARGIN
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    (supervisor.destination / "app.py").write_text("import time\ntime.sleep(60)\n")
    supervisor.gateway_shutdown_horizon_ms = 300_000
    update_receipt(supervisor.directory, gateway_shutdown_horizon_ms=300_000)
    import launchkit.deployment_worker as module
    actual_wait = asyncio.wait_for
    windows = []
    async def observe(awaitable, timeout):
        if getattr(getattr(awaitable, "cr_code", None), "co_name", None) == "parent_exit":
            windows.append(timeout)
        return await actual_wait(awaitable, timeout)
    monkeypatch.setattr(module.asyncio, "wait_for", observe)
    task = asyncio.create_task(supervisor.start(definition))
    observed = []
    try:
        deadline = time.monotonic() + 10
        while supervisor.child is None and not task.done() and time.monotonic() < deadline:
            await asyncio.sleep(0.01)
        observed.append((supervisor.gateway_shutdown_horizon_ms,
                         read_receipt(supervisor.directory).get("gateway_shutdown_horizon_ms", "absent"),
                         deployment.worker_stop_timeout(supervisor.directory)))
    finally:
        supervisor.stop.set()
        await asyncio.gather(actual_wait(task, 5), return_exceptions=True)
    application = gateway_horizon_ms() // 1000 + TRANSPORT_AND_ADAPTER_MARGIN
    assert observed == [(None, None, application + 10 + 5)]
    assert windows and set(windows) == {application}


# Startup steps: an application reports what it has reached before readiness,
# one line {"progress": {"step": ...}} each. The worker journals a sentence of
# its own for each and starts its wait again.

STARTING = "Starting your application and bootstrapping its native agents."
NOTHING_REPORTED = ("The application did not finish native startup verification in time. "
                    "Rebuild a package with the current host if it lacks Forge readiness reporting.")
STEP_BOOTSTRAP = {"complete": True, "ready": True, "counts": {"broken": 0}, "identities": {"lead:main": {}}}
STEP_DEFINITION = {"agents": [{"identity": "lead:main"}, {"identity": "review:main"}],
                   "mcpConnections": [{"id": "tracker", "name": "Issue tracker"}, {"id": "notes", "name": ""}]}


def step_child(supervisor, definition, body):
    """Replace the fixture's application by one whose `body` writes to the readiness pipe."""
    (supervisor.destination / "app.py").write_text(
        "import json,os,time\n"
        "fd=int(os.environ['MOBKIT_LAUNCH_READY_FD'])\n"
        f"ready={{'pid':os.getpid(),'bootstrap':{STEP_BOOTSTRAP!r},"
        f"'console_url':'http://127.0.0.1:{definition['port']}/console'}}\n"
        "def line(value):\n os.write(fd,(json.dumps(value)+'\\n').encode())\n"
        "def step(name,**detail):\n line({'progress':{'step':name,**detail}})\n"
        + body + "time.sleep(60)\n")


def journalled(supervisor):
    """This start's journal sentences, from the worker's own first one on."""
    messages = [item["message"] for item in read_receipt(supervisor.directory)["progress"]]
    return messages[len(messages) - 1 - messages[::-1].index(STARTING):] if STARTING in messages else []


async def reported_step(supervisor, task, sentence):
    """Wait, as long as a slow host needs, until the worker journalled this step."""
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if task.done():
            await task
        if sentence in journalled(supervisor):
            return
        await asyncio.sleep(.01)
    pytest.fail(f"The worker never journalled the step: {sentence}")


async def ended_start(supervisor, task, error):
    """The error that ended a start by the worker's own deadline, not by this row's wait."""
    with pytest.raises(error) as raised:
        await asyncio.wait_for(asyncio.shield(task), 30)
    assert task.done(), "The worker must end the start itself"
    assert supervisor.child is None
    return str(raised.value)


async def test_reported_steps_renew_the_wait_and_are_journalled_in_order(fixture, monkeypatch):
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    release = supervisor.destination / "release-steps"
    # The repeated steps come before the agent runtime starts: there each
    # step starts the wait again.
    step_child(supervisor, definition,
        "step('child',phase='entered')\nstep('application_loaded')\n"
        f"while not os.path.exists({str(release)!r}):\n step('agent',identity='lead:main')\n time.sleep(.25)\n"
        "step('runtime_starting')\nstep('runtime_ready')\nstep('application_started')\nline(ready)\nos.close(fd)\n")
    # The child has seconds to start and seconds between its steps, so a slow
    # host cannot use either window up. The steps below outlast both.
    monkeypatch.setattr(worker, "START_TIMEOUT", 3)
    monkeypatch.setattr(worker, "STARTUP_STEP_SILENCE", 3)
    published = []
    def on_ready():
        published.append(True)
        supervisor.stop.set()
    task = asyncio.create_task(supervisor.start(definition, on_ready=on_ready))
    try:
        await reported_step(supervisor, task, "Agent 1 of 1 is being built: lead:main.")
        # Longer than a start without steps may take, and than one silence.
        await asyncio.sleep(3.25)
        assert not task.done() and console.requests == [] and published == []
        release.touch()
        await asyncio.wait_for(task, 30)
        assert published == [True] and read_receipt(supervisor.directory)["health"] == "ready"
        messages = journalled(supervisor)
        assert [message for index, message in enumerate(messages) if index == 0 or message != messages[index - 1]] == [
            STARTING,
            "The application process started.",
            "Your application definition is loaded.",
            "Agent 1 of 1 is being built: lead:main.",
            "Starting the agent runtime.",
            "The agent runtime is ready.",
            "Your application started.",
            "Native agents finished bootstrap. Checking the actual Console before publishing readiness.",
            "Your application passed native bootstrap and actual Console health.",
        ]
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_an_application_that_reports_nothing_ends_as_before(fixture, monkeypatch):
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([])
    (supervisor.destination / "app.py").write_text("import time\ntime.sleep(60)\n")
    monkeypatch.setattr(worker, "START_TIMEOUT", .15)
    task = asyncio.create_task(supervisor.start(definition))
    try:
        assert await ended_start(supervisor, task, TimeoutError) == NOTHING_REPORTED
        assert journalled(supervisor) == [STARTING] and console.requests == []
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


@pytest.mark.parametrize("steps,last", [
    ("step('application_loaded')\n", "Your application definition is loaded."),
    ("step('runtime_starting')\nstep('runtime_ready')\n", "The agent runtime is ready."),
    # Ready without a start before it is a step like any other.
    ("step('runtime_ready')\n", "The agent runtime is ready."),
], ids=["before-the-runtime-starts", "after-the-runtime-is-ready", "ready-without-a-start"])
async def test_silence_outside_the_agent_runtimes_start_ends_the_start_and_names_the_step(fixture, monkeypatch,
        steps, last):
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([])
    step_child(supervisor, definition, steps)
    # The child has the whole unchanged first window to start in; the worker's
    # own deadline ends the start 0.15 seconds after the last step.
    monkeypatch.setattr(worker, "STARTUP_STEP_SILENCE", .15)
    task = asyncio.create_task(supervisor.start(definition))
    try:
        assert await ended_start(supervisor, task, TimeoutError) == (
            f"The application reported nothing for 0.15 seconds after this step: {last}")
        assert journalled(supervisor)[-1] == last and console.requests == []
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_silence_while_the_agent_runtime_starts_does_not_end_the_start(fixture, monkeypatch):
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    release = supervisor.destination / "release-runtime"
    # Between its two steps the agent runtime restores what it must, and the
    # application has nothing it could report.
    step_child(supervisor, definition,
        "step('application_loaded')\nstep('runtime_starting')\n"
        f"while not os.path.exists({str(release)!r}):\n time.sleep(.05)\n"
        "step('runtime_ready')\nstep('application_started')\nline(ready)\nos.close(fd)\n")
    monkeypatch.setattr(worker, "STARTUP_STEP_SILENCE", 1)
    published = []
    def on_ready():
        published.append(True)
        supervisor.stop.set()
    task = asyncio.create_task(supervisor.start(definition, on_ready=on_ready))
    try:
        await reported_step(supervisor, task, "Starting the agent runtime.")
        # Three silences long, and nothing reported.
        await asyncio.sleep(3)
        assert not task.done() and console.requests == [] and published == []
        release.touch()
        await asyncio.wait_for(task, 30)
        assert published == [True] and read_receipt(supervisor.directory)["health"] == "ready"
        assert journalled(supervisor)[:5] == [
            STARTING,
            "Your application definition is loaded.",
            "Starting the agent runtime.",
            "The agent runtime is ready.",
            "Your application started.",
        ]
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def ended_process(pid):
    """Wait until the process is gone; one that was killed and is not yet reaped counts as gone."""
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return
        try:
            with open(f"/proc/{pid}/stat") as stat:
                if stat.read().rsplit(")", 1)[1].split()[0] == "Z":
                    return
        except OSError:
            pass
        await asyncio.sleep(.05)
    pytest.fail("The process the application started is still running")


@pytest.mark.parametrize("phases,named", [
    ("step('gateway_phase',phase='storage')\nstep('gateway_phase',phase='prepare')\n",
     " Its last startup phase: prepare."),
    ("", ""),
], ids=["a-runtime-that-names-its-phases", "a-runtime-that-names-none"])
async def test_a_runtime_that_hangs_while_it_starts_is_ended_at_the_limit_of_the_whole_start(fixture, monkeypatch,
        phases, named):
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([])
    native = supervisor.destination / "native-pid"
    # What stands for the gateway: a process of the application's own, alive
    # and silent while the application waits for it.
    step_child(supervisor, definition,
        "import subprocess,sys\n"
        "native=subprocess.Popen([sys.executable,'-c','import time; time.sleep(600)'])\n"
        f"open({str(native)!r},'w').write(str(native.pid))\n"
        "step('runtime_starting')\n" + phases)
    # No silence ends this start: only the end of the whole start does.
    monkeypatch.setattr(worker, "STARTUP_STEP_SILENCE", .15)
    monkeypatch.setattr(worker, "STARTUP_STEPS_TIMEOUT", 2)
    task = asyncio.create_task(supervisor.start(definition))
    try:
        assert await ended_start(supervisor, task, TimeoutError) == (
            "The agent runtime did not finish starting within 2 seconds, the limit of a whole start." + named)
        assert console.requests == []
        # The application is ended with everything it started.
        await ended_process(int(native.read_text()))
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_an_application_that_ends_while_the_agent_runtime_starts_ends_the_wait_at_once(fixture):
    supervisor, definition, console = await fixture([])
    release = supervisor.destination / "release-exit"
    # An application whose gateway died ends with the error of its start. The
    # limits are the real ones: this row passes only if neither is waited for.
    step_child(supervisor, definition,
        "step('runtime_starting')\nstep('gateway_phase',phase='prepare')\n"
        f"while not os.path.exists({str(release)!r}):\n time.sleep(.05)\n"
        "os._exit(3)\n")
    task = asyncio.create_task(supervisor.start(definition))
    try:
        await reported_step(supervisor, task, "The agent runtime is in its prepare phase.")
        release.touch()
        # The worker sees the closed channel or the exit, whichever comes first.
        assert await ended_start(supervisor, task, RuntimeError) in (
            "The application closed its startup verification channel before reporting readiness. "
            "Inspect the runtime logs for the native startup failure.",
            "The application stopped before startup verification (exit 3).")
        assert journalled(supervisor) == [STARTING, "Starting the agent runtime.",
                                          "The agent runtime is in its prepare phase."]
        assert console.requests == []
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_the_agent_runtimes_start_is_entered_once(fixture, monkeypatch):
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([])
    # A second "starting" after "ready" is a step like any other: journalled,
    # and followed by the silence limit. Were it to open the runtime's start
    # again, this start would run to the real limit of a whole start, far
    # past this row's wait.
    step_child(supervisor, definition, "step('runtime_starting')\nstep('runtime_ready')\nstep('runtime_starting')\n")
    monkeypatch.setattr(worker, "STARTUP_STEP_SILENCE", .5)
    task = asyncio.create_task(supervisor.start(definition))
    try:
        assert await ended_start(supervisor, task, TimeoutError) == (
            "The application reported nothing for 0.5 seconds after this step: Starting the agent runtime.")
        assert journalled(supervisor) == [STARTING, "Starting the agent runtime.", "The agent runtime is ready.",
                                          "Starting the agent runtime."]
        assert console.requests == []
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_steps_without_end_stop_at_the_limit_of_the_whole_start(fixture, monkeypatch):
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([])
    step_child(supervisor, definition, "while True:\n step('agent',identity='lead:main')\n time.sleep(.05)\n")
    # Every step asks for a silence far longer than the whole start may take.
    monkeypatch.setattr(worker, "STARTUP_STEPS_TIMEOUT", 1)
    task = asyncio.create_task(supervisor.start(definition))
    try:
        assert await ended_start(supervisor, task, TimeoutError) == (
            "The application did not finish starting within 1 seconds. "
            "Its last reported step: Agent 1 of 1 is being built: lead:main.")
        assert console.requests == []
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_a_line_that_is_no_step_renews_no_wait_and_is_not_journalled(fixture, monkeypatch):
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([])
    step_child(supervisor, definition,
        "step('application_loaded')\n"
        "while True:\n"
        " step('agent_restored')\n"
        # Neither opens the agent runtime's start, where no silence would end this one.
        " step('runtime_starting',note='text of the application')\n"
        " line({'progress':'runtime_starting'})\n"
        " step('runtime_ready',note='text of the application')\n"
        " step('child',phase='text of the application')\n"
        " step('gateway_phase',phase='rebuild')\n"
        " step('tool_connection',index=2,total=1,id='tracker')\n"
        " step('agent',identity=7)\n"
        " line({'progress':'runtime_ready'})\n"
        # A step in every other respect, and longer than a step line may be.
        " step('tool_connection',index=1,total=1,id='x'*2000)\n"
        " time.sleep(.05)\n")
    monkeypatch.setattr(worker, "STARTUP_STEP_SILENCE", .5)
    task = asyncio.create_task(supervisor.start(definition))
    try:
        assert await ended_start(supervisor, task, TimeoutError) == (
            "The application reported nothing for 0.5 seconds after this step: "
            "Your application definition is loaded.")
        assert journalled(supervisor) == [STARTING, "Your application definition is loaded."]
        assert console.requests == []
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_steps_past_their_count_renew_no_wait(fixture, monkeypatch):
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([])
    step_child(supervisor, definition, "while True:\n step('agent',identity='lead:main')\n time.sleep(.05)\n")
    monkeypatch.setattr(worker, "MAX_STARTUP_STEPS", 3)
    monkeypatch.setattr(worker, "STARTUP_STEP_SILENCE", .5)
    task = asyncio.create_task(supervisor.start(definition))
    try:
        assert await ended_start(supervisor, task, TimeoutError) == (
            "The application reported nothing for 0.5 seconds after this step: "
            "Agent 1 of 1 is being built: lead:main.")
        assert journalled(supervisor) == [STARTING] + ["Agent 1 of 1 is being built: lead:main."] * 3
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_a_step_past_the_count_does_not_open_the_agent_runtimes_start(fixture, monkeypatch):
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([])
    step_child(supervisor, definition,
        "step('child',phase='entered')\nstep('application_loaded')\nstep('runtime_starting')\n")
    # The third step is past the count: it is read and changes nothing, so
    # the silence limit still ends this start.
    monkeypatch.setattr(worker, "MAX_STARTUP_STEPS", 2)
    monkeypatch.setattr(worker, "STARTUP_STEP_SILENCE", .5)
    task = asyncio.create_task(supervisor.start(definition))
    try:
        assert await ended_start(supervisor, task, TimeoutError) == (
            "The application reported nothing for 0.5 seconds after this step: "
            "Your application definition is loaded.")
        assert journalled(supervisor) == [STARTING, "The application process started.",
                                          "Your application definition is loaded."]
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_a_step_line_that_carries_anything_else_is_invalid_startup_evidence(fixture):
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    # Everything readiness needs, and a step: a step can make nothing ready.
    step_child(supervisor, definition, "line({**ready,'progress':{'step':'runtime_ready'}})\n")
    task = asyncio.create_task(supervisor.start(definition, on_ready=lambda: pytest.fail("A step is not readiness")))
    try:
        assert await ended_start(supervisor, task, ValueError) == (
            "The application returned invalid startup evidence. Inspect the runtime logs and rebuild the "
            "checked package.")
        assert journalled(supervisor) == [STARTING] and console.requests == []
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_steps_after_a_pending_admission_report_renew_nothing(fixture, monkeypatch):
    from test_admission_health import pending_payload
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([])
    pending = pending_payload()
    pending["console_url"] = f"http://127.0.0.1:{definition['port']}/console"
    step_child(supervisor, definition,
        f"pending={pending!r}\npending['pid']=os.getpid()\nline(pending)\n"
        "while True:\n step('agent',identity='lead:main')\n time.sleep(.05)\n")
    monkeypatch.setattr(worker, "PENDING_HEALTH_WINDOW", .5, raising=False)
    task = asyncio.create_task(supervisor.start(definition))
    try:
        assert await ended_start(supervisor, task, TimeoutError) == NOTHING_REPORTED
        assert journalled(supervisor) == [STARTING,
            "Waiting for agent admission to finish. Your application is not ready yet."]
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


# An application that writes lines without a pause: a line is always waiting
# when a limit passes. Each case names what it writes, the limits it runs
# under and the sentence that must end it. The body of the last one needs the
# definition's port and is made in the row.
LINES_WITHOUT_A_PAUSE = {
    "lines-that-are-no-step-from-the-first-line": (
        "while True:\n step('agent_restored')\n", {"START_TIMEOUT": 2}, NOTHING_REPORTED),
    "steps-up-to-the-limit-of-the-whole-start": (
        "while True:\n step('agent',identity='lead:main')\n", {"STARTUP_STEPS_TIMEOUT": 2},
        "The application did not finish starting within 2 seconds. "
        "Its last reported step: Agent 1 of 1 is being built: lead:main."),
    "lines-that-are-no-step": (
        "step('application_loaded')\nwhile True:\n step('agent_restored')\n", {"STARTUP_STEP_SILENCE": .5},
        "The application reported nothing for 0.5 seconds after this step: Your application definition is loaded."),
    "steps-past-their-count": (
        "while True:\n step('agent',identity='lead:main')\n", {"MAX_STARTUP_STEPS": 3, "STARTUP_STEP_SILENCE": .5},
        "The application reported nothing for 0.5 seconds after this step: Agent 1 of 1 is being built: lead:main."),
    "phases-while-the-agent-runtime-starts": (
        "step('runtime_starting')\nwhile True:\n step('gateway_phase',phase='restore')\n",
        {"STARTUP_STEPS_TIMEOUT": 2},
        "The agent runtime did not finish starting within 2 seconds, the limit of a whole start. "
        "Its last startup phase: restore."),
    "lines-that-are-no-step-while-the-agent-runtime-starts": (
        "step('runtime_starting')\nwhile True:\n step('agent_restored')\n", {"STARTUP_STEPS_TIMEOUT": 2},
        "The agent runtime did not finish starting within 2 seconds, the limit of a whole start."),
    # A phase the gateway reported before the agent runtime's start began is
    # a step like any other and is not that start's last phase.
    "a-phase-reported-before-the-agent-runtime-starts": (
        "step('gateway_phase',phase='restore')\nstep('runtime_starting')\nwhile True:\n step('agent_restored')\n",
        {"STARTUP_STEPS_TIMEOUT": 2},
        "The agent runtime did not finish starting within 2 seconds, the limit of a whole start."),
    "steps-after-a-pending-admission-report": (None, {"PENDING_HEALTH_WINDOW": .5}, NOTHING_REPORTED),
}


@pytest.mark.parametrize("case", list(LINES_WITHOUT_A_PAUSE))
async def test_an_application_that_writes_lines_without_a_pause_is_ended_at_its_limit(fixture, monkeypatch, case):
    from test_admission_health import pending_payload
    import launchkit.deployment_worker as worker
    body, limits, said = LINES_WITHOUT_A_PAUSE[case]
    supervisor, definition, console = await fixture([])
    if body is None:
        pending = pending_payload()
        pending["console_url"] = f"http://127.0.0.1:{definition['port']}/console"
        body = (f"pending={pending!r}\npending['pid']=os.getpid()\nline(pending)\n"
                "while True:\n step('agent',identity='lead:main')\n")
    step_child(supervisor, definition, body)
    for name, value in limits.items():
        monkeypatch.setattr(worker, name, value, raising=False)
    task = asyncio.create_task(supervisor.start(definition))
    try:
        # The worker's own limit ends the start; this wait is six of the
        # longest limit here and only keeps a start that is never ended from
        # holding the row.
        done, _ = await asyncio.wait({task}, timeout=12)
        assert done, "The worker must end a start at its limit, however fast its application writes"
        with pytest.raises(TimeoutError) as ended:
            task.result()
        assert str(ended.value) == said
        assert supervisor.child is None and console.requests == []
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_a_ready_that_no_starting_preceded_does_not_use_up_the_agent_runtimes_start(fixture, monkeypatch):
    import launchkit.deployment_worker as worker
    supervisor, definition, console = await fixture([])
    # The stretch is entered once, and a "ready" before any "starting" is not
    # that once: the "starting" after it still opens the stretch. Four silence
    # limits pass inside it, then the step that closes it, then silence.
    step_child(supervisor, definition,
        "step('runtime_ready')\nstep('runtime_starting')\ntime.sleep(1.2)\nstep('runtime_ready')\n")
    monkeypatch.setattr(worker, "STARTUP_STEP_SILENCE", .3)
    began = time.monotonic()
    task = asyncio.create_task(supervisor.start(definition))
    try:
        assert await ended_start(supervisor, task, TimeoutError) == (
            "The application reported nothing for 0.3 seconds after this step: The agent runtime is ready.")
        assert time.monotonic() - began >= 1.2
        assert journalled(supervisor) == [STARTING, "The agent runtime is ready.", "Starting the agent runtime.",
                                          "The agent runtime is ready."]
        assert console.requests == []
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_the_application_is_told_that_its_steps_are_followed(fixture):
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    told = supervisor.destination / "told"
    step_child(supervisor, definition,
        f"open({str(told)!r},'w').write(repr(os.environ.get('MOBKIT_LAUNCH_READY_STEPS')))\n"
        "line(ready)\nos.close(fd)\n")
    def on_ready():
        supervisor.stop.set()
    await asyncio.wait_for(supervisor.start(definition, on_ready=on_ready), 30)
    assert told.read_text() == repr("1")


def test_a_step_sentence_comes_from_the_closed_set_and_the_checked_definition():
    from launchkit.deployment_worker import startup_step
    agents = []
    def sentence(**record):
        return startup_step(record, STEP_DEFINITION, agents)
    assert [sentence(step="child", phase=phase) for phase in
            ("entered", "custody-observed", "sdk-imported", "app-imported", "app-main")] == [
        "The application process started.",
        "The application confirmed its installed source.",
        "The agent runtime library is loaded.",
        "Your application code is loaded.",
        "Your application is starting.",
    ]
    assert sentence(step="application_loaded") == "Your application definition is loaded."
    assert sentence(step="runtime_starting") == "Starting the agent runtime."
    assert sentence(step="runtime_ready") == "The agent runtime is ready."
    assert sentence(step="application_started") == "Your application started."
    assert [sentence(step="gateway_phase", phase=phase) for phase in ("storage", "restore", "cleanup")] == [
        "The agent runtime is in its storage phase.",
        "The agent runtime is in its restore phase.",
        "The agent runtime is in its cleanup phase.",
    ]
    # A connection's name is the definition's; an id it does not name, or one
    # it names without a name, is counted and not shown.
    assert sentence(step="tool_connection", index=2, total=3, id="tracker") == (
        "Tool connection 2 of 3 is ready: Issue tracker.")
    assert sentence(step="tool_connection", index=1, total=3, id="text of the application") == (
        "Tool connection 1 of 3 is ready.")
    assert sentence(step="tool_connection", index=3, total=3, id="notes") == "Tool connection 3 of 3 is ready."
    # Agents are numbered in the order they are first reported.
    assert sentence(step="agent", identity="review:main") == "Agent 1 of 2 is being built: review:main."
    assert sentence(step="agent", identity="lead:main") == "Agent 2 of 2 is being built: lead:main."
    assert sentence(step="agent", identity="review:main") == "Agent 1 of 2 is being built: review:main."
    assert sentence(step="agent", identity="text of the application") == "An agent is being built."
    assert sentence(step="agent") == "An agent is being built."
    assert agents == ["review:main", "lead:main"]


@pytest.mark.parametrize("record", [
    None, "runtime_ready", ["runtime_ready"], {}, {"step": 7}, {"step": "agent_restored"},
    {"step": "runtime_ready", "note": "text"}, {"step": "application_loaded", "phase": "entered"},
    {"step": "child"}, {"step": "child", "phase": "text"}, {"step": "child", "phase": 7},
    {"step": "child", "phase": "entered", "note": "text"},
    {"step": "gateway_phase"}, {"step": "gateway_phase", "phase": "rebuild"}, {"step": "gateway_phase", "phase": 7},
    {"step": "gateway_phase", "phase": ["restore"]},
    {"step": "tool_connection", "index": 1, "total": 1}, {"step": "tool_connection", "index": 0, "total": 1, "id": "tracker"},
    {"step": "tool_connection", "index": 2, "total": 1, "id": "tracker"},
    {"step": "tool_connection", "index": True, "total": 1, "id": "tracker"},
    {"step": "tool_connection", "index": 1, "total": 1.0, "id": "tracker"},
    {"step": "tool_connection", "index": 1, "total": 1, "id": 7},
    {"step": "tool_connection", "index": 1, "total": 1, "id": "tracker", "name": "text"},
    {"step": "agent", "identity": 7}, {"step": "agent", "identity": None},
    {"step": "agent", "identity": "lead:main", "name": "text"},
], ids=repr)
def test_a_record_outside_the_closed_set_is_no_step(record):
    from launchkit.deployment_worker import startup_step
    agents = []
    assert startup_step(record, STEP_DEFINITION, agents) is None
    assert agents == []


def test_the_gateways_own_deadline_is_the_whole_start_limit_under_a_launcher_that_follows_steps():
    import launchkit.deployment_worker as worker
    from launchkit.deployment_deadlines import selected_startup_timeout
    # Another launcher keeps the deadline every selected start had.
    assert selected_startup_timeout({}) == 240
    assert selected_startup_timeout({"MOBKIT_LAUNCH_READY_STEPS": "0"}) == 240
    assert selected_startup_timeout({"MOBKIT_LAUNCH_READY_STEPS": "true"}) == 240
    assert selected_startup_timeout({worker.STARTUP_STEPS_VARIABLE: "1"}) == worker.STARTUP_STEPS_TIMEOUT == 1200
    assert worker.STARTUP_STEPS_VARIABLE == "MOBKIT_LAUNCH_READY_STEPS"
    assert worker.STARTUP_STEP_SILENCE == worker.START_TIMEOUT == 240


def remaining_wait(record):
    from datetime import datetime, timezone
    return (datetime.fromisoformat(record["waits_until"]) - datetime.now(timezone.utc)).total_seconds()


async def test_each_followed_step_records_how_long_the_workers_own_wait_still_runs(fixture, monkeypatch):
    import launchkit.deployment_worker as worker
    from launchkit.deployment_deadlines import followed_startup_steps
    supervisor, definition, console = await fixture([(200, {"identities": [{"identity": "lead:main"}]})])
    first, second = (supervisor.destination / name for name in ("release-first", "release-second"))
    step_child(supervisor, definition,
        "step('application_loaded')\n"
        f"while not os.path.exists({str(first)!r}):\n time.sleep(.05)\n"
        "step('runtime_starting')\n"
        f"while not os.path.exists({str(second)!r}):\n time.sleep(.05)\n"
        "step('runtime_ready')\nline(ready)\nos.close(fd)\n")
    monkeypatch.setattr(worker, "STARTUP_STEP_SILENCE", 60)
    monkeypatch.setattr(worker, "STARTUP_STEPS_TIMEOUT", 600)
    published = []
    def on_ready():
        published.append(True)
        supervisor.stop.set()
    task = asyncio.create_task(supervisor.start(definition, on_ready=on_ready))
    try:
        await reported_step(supervisor, task, "Your application definition is loaded.")
        receipt = read_receipt(supervisor.directory)
        record = receipt["startup_steps"]
        assert set(record) == {"attempt_id", "count", "waits_until"}
        assert record["attempt_id"] == receipt["startup_attempt_id"] and record["count"] == 1
        # One silence after the step.
        assert 30 < remaining_wait(record) <= 60
        assert followed_startup_steps(receipt) == record
        first.touch()
        await reported_step(supervisor, task, "Starting the agent runtime.")
        receipt = read_receipt(supervisor.directory)
        record = receipt["startup_steps"]
        assert record["attempt_id"] == receipt["startup_attempt_id"] and record["count"] == 2
        # No silence limit while the agent runtime starts: what is left of the whole start.
        assert 540 < remaining_wait(record) <= 600
        assert followed_startup_steps(receipt) == record
        second.touch()
        await asyncio.wait_for(task, 30)
        assert published == [True]
        # Readiness ends what the record described.
        final = read_receipt(supervisor.directory)
        assert final["health"] == "ready" and final["startup_steps"] is None
        assert followed_startup_steps(final) is None
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_a_pending_admission_report_ends_the_record_of_the_steps_before_it(fixture):
    from test_admission_health import pending_payload
    from launchkit.deployment_deadlines import followed_startup_steps
    supervisor, definition, console = await fixture([])
    pending = pending_payload()
    pending["console_url"] = f"http://127.0.0.1:{definition['port']}/console"
    release = supervisor.destination / "release-pending"
    step_child(supervisor, definition,
        "step('application_loaded')\n"
        f"while not os.path.exists({str(release)!r}):\n time.sleep(.05)\n"
        f"pending={pending!r}\npending['pid']=os.getpid()\nline(pending)\n")
    task = asyncio.create_task(supervisor.start(definition))
    try:
        await reported_step(supervisor, task, "Your application definition is loaded.")
        receipt = read_receipt(supervisor.directory)
        assert receipt["startup_steps"] is not None and followed_startup_steps(receipt) == receipt["startup_steps"]
        release.touch()
        await reported_step(supervisor, task, "Waiting for agent admission to finish. Your application is not ready yet.")
        # From the pending report on, the worker's wait is the pending window.
        # The record of the steps before it would still name the rest of a
        # silence limit, so it ends with the report.
        receipt = read_receipt(supervisor.directory)
        assert receipt["health"] == "pending" and receipt["startup_steps"] is None
        assert followed_startup_steps(receipt) is None
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


async def test_a_new_attempt_begins_without_the_record_of_an_earlier_one(fixture):
    from launchkit.deployment_deadlines import followed_startup_steps, startup_steps_record
    supervisor, definition, console = await fixture([])
    # What an earlier attempt left: the record of its last step, with a wait that has not run out.
    update_receipt(supervisor.directory, startup_attempt_id="an-earlier-attempt",
                   startup_steps=startup_steps_record("an-earlier-attempt", 3, 240))
    assert followed_startup_steps(read_receipt(supervisor.directory)) is not None
    # An application that reports nothing.
    step_child(supervisor, definition, "")
    task = asyncio.create_task(supervisor.start(definition))
    try:
        deadline = time.monotonic() + 30
        while read_receipt(supervisor.directory)["startup_attempt_id"] == "an-earlier-attempt":
            assert not task.done() and time.monotonic() < deadline, "The worker never recorded its new attempt"
            await asyncio.sleep(.01)
        # The record is gone with the attempt it belonged to, not only out of date by its attempt's name.
        receipt = read_receipt(supervisor.directory)
        assert receipt["startup_steps"] is None and followed_startup_steps(receipt) is None
    finally:
        supervisor.stop.set()
        await asyncio.gather(task, return_exceptions=True)


def test_a_step_record_counts_only_for_its_own_attempt_and_while_its_wait_runs():
    from datetime import datetime, timedelta, timezone
    from launchkit.deployment_deadlines import followed_startup_steps, startup_steps_record
    record = startup_steps_record("attempt-one", 4, 240)
    receipt = {"startup_attempt_id": "attempt-one", "startup_steps": record}
    at = datetime.now(timezone.utc)
    assert followed_startup_steps(receipt) == record
    assert followed_startup_steps(receipt, at + timedelta(seconds=230)) == record
    # The wait the worker described ran out: a worker that hangs or ended renews nothing.
    assert followed_startup_steps(receipt, at + timedelta(seconds=250)) is None
    # A wait is never longer than a whole start, whatever a record says.
    assert followed_startup_steps({**receipt, "startup_steps": startup_steps_record("attempt-one", 4, 1260)}) is None
    # A wait that is over already is recorded as ending at once, and counts for nothing.
    over = startup_steps_record("attempt-one", 4, -5)
    assert datetime.fromisoformat(over["waits_until"]) <= datetime.now(timezone.utc)
    assert followed_startup_steps({**receipt, "startup_steps": over}) is None
    for changed in [{"startup_attempt_id": "attempt-two"}, {"startup_attempt_id": None}, {"startup_steps": None},
                    {"startup_steps": "attempt-one"}, {"startup_steps": {**record, "count": 0}},
                    {"startup_steps": {**record, "count": True}}, {"startup_steps": {**record, "count": "4"}},
                    {"startup_steps": {**record, "waits_until": None}},
                    {"startup_steps": {**record, "waits_until": "soon"}},
                    {"startup_steps": {**record, "waits_until": record["waits_until"][:-6]}},
                    {"startup_steps": {**record, "note": "text"}},
                    {"startup_steps": {key: record[key] for key in ("attempt_id", "count")}}]:
        assert followed_startup_steps({**receipt, **changed}) is None, changed
