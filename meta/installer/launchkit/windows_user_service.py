"""User-scoped Task Scheduler adapter for an approved, frozen Forge service.

Registration only occurs in start. Reading an option, observation or receipt
must never create, replace or enable a task. Keep this adapter unavailable to
setup until the packaged interpreter and native lifetime checks are qualified.
"""
from __future__ import annotations

import asyncio
from contextlib import contextmanager
import json
from pathlib import PureWindowsPath
import re
import subprocess
import uuid
import xml.etree.ElementTree as ET

from .projects import DraftConflict

MANAGER = "windows-task-scheduler"
_TASK_CREATE = 2
_INTERACTIVE_TOKEN = 3
_LOGON = 9
_EXEC = 0
_IGNORE_NEW = 2
_DISABLED, _QUEUED, _READY, _RUNNING = 1, 2, 3, 4
_MISSING = 0x80070002
_NAMESPACE = "{http://schemas.microsoft.com/windows/2004/02/mit/task}"


def _local(value):
    path = PureWindowsPath(value)
    if (not path.is_absolute() or not re.fullmatch("[A-Za-z]:", path.drive)
            or ".." in path.parts or str(path) != value or len(value) > 2000
            or any(ord(c) < 32 or c in '"%' for c in value)):
        raise ValueError("The background task needs a fixed local path.")
    return path


def plan(label, directory, interpreter, sid, timeout):
    root = _local(directory)
    _local(interpreter)
    if not re.fullmatch(r"S-1-[0-9]+(?:-[0-9]+)+", sid):
        raise ValueError("The Windows user could not be identified.")
    return {"manager": MANAGER, "manager_executable": "Schedule.Service",
            "label": label, "domain": sid, "unit_path": str(root / "service-task.json"),
            "receipt_directory": directory, "interpreter": interpreter,
            "stop_timeout_seconds": timeout,
            "persistence": "Runs as you after sign-in and survives closing Forge. Sign-out ends the session.",
            "host_runtime_dependency": "Keep Forge's admitted Python environment and Windows service components installed."}


def _action(service):
    root = _local(service["receipt_directory"])
    executable = _local(service["interpreter"])
    args = ["-I", str(root / "service-host" / "launcher.py"), str(root)]
    if "bootstrap_selection" in service:
        pin = service["bootstrap_selection"]
        path = _local(pin["path"])
        if (path.parent != root or not path.name.startswith("bootstrap-admission-")
                or not re.fullmatch("[a-f0-9]{64}", pin["sha256"])):
            raise DraftConflict("The task needs its original Restore admission.")
        args.extend((str(path), pin["sha256"]))
    return str(executable), subprocess.list2cmdline(args), str(root)


def unit_bytes(service):
    """Bind the private receipt to the fixed renderer, action and shutdown budget."""
    return json.dumps({"format": "forge-user-task-v1", "label": service["label"],
        "sid": service["domain"], "action": _action(service),
        "stop_timeout_seconds": service["stop_timeout_seconds"]},
        sort_keys=True, separators=(",", ":")).encode()


def _definition(scheduler, service):
    definition = scheduler.NewTask(0)
    definition.RegistrationInfo.URI = "\\" + service["label"]
    principal = definition.Principal
    principal.UserId = service["domain"]
    principal.LogonType = _INTERACTIVE_TOKEN
    principal.RunLevel = 0
    settings = definition.Settings
    # Install disabled. Only an explicit start after exact readback may enable it.
    settings.Enabled = False
    settings.AllowDemandStart = True
    settings.AllowHardTerminate = False
    settings.MultipleInstances = _IGNORE_NEW
    settings.ExecutionTimeLimit = "PT0S"
    settings.DisallowStartIfOnBatteries = False
    settings.StopIfGoingOnBatteries = False
    trigger = definition.Triggers.Create(_LOGON)
    trigger.UserId = service["domain"]
    trigger.Enabled = True
    action = definition.Actions.Create(_EXEC)
    action.Path, action.Arguments, action.WorkingDirectory = _action(service)
    return definition


