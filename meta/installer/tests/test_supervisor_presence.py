"""Both background and interactive cleanup need positive evidence of absence."""
import ctypes
import os
import subprocess
import sys
from types import SimpleNamespace

import pytest

from launchkit import deployment_service as service
from launchkit.deployment_service import ProcessPresence
from launchkit.projects import DraftConflict


def test_read_only_observation_tracks_owned_child_until_exit():
    # Run on the native host. The observer must leave the waiting child alive.
    with subprocess.Popen([sys.executable, "-I", "-c", "input()"], stdin=subprocess.PIPE) as child:
        try:
            assert service.supervisor_presence(child.pid) is ProcessPresence.PRESENT
            assert not service.service_process_absent(child.pid)
            assert child.poll() is None
        finally:
            child.communicate(b"\n", timeout=10)
        assert child.returncode == 0
        pid = child.pid
    # A Windows process can remain in the snapshot until its last handle closes.
    del child
    assert service.service_process_absent(pid)


@pytest.mark.parametrize("pid", [None, True, 0, -1, "123", 2**32, 2**100])
def test_invalid_pid_never_establishes_absence(pid):
    assert service.supervisor_presence(pid) is ProcessPresence.UNKNOWN
    assert not service.service_process_absent(pid)


def windows_observer(monkeypatch, query):
    # Simulate only the Win32 enumeration call. No signal API is available.
    monkeypatch.setattr(service, "os", SimpleNamespace(name="nt", getpid=lambda: 77))
    monkeypatch.setattr(ctypes, "WinDLL", lambda _: SimpleNamespace(K32EnumProcesses=query), raising=False)


def test_windows_full_buffer_is_retried_before_deciding(monkeypatch):
    sizes = []

    def query(entries, capacity, used):
        sizes.append(capacity)
        entries[0] = 77
        if len(sizes) == 1:
            used._obj.value = capacity
        else:
            entries[1] = 42
            used._obj.value = 8
        return 1

    windows_observer(monkeypatch, query)
    assert service.supervisor_presence(42) is ProcessPresence.PRESENT
    assert sizes == [4096, 8192]
    assert service.supervisor_presence(43) is ProcessPresence.ABSENT


@pytest.mark.parametrize("outcome", ["failed", "full", "oversize", "partial", "empty", "missing-self", "error"])
def test_windows_uncertain_snapshot_preserves_custody(monkeypatch, outcome):
    def query(entries, capacity, used):
        if outcome == "error":
            raise ProcessLookupError()
        entries[0] = 99 if outcome == "missing-self" else 77
        used._obj.value = {"full": capacity, "oversize": capacity + 4, "partial": 5, "empty": 0}.get(outcome, 4)
        return int(outcome != "failed")

    windows_observer(monkeypatch, query)
    assert service.supervisor_presence(42) is ProcessPresence.UNKNOWN
    assert not service.service_process_absent(42)


@pytest.mark.parametrize("presence", list(ProcessPresence))
def test_cleanup_paths_share_one_observation(monkeypatch, presence):
    from launchkit.deployment import DeploymentService

    observed = []

    def observe(pid):
        observed.append(pid)
        return presence

    monkeypatch.setattr(service, "supervisor_presence", observe)
    check = DeploymentService._require_cleanup_supervisor_absent
    check({"interactive_cleanup": {"boundary": "worker-not-admitted"}})
    assert not observed
    receipt = {"interactive_cleanup": {"supervisor_pid": 42}}
    assert service.service_process_absent(42) is (presence is ProcessPresence.ABSENT)
    if presence is ProcessPresence.ABSENT:
        check(receipt)
    else:
        reason = "could not be observed" if presence is ProcessPresence.UNKNOWN else "has not confirmed absence"
        with pytest.raises(DraftConflict, match=reason):
            check(receipt)
    assert observed == [42, 42]
