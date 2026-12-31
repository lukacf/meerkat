"""No Windows task registration. Exercise the adapter against a local COM contract."""
import asyncio
from contextlib import contextmanager, nullcontext
import json
import threading
from types import SimpleNamespace as Obj
import uuid

import pytest

from launchkit import deployment_service as services
from launchkit import windows_launcher_storage as storage
from launchkit import windows_service_stop as events
from launchkit import windows_user_service as tasks
from launchkit.projects import DraftConflict

SID = "S-1-5-21-123-456-789-1001"
LABEL = "ai.mobkit.launch." + str(uuid.uuid4())
INSTANCE = str(uuid.uuid4())
ROOT = r"C:\Forge teams\Sample"
PYTHON = r"C:\Program Files\Python\python.exe"
XML = '<Task xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task"><Settings><Enabled>true</Enabled></Settings><Actions><Exec/></Actions></Task>'


@pytest.fixture
def service():
    return tasks.plan(LABEL, ROOT, PYTHON, SID, 482)


def test_snapshot_binds_launch_and_restore(service):
    data = json.loads(services.unit_bytes(service))
    assert data["sid"] == SID
    assert data["action"] == [PYTHON, r'-I "C:\Forge teams\Sample\service-host\launcher.py" "C:\Forge teams\Sample"', ROOT]
    service["bootstrap_selection"] = {"path": ROOT + r"\bootstrap-admission-test.json", "sha256": "1"*64}
    assert json.loads(services.unit_bytes(service))["action"][1].endswith('" ' + "1"*64)
    service["bootstrap_selection"]["path"] = r"C:\other\bootstrap-admission-test.json"
    with pytest.raises(DraftConflict):
        services.unit_bytes(service)


@pytest.mark.parametrize("root", [r"\\other\share\forge", r"C:\%HOME%\Forge", "C:\\forge\n", r"C:\a\..\b", "local"])
def test_fixed_paths_only(root):
    with pytest.raises(ValueError):
        tasks.plan(LABEL, root, PYTHON, SID, 482)


def test_supervisor_keeps_platform_support_without_desktop_entry_points():
    files = services.supervisor_source_files()
    assert len(files) <= 256
    assert "launchkit/windows_user_service.py" in files and "launchkit/windows_private_storage.py" in files
    assert "launchkit/windows_launcher.py" not in files and "launchkit/source_colony.py" not in files
    assert all("\\" not in name for name in files)


class Missing(Exception):
    hresult = -2147024894


class Folder:
    def __init__(self):
        self.task = None
        self.runs = []
        self.calls = []
        self.denied = False
        self.definition = Obj(RegistrationInfo=Obj(), Principal=Obj(), Settings=Obj(),
            Actions=Obj(Create=lambda kind: self.action), Triggers=Obj(Create=lambda kind: self.trigger), XmlText=XML)
        self.action, self.trigger = Obj(), Obj()

    def GetTask(self, label):
        if self.denied:
            raise PermissionError
        if self.task is None:
            raise Missing
        return self.task

    def RegisterTaskDefinition(self, label, definition, flags, sid, password, logon):
        assert (label, flags, sid, password, logon) == (LABEL, 2, SID, "", 3)
        assert definition.Principal.RunLevel == 0
        assert definition.Principal.UserId == self.trigger.UserId == SID
        assert definition.Settings.MultipleInstances == 2
        assert not definition.Settings.Enabled
        assert not definition.Settings.AllowHardTerminate
        assert self.action.Path == PYTHON
        self.calls.append("register")
        self.task = Obj(Path="\\" + label, Definition=Obj(XmlText=XML), Enabled=False, State=3,
            GetInstances=lambda _: Obj(Count=len(self.runs), Item=lambda i: self.runs[i-1]), Run=self.run)
        return self.task

    def run(self, args):
        self.calls.append("run")
        self.runs.append(Obj(Path=self.task.Path, EnginePID=123, InstanceGuid="{"+INSTANCE+"}"))
        self.task.State = 4


@pytest.fixture
def folder(monkeypatch):
    folder = Folder()
    fake = Obj(GetFolder=lambda _: folder, NewTask=lambda _: folder.definition)
    monkeypatch.setattr(tasks, "_scheduler", lambda: nullcontext(fake))
    monkeypatch.setattr(storage, "user_sid", lambda: SID)
    monkeypatch.setattr(events, "signal_stop", lambda *args: folder.calls.append(args))
    return folder


def test_observe_never_installs_or_retries(service, folder):
    assert services.manager_stopped(tasks._operate(service, "observe"))
    assert services.manager_stopped(tasks._operate(service, "stop"))
    folder.denied = True
    with pytest.raises(PermissionError):
        tasks._operate(service, "start")
    assert not folder.calls


def test_start_and_stop_one_instance(service, folder):
    assert tasks._operate(service, "start")["scheduler_instance"] == INSTANCE
    assert tasks._operate(service, "start")["pid"] == 123
    stopping = tasks._operate(service, "stop")
    assert not folder.task.Enabled
    assert not services.manager_stopped(stopping)
    assert folder.calls == ["register", "run", (LABEL, INSTANCE, 123)]
    folder.runs.clear()
    assert not services.manager_stopped(tasks._operate(service, "observe"))
    folder.task.State = 1
    assert services.manager_stopped(tasks._operate(service, "observe"))


