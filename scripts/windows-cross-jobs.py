#!/usr/bin/env python3
"""Give one Windows Cargo build more jobs once the high-memory crates finish."""

import json
import os
import subprocess
import sys
import time
from pathlib import Path

# These rustc processes can each hold 10-13 GiB. Cargo may start a dependent
# while its dependency still has code generation running, so wait for each
# actual library artifact, not a dependent's start or a metadata file.
HEAVY = frozenset({"meerkat_machine_schema", "meerkat_runtime", "meerkat_mob"})


def completed_library(line):
    try:
        event = json.loads(line)
    except (ValueError, UnicodeError):
        return None
    if not isinstance(event, dict) or event.get("reason") != "compiler-artifact":
        return None
    target = event["target"]
    if "lib" in target["kind"] and any(
        name.endswith(".rlib") and "x86_64-pc-windows-msvc" in Path(name).parts
        for name in event["filenames"]
    ):
        return target["name"]
    return None


def build(initial, maximum, command):
    if not 1 <= initial <= maximum:
        raise ValueError("Invalid Windows build concurrency")
    if initial == maximum:
        return subprocess.call([*command, "--jobs", str(initial)])

    # Cargo and rustc share GNU make's jobserver. The invoking process owns
    # one implicit job. --jobs would override the pipe; CARGO_BUILD_JOBS
    # also supplies the conservative default for a tool ignoring the pipe.
    read_fd, write_fd = os.pipe()
    try:
        os.write(write_fd, b"+" * (initial - 1))
        env = dict(os.environ, CARGO_BUILD_JOBS=str(initial),
                   CARGO_MAKEFLAGS=f"-j --jobserver-auth={read_fd},{write_fd}")
        started = time.monotonic()
        waiting = set(HEAVY)
        with subprocess.Popen([*command, "--message-format=json-render-diagnostics"],
                              env=env, pass_fds=(read_fd, write_fd), stdout=subprocess.PIPE) as child:
            for line in child.stdout:
                if not line.startswith(b"{"):
                    sys.stdout.buffer.write(line)
                    sys.stdout.buffer.flush()
                if waiting:
                    library = completed_library(line)
                    if library not in waiting:
                        continue
                    waiting.remove(library)
                    print(f"Windows cross-build: {library} complete at {time.monotonic() - started:.1f}s", flush=True)
                    if not waiting:
                        os.write(write_fd, b"+" * (maximum - initial))
                        print(f"Windows cross-build: large libraries complete, {maximum} jobs", flush=True)
            return child.wait()
    finally:
        os.close(read_fd)
        os.close(write_fd)


if __name__ == "__main__":
    sys.exit(build(int(sys.argv[1]), int(sys.argv[2]), sys.argv[3:]))
