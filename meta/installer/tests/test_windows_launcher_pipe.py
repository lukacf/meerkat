"""Win32 message pipe contracts. Run with --noconftest on Windows to omit the Unix sandbox probe."""

from contextlib import closing, nullcontext
import ctypes
import os
import sys
from unittest.mock import Mock
import uuid

import pytest

from launchkit import windows_launcher_pipe as pipe


NAME = r"\\.\pipe\meerkat-forge-test"
HANDLE = 0x123456789


@pytest.fixture
def api(monkeypatch):
    kernel = Mock()
    kernel.CreateNamedPipeW.return_value = kernel.CreateFileW.return_value = HANDLE
    kernel.ConnectNamedPipe.return_value = kernel.ReadFile.return_value = False
    kernel.attributes = object()
    monkeypatch.setattr(pipe, "_kernel", lambda: kernel)
    monkeypatch.setattr(pipe.storage, "private_attributes", Mock(return_value=nullcontext(kernel.attributes)))
    monkeypatch.setattr(pipe.storage, "verify_handle_owner", Mock())
    monkeypatch.setattr(ctypes, "get_last_error", lambda: kernel.error, raising=False)

    def win_error(code):
        error = FileNotFoundError() if code in (2, 3) else OSError()
        error.winerror = code
        return error

    monkeypatch.setattr(ctypes, "WinError", win_error, raising=False)
    return kernel


def test_local_private_single_server_and_anonymous_client(api):
    with closing(pipe.listen(NAME)), closing(pipe.connect(NAME)):
        pipe.storage.private_attributes.assert_called_once_with(directory=False)
        api.CreateNamedPipeW.assert_called_once_with(NAME, 0x80003, 15, 1, 32, 32, 0, api.attributes)
        api.CreateFileW.assert_called_once_with(NAME, 0xC0000000, 0, None, 3, 0x100000, None)
        pipe.storage.verify_handle_owner.assert_called_once_with(HANDLE)
        handle, mode, limit, timeout = api.SetNamedPipeHandleState.call_args.args
        assert (handle, mode._obj.value, limit, timeout) == (HANDLE, 3, None, None)
    assert api.CloseHandle.call_count == 2
    for name in (r"\\host\pipe\forge", "file", NAME + "\0tail", NAME + r"\other"):
        for open_pipe in (pipe.listen, pipe.connect):
            with pytest.raises(ValueError):
                open_pipe(name)
    assert api.CreateNamedPipeW.call_count == api.CreateFileW.call_count == 1


def test_only_missing_pipe_is_absence(api):
    api.CreateNamedPipeW.return_value = api.CreateFileW.return_value = pipe._INVALID_HANDLE
    api.error = 2
    with pytest.raises(FileNotFoundError):
        pipe.connect(NAME)
    for api.error in (3, 5, 231):
        with pytest.raises(OSError) as failure:
            pipe.connect(NAME)
        assert not isinstance(failure.value, FileNotFoundError)
        if api.error == 231:
            assert failure.value.winerror == 231
    with pytest.raises(OSError):
        pipe.listen(NAME)
    api.CloseHandle.assert_not_called()


def test_unverified_or_blocking_client_is_closed(api):
    for error in (ValueError(), FileNotFoundError()):
        pipe.storage.verify_handle_owner.side_effect = error
        with pytest.raises((ValueError, OSError)) as failure:
            pipe.connect(NAME)
        assert not isinstance(failure.value, FileNotFoundError)
    api.SetNamedPipeHandleState.assert_not_called()
    pipe.storage.verify_handle_owner.side_effect = None
    api.SetNamedPipeHandleState.return_value = False
    api.error = 5
    with pytest.raises(OSError):
        pipe.connect(NAME)
    assert api.CloseHandle.call_count == 3
    api.WriteFile.assert_not_called()


def test_nowait_listen_disconnect_and_reuse(api):
    server = pipe.listen(NAME)
    api.ConnectNamedPipe.return_value = True
    assert not server.connected()
    api.ConnectNamedPipe.return_value = False
    api.error = 536
    assert not server.connected()
    api.error = 232
    assert not server.connected()
    api.DisconnectNamedPipe.assert_called_once_with(HANDLE)
    api.error = 535
    assert server.connected()
    server.reset()
    assert api.DisconnectNamedPipe.call_count == 2
    api.error = 5
    with pytest.raises(OSError):
        server.connected()
    server.close()
    server.close()
    api.CloseHandle.assert_called_once_with(HANDLE)


def test_message_size_empty_queue_and_peer_close(api):
    client = pipe.connect(NAME)
    api.error = 232
    assert client.read() is None
    api.error = 234
    with pytest.raises(ValueError):
        client.read()
    for api.error in (109, 233):
        with pytest.raises(BrokenPipeError):
            client.read()

    def transfer(handle, data, length, count, overlapped):
        assert (handle, length, overlapped) == (HANDLE, 32, None)
        if isinstance(data, bytes):
            assert data == message
        else:
            data.raw = message
        count._obj.value = 32
        return True

    message = b"\0r" * 16
    api.ReadFile.side_effect = transfer
    assert client.read() == message
    with pytest.raises(ValueError):
        client.write(message + b"x")
    api.WriteFile.assert_not_called()
    with pytest.raises(OSError, match="short"):
        client.write(message)
    api.WriteFile.side_effect = transfer
    client.write(message)
    api.WriteFile.side_effect = None
    api.WriteFile.return_value = False
    api.error = 232
    with pytest.raises(BrokenPipeError):
        client.write(message)


@pytest.mark.skipif(sys.platform != "win32", reason="requires native Windows pipes")
def test_windows_private_round_trip_and_reconnect():
    name = f"{NAME}-{uuid.uuid4().hex}"
    with closing(pipe.listen(name)) as server:
        with pytest.raises(OSError):
            pipe.listen(name)
        for _ in range(2):
            assert not server.connected()
            with closing(pipe.connect(name)) as client:
                assert not os.get_handle_inheritable(server._handle)
                assert not os.get_handle_inheritable(client._handle)
                with pytest.raises(OSError) as busy:
                    pipe.connect(name)
                assert busy.value.winerror == 231
                assert server.connected()
                assert server.read() is client.read() is None
                client.write(b"reopen")
                assert server.read() == b"reopen"
                server.write(b"1")
                assert client.read() == b"1"
            with pytest.raises(BrokenPipeError):
                server.read()
            server.reset()
    with pytest.raises(FileNotFoundError):
        pipe.connect(name)