@pytest.mark.parametrize("verb", ["stop", "drain"])
def test_never_signal_replacement(service, folder, verb):
    tasks._operate(service, "start")
    folder.task.Enabled = verb == "stop"
    with pytest.raises(DraftConflict):
        tasks._operate(service, verb, (123, str(uuid.uuid4())))
    assert folder.task.Enabled == (verb == "stop")
    assert folder.calls == ["register", "run"]


@pytest.mark.parametrize("verb", ["observe", "start", "stop"])
def test_reject_modified_action(service, folder, verb):
    tasks._operate(service, "start")
    folder.task.Definition.XmlText = XML.replace("<Exec/>", "<Exec/><Exec/>")
    with pytest.raises(DraftConflict):
        tasks._operate(service, verb)
    assert folder.task.Enabled and folder.calls == ["register", "run"]


def test_identity_and_duplicate_instances(service, folder):
    with pytest.raises(DraftConflict):
        tasks._operate(dict(service, domain="S-1-5-222"), "start")
    tasks._operate(service, "start")
    folder.runs *= 2
    with pytest.raises(DraftConflict):
        tasks._operate(service, "observe")


async def test_cancel_twice_waits_for_pending_mutation(monkeypatch, service):
    started, release = threading.Event(), threading.Event()

    def operation(*args):
        started.set()
        assert release.wait(5)
        return {}

    monkeypatch.setattr(tasks, "_operate", operation)
    task = asyncio.create_task(tasks.operate(service, "start", timeout=10))
    assert await asyncio.to_thread(started.wait, 2)
    try:
        for _ in range(2):
            task.cancel()
            await asyncio.sleep(0)
            assert not task.done()
    finally:
        release.set()
    with pytest.raises(asyncio.CancelledError):
        await task


@pytest.mark.parametrize("changed", [True, False])
async def test_supervisor_stop_during_registration(service, folder, changed, monkeypatch):
    observation = tasks._operate(service, "start")
    stop, ready = asyncio.Event(), asyncio.Event()
    closed = []

    @contextmanager
    def event(*args):
        assert args == (LABEL, INSTANCE, 123)
        try:
            yield lambda: True
        finally:
            closed.append(1)

    monkeypatch.setattr(events, "create_stop_event", event)
    if changed:
        folder.task.Enabled = False
    await tasks.watch_stop(service, observation, stop, ready)
    assert closed == [1] and ready.is_set() and stop.is_set()


async def test_gate_no_automatic_start(monkeypatch):
    monkeypatch.setattr(services, "sys", Obj(platform="win32"))
    assert (await services.UserServiceManager().capability())["available"] is False


def test_pid_reuse_cannot_authorize_the_new_service_lifetime(service, folder):
    observation = tasks._operate(service, "start")
    receipt = {"service_supervisor_pid": 123, "service_instance_id": INSTANCE}
    assert services._matches_supervisor(service, receipt, observation)
    folder.runs[0].InstanceGuid = str(uuid.uuid4())
    assert not services._matches_supervisor(service, receipt, tasks._operate(service, "observe"))


async def test_manager_keeps_exact_drain_identity(service, folder, monkeypatch):
    tasks._operate(service, "start")

    def signal(*args):
        assert args == (LABEL, INSTANCE, 123)
        folder.runs.clear()
        folder.task.State = 1

    monkeypatch.setattr(events, "signal_stop", signal)
    result = await tasks.operate(service, "stop", timeout=5)
    assert services.manager_stopped(result)
    assert (result["draining_pid"], result["draining_instance"]) == (123, INSTANCE)


@pytest.mark.parametrize("change", ["enabled", "unavailable", "different", "enabled-on-read"])
def test_start_requires_disabled_registration_and_readback(monkeypatch, service, folder, change):
    register = folder.RegisterTaskDefinition
    registered = []

    def create(*args):
        task = register(*args)
        registered.append(task)
        if change == "enabled":
            task.Enabled = True
        elif change == "unavailable":
            folder.denied = True
        elif change == "different":
            folder.task = Obj(**vars(task))
            folder.task.Definition = Obj(XmlText=XML.replace("<Exec/>", "<Exec/><Exec/>"))
        else:
            folder.task = Obj(**vars(task))
            folder.task.Enabled = True
        return task

    monkeypatch.setattr(folder, "RegisterTaskDefinition", create)
    with pytest.raises(PermissionError if change == "unavailable" else DraftConflict):
        tasks._operate(service, "start")
    assert folder.calls == ["register"]
    if change != "enabled":
        assert not registered[0].Enabled


async def test_saved_task_cannot_bypass_native_validation(service, monkeypatch, tmp_path):
    interpreter = tmp_path / "python.exe"
    interpreter.touch()
    service["interpreter"] = str(interpreter)
    monkeypatch.setattr(tasks, "operate", lambda *a, **kw: pytest.fail("unexpected task activation"))
    with pytest.raises(DraftConflict, match="native validation"):
        await services.UserServiceManager().start(service)