def _shape(text):
    # Compare every element/attribute, including extra actions, opaque data,
    # triggers and principal. Only Enabled on Settings changes on explicit stop.
    if len(text) > 128 * 1024 or "<!" in text:
        raise DraftConflict("Unexpected scheduled service definition.")
    root = ET.fromstring(text)
    if root.tag != _NAMESPACE + "Task":
        raise DraftConflict("Unexpected scheduled service root.")
    enabled = root.findall(_NAMESPACE + "Settings/" + _NAMESPACE + "Enabled")
    if enabled:
        if len(enabled) != 1 or enabled[0].text not in ("true", "false") or enabled[0].attrib or len(enabled[0]):
            raise DraftConflict("Unexpected scheduled service state.")
        root.find(_NAMESPACE + "Settings").remove(enabled[0])

    def node(element):
        text = element.text or ""
        return (element.tag, sorted(element.attrib.items()), text if text.strip() else "",
                tuple(node(child) for child in element))
    return node(root)


def _checked(task, service, definition):
    if (task.Path != "\\" + service["label"] or
            _shape(task.Definition.XmlText) != _shape(definition.XmlText)):
        raise DraftConflict("The scheduled service definition differs from the admitted deployment.")
    return task


def _observation(task):
    if task is None:
        return {"loaded": False, "state": "stopped", "pid": None}
    runs = task.GetInstances(0)
    count = runs.Count
    if count == 1:
        running = runs.Item(1)
        pid = running.EnginePID
        # The worker also compares this PID with its own before registration.
        # An intermediary engine or redirector must fail that check.
        if running.Path != task.Path or type(pid) is not int or not 0 < pid <= 0xffffffff:
            raise DraftConflict("Cannot establish the scheduled service instance.")
        return {"loaded": True, "state": "running", "pid": pid,
                "scheduler_instance": str(uuid.UUID(running.InstanceGuid)), "enabled": bool(task.Enabled)}
    if count != 0:
        raise DraftConflict("The scheduler reported multiple service instances.")
    state = task.State
    if state == _DISABLED and not task.Enabled:
        return {"loaded": True, "state": "stopped", "pid": None}
    if state not in (_READY, _QUEUED, _RUNNING):
        raise DraftConflict("The scheduled service state is uncertain.")
    return {"loaded": True, "state": "waiting", "pid": None}


@contextmanager
def _scheduler():
    # COM objects never leave their apartment. No remote scheduler or credentials.
    try:
        import pythoncom
        from win32com.client.dynamic import Dispatch
    except ImportError:
        raise RuntimeError("The Windows scheduler component is unavailable.") from None
    pythoncom.CoInitializeEx(pythoncom.COINIT_MULTITHREADED)
    try:
        scheduler = Dispatch("Schedule.Service")
        scheduler.Connect()
        yield scheduler
    except pythoncom.com_error:
        raise RuntimeError("Windows could not confirm the scheduled service operation.") from None
    finally:
        pythoncom.CoUninitialize()


