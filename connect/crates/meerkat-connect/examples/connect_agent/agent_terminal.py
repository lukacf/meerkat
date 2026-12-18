"""Drive a local terminal without supplying model responses."""
import contextlib
import os
import pty
import select
import signal
import subprocess
import time

CONNECT = b"connect > "


@contextlib.contextmanager
def terminal(args, root, env, *, expect_failure=False, expect_exit=False, timeout=60, private=False):
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(args, stdin=slave, stdout=slave, stderr=slave,
                              start_new_session=True, cwd=root, env=env) as child:
            def exchange(line=None, expected=CONNECT):
                if line is not None:
                    data = (line + "\n").encode()
                    if os.write(master, data) != len(data):
                        raise OSError("Short terminal write")
                output = bytearray()
                deadline = time.monotonic() + timeout
                while not output.endswith(expected):
                    if child.poll() is not None:
                        raise AssertionError("Terminal closed before expected prompt" if private else output)
                    remaining = deadline - time.monotonic()
                    if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
                        raise TimeoutError(f"Missing {expected!r}" if private else f"Missing {expected!r} after {output!r}")
                    chunk = os.read(master, 16384)
                    if not chunk:
                        raise EOFError("Terminal closed during review")
                    output.extend(chunk)
                    if output.endswith(CONNECT) and not output.endswith(expected):
                        raise AssertionError(f"Expected {expected!r}" if private else f"Expected {expected!r}, received {output!r}")
                return output.decode()

            try:
                exchange()
                yield exchange
                if not (expect_failure or expect_exit):
                    os.write(master, b"/quit\n")
                code = child.wait(timeout=30)
                if expect_failure:
                    assert code == 1, code
                elif code:
                    os.set_blocking(master, False)
                    raise AssertionError(code if private else (code, os.read(master, 65536)))
            finally:
                if child.poll() is None:
                    os.killpg(child.pid, signal.SIGKILL)
                    child.wait()
    finally:
        os.close(master)
        os.close(slave)
