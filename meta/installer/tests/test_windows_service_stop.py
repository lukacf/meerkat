"""Offline Windows stop-event contracts. No worker or scheduler required."""
import ctypes as c
import re
from unittest.mock import Mock

import pytest

from launchkit import windows_service_stop as stop


LABEL = "ai.mobkit.launch.2ecfb2fe-63d5-461f-a241-9a01a853e153"
INSTANCE = "a43c49a6-77d2-4d9d-ba7a-68c4b87d2878"
TARGET = (LABEL, INSTANCE, 1234)
SID = "S-1-5-21-101-102-103-1001"


@pytest.fixture
def api(monkeypatch):
    api = Mock()
    monkeypatch.setattr(stop, "_kernel", lambda: api)
    monkeypatch.setattr(stop.storage, "_api", lambda: api)
    monkeypatch.setattr(stop.storage, "user_sid", lambda: api.user)
    monkeypatch.setattr(stop.storage, "_sid_text", lambda sid: api.owner)
    monkeypatch.setattr(c, "set_last_error", lambda value: setattr(api, "error", value), raising=False)
    monkeypatch.setattr(c, "get_last_error", lambda: api.error, raising=False)
    monkeypatch.setattr(c, "WinError", lambda code: FileNotFoundError() if code == 2
                        else OSError(f"Windows error {code}"), raising=False)
    api.user = api.owner = SID
    api.error = 5
    api.creation_error = 0
    api.signaled = False

    def convert(sddl, revision, descriptor, size):
        assert sddl == f"O:{SID}D:P(A;;GA;;;{SID})"
        descriptor._obj.value = 100
        return True

    def security(handle, kind, requested, owner, group, acl, sacl, descriptor):
        assert handle == 22 and kind == 6 and requested == 1
        owner._obj.value = 101
        descriptor._obj.value = 102
        return 0

    def create(attributes, manual_reset, initial_state, name):
        assert attributes.contents.lpSecurityDescriptor == 100
        assert not attributes.contents.bInheritHandle
        assert manual_reset and not initial_state
        assert api.error == 0
        api.error = api.creation_error
        return 11

    def poll(handle, timeout):
        assert handle == 11 and timeout == 0
        return 0 if api.signaled else 258

    def signal(handle):
        assert handle == 22
        api.signaled = True
        return True

    api.ConvertStringSecurityDescriptorToSecurityDescriptorW.side_effect = convert
    api.GetSecurityInfo.side_effect = security
    api.CreateEventW.side_effect = create
    api.OpenEventW.return_value = 22
    api.WaitForSingleObject.side_effect = poll
    api.SetEvent.side_effect = signal
    return api


def test_registered_worker_polls_a_latched_private_event(api):
    with stop.create_stop_event(*TARGET) as poll:
        name = api.CreateEventW.call_args.args[-1]
        assert re.fullmatch(r"Global\\Meerkat-Forge-Stop-[a-f0-9]{64}", name)
        assert poll() is False
        stop.signal_stop(*TARGET)
        api.OpenEventW.assert_called_once_with(0x20002, False, name)
        api.CloseHandle.assert_called_once_with(22)
        assert poll() is True and poll() is True
    api.CloseHandle.assert_called_with(11)
    assert api.LocalFree.call_count == 2
    with pytest.raises(ValueError, match="closed"):
        poll()
    assert api.WaitForSingleObject.call_count == 3


def test_events_are_specific_to_account_deployment_instance_and_worker(api):
    names = {stop._name(*TARGET), stop._name(LABEL[:-1] + "4", INSTANCE, 1234),
             stop._name(LABEL, INSTANCE[:-1] + "9", 1234), stop._name(LABEL, INSTANCE, 1235)}
    api.user = SID + "1"
    names.add(stop._name(*TARGET))
    assert len(names) == 5