def _operate(service, verb, expected=None):
    from .windows_launcher_storage import user_sid
    from .windows_service_stop import signal_stop
    label = service["label"]
    identity = label.removeprefix("ai.mobkit.launch.")
    if (label != "ai.mobkit.launch." + str(uuid.UUID(identity))
            or service["manager"] != MANAGER or service["domain"] != user_sid()):
        raise DraftConflict("The task belongs to another deployment or account.")
    with _scheduler() as scheduler:
        folder = scheduler.GetFolder("\\")
        definition = _definition(scheduler, service)
        try:
            task = folder.GetTask(label)
        except Exception as error:
            if getattr(error, "hresult", 0) & 0xffffffff != _MISSING:
                raise
            task = None
        if task is not None:
            _checked(task, service, definition)
        if verb == "observe":
            return _observation(task)
        if verb == "start":
            if task is None:
                task = folder.RegisterTaskDefinition(label, definition, _TASK_CREATE,
                    service["domain"], "", _INTERACTIVE_TOKEN)
                _checked(task, service, definition)
                if task.Enabled:
                    raise DraftConflict("Windows did not register the scheduled service disabled.")
                # Confirm the stored definition independently before enabling it.
                task = _checked(folder.GetTask(label), service, definition)
                if task.Enabled:
                    raise DraftConflict("The scheduled service was enabled during registration.")
            if not task.Enabled:
                task.Enabled = True
            task = _checked(folder.GetTask(label), service, definition)
            if not task.Enabled:
                raise DraftConflict("The scheduled service is disabled.")
            if task.State == _READY and task.GetInstances(0).Count == 0:
                task.Run("")
            return _observation(_checked(folder.GetTask(label), service, definition))
        if verb not in ("stop", "drain"):
            raise ValueError("Unknown service operation.")
        if task is None:
            return _observation(None)
        if expected is not None:
            _same_instance(_observation(task), expected)
        if verb == "stop" and task.Enabled:
            task.Enabled = False
        task = _checked(folder.GetTask(label), service, definition)
        if task.Enabled:
            raise DraftConflict("The scheduled service is still enabled.")
        observed = _observation(task)
        if expected is not None:
            _same_instance(observed, expected)
        if observed["pid"]:
            try:
                signal_stop(label, observed["scheduler_instance"], observed["pid"])
            except FileNotFoundError:
                # Registration can race an early stop. Keep the same lifetime
                # under observation until it has either created the event or exited.
                pass
        return observed


def _same_instance(observation, expected):
    if observation.get("pid") and (observation["pid"], observation["scheduler_instance"]) != expected:
        raise DraftConflict("The scheduler changed service instances while stopping.")


async def operate(service, verb, *, timeout, expected=None):
    from .meta_host_startup import _joined_filesystem

    async def call(operation):
        # Keep the deployment lock until the exact scheduler call has returned,
        # including on repeated cancellation. Never replay an ambiguous launch.
        result, cancelled = await _joined_filesystem(_operate, service, operation, expected)
        if cancelled:
            raise asyncio.CancelledError
        return result

    deadline = asyncio.get_running_loop().time() + timeout
    current = await call(verb)
    if verb == "stop":
        while current["state"] != "stopped":
            if current.get("pid"):
                expected = (current["pid"], current["scheduler_instance"])
            if asyncio.get_running_loop().time() >= deadline:
                raise TimeoutError("The Windows supervisor did not finish stopping.")
            await asyncio.sleep(0.2)
            current = await call("drain")
        if expected is not None:
            current = {**current, "draining_pid": expected[0], "draining_instance": expected[1]}
    return current


def write_snapshot(directory, files, unit, content):
    from .windows_private_storage import hold_private_directory, create_private
    # Keep a partial snapshot for inspection on failure. Never adopt or
    # overwrite a previous installation or change its access rules.
    with hold_private_directory(directory):
        with hold_private_directory(directory / "service-host", create=True, exclusive=True) as host:
            for name, payload in files.items():
                target = host / name
                with hold_private_directory(target.parent, create=True):
                    create_private(target, payload)
        create_private(unit, content)


async def watch_stop(service, observation, stop, ready):
    from .windows_service_stop import create_stop_event
    try:
        with create_stop_event(service["label"], observation["scheduler_instance"], observation["pid"]) as poll:
            # Close the interval between observing the task and publishing the
            # stop event. A disable in that interval must prevent child launch.
            current = await operate(service, "observe", timeout=60)
            if (not current.get("enabled") or current.get("pid") != observation["pid"]
                    or current.get("scheduler_instance") != observation["scheduler_instance"]):
                return
            ready.set()
            while not stop.is_set() and not poll():
                await asyncio.sleep(0.1)
    finally:
        stop.set()
        ready.set()