@pytest.mark.parametrize("label,instance,pid", [
    (None, INSTANCE, 1), ("other." + INSTANCE, INSTANCE, 1), (LABEL.upper(), INSTANCE, 1),
    (LABEL[:-1], INSTANCE, 1), (LABEL, INSTANCE.upper(), 1), (LABEL, "{" + INSTANCE + "}", 1),
    (LABEL, None, 1), (LABEL, INSTANCE, True), (LABEL, INSTANCE, 0), (LABEL, INSTANCE, -1),
    (LABEL, INSTANCE, 2**32), (LABEL, INSTANCE, "1234"),
])
def test_invalid_targets_never_reach_windows(api, label, instance, pid):
    with pytest.raises(ValueError):
        stop.signal_stop(label, instance, pid)
    with pytest.raises(ValueError):
        with stop.create_stop_event(label, instance, pid):
            pytest.fail("invalid registration")
    api.OpenEventW.assert_not_called()
    api.CreateEventW.assert_not_called()


def test_registration_collision_never_adopts_or_resets_a_handle(api):
    api.creation_error = 183
    with pytest.raises(FileExistsError):
        with stop.create_stop_event(*TARGET):
            pytest.fail("existing event adopted")
    api.CloseHandle.assert_called_once_with(11)
    api.ResetEvent.assert_not_called()
    api.SetEvent.assert_not_called()


@pytest.mark.parametrize("error", [0xFFFFFFFF, 128])
def test_poll_error_closes_worker_handle(api, error):
    api.WaitForSingleObject.side_effect = None
    api.WaitForSingleObject.return_value = error
    with pytest.raises(OSError):
        with stop.create_stop_event(*TARGET) as poll:
            poll()
    api.CloseHandle.assert_called_once_with(11)


@pytest.mark.parametrize("code", [2, 5])
def test_signal_never_creates_an_absent_or_denied_event(api, code):
    api.OpenEventW.return_value = None
    api.error = code
    with pytest.raises(OSError) as caught:
        stop.signal_stop(*TARGET)
    assert isinstance(caught.value, FileNotFoundError) == (code == 2)
    api.CreateEventW.assert_not_called()
    api.SetEvent.assert_not_called()
    api.CloseHandle.assert_not_called()


def test_unexpected_owner_is_refused_and_handle_released(api):
    api.owner = "S-1-5-18"
    with pytest.raises(ValueError, match="owner"):
        stop.signal_stop(*TARGET)
    api.SetEvent.assert_not_called()
    api.CloseHandle.assert_called_once_with(22)
    api.LocalFree.assert_called_once()


@pytest.mark.parametrize("operation", ["GetSecurityInfo", "SetEvent", "CloseHandle"])
def test_post_open_failure_never_reports_missing_registration(api, operation):
    function = getattr(api, operation)
    function.side_effect = None
    function.return_value = 2 if operation == "GetSecurityInfo" else False
    api.error = 2
    with pytest.raises(OSError) as caught:
        stop.signal_stop(*TARGET)
    assert not isinstance(caught.value, FileNotFoundError)
    api.CloseHandle.assert_called_once_with(22)


def test_missing_windows_dependency_is_not_a_missing_registration(api, monkeypatch):
    monkeypatch.setattr(stop, "_kernel", Mock(side_effect=FileNotFoundError()))
    with pytest.raises(OSError) as caught:
        stop.signal_stop(*TARGET)
    assert not isinstance(caught.value, FileNotFoundError)
    api.OpenEventW.assert_not_called()


def test_registration_failure_releases_security_descriptor_without_waiting(api):
    def failure(*args):
        api.error = 5
        return None

    api.CreateEventW.side_effect = failure
    with pytest.raises(OSError, match="Windows error 5"):
        with stop.create_stop_event(*TARGET):
            pytest.fail("no registration")
    api.LocalFree.assert_called_once()
    api.WaitForSingleObject.assert_not_called()
    api.CloseHandle.assert_not_called()
