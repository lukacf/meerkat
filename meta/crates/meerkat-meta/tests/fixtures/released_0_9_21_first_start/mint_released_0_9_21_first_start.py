#!/usr/bin/env python3
"""Mint the first-start state directory of the published Meta 0.9.21 gateway.

``state.tar.gz`` beside this script holds the state directory that the
PUBLIC RELEASE 0.9.21 ``rpc_gateway`` left after its first start (release
``meta-v0.9.21``, archive
``meta-rpc-gateway-0.9.21-x86_64-unknown-linux-gnu.tar.gz``, sha256
721934d067a38bba8875f8cddb9069f4f1a033836231cbf0284ee4817a32f15c as the
release's ``checksums.sha256`` lists it; the binary in it has sha256
e80deef8a5d66d54d1a2f72fa77c1d9962697736bd203b40869e0f4389af4dde), never by
the build under test. This script is how it was minted, so that the capture
can be made again; no test runs it.

It drives the released gateway the way the SDKs do: one
``rpc_gateway --persistent`` process speaking JSON-RPC over stdin and stdout,
``meta/init`` with ``persistent_state``, a mob of one profile and a roster
of one member that this script answers through
``callback/roster_provider/roster``. No provider key is used or passed:
``runtime_options.demo_llm`` selects the gateway's offline test client, and
the gateway gets an environment of its own (PATH, LANG and a home under the
work directory), so nothing ambient is read or written.

One start, then a clean stop: ``meta/init``, ``meta/wait_identity_bootstrap``
(the member is materialized), ``meta/shutdown``, end of input; the gateway
exits 0. The agent memory store and mob announcements are left off, so the
directory holds neither store.

The directory is packed as a gzip tar with sorted names, mode 0644, owner 0
and time 0, so the same directory packs to the same bytes. A new mint is
another directory (other ids, times and keys) and so another archive. The
gateway's signing key file (``peer_key.ed25519``) is left out: a repository
keeps no private key file, and a state directory without one is a case the
gateway handles. The mob store keeps what the gateway wrote into it, the
supervisor record of this mob among it, which was made for this directory
and is used nowhere else.

Usage (the work directory must not exist):

    gh release download meta-v0.9.21 -R lukacf/meerkat \\
        -p 'meta-rpc-gateway-0.9.21-x86_64-unknown-linux-gnu.tar.gz' \\
        -p checksums.sha256
    # verify the archive against checksums.sha256, extract it into its own
    # empty directory, then:
    python3 mint_released_0_9_21_first_start.py PATH/TO/rpc_gateway WORK_DIR state.tar.gz

The script prints the binary's digest, the names it packed and the
archive's size and digest. Put the digest into the row that reads the
archive and into the README.
"""
import gzip
import hashlib
import io
import json
import os
import subprocess
import sys
import tarfile
import threading
import time

MOB = """
[mob]
id = "first-start-fixture"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"""

ROSTER = [
    {
        "identity": "agent:worker",
        "profile": "worker",
        "addressability": "addressable",
        "display_name": None,
        "labels": {},
        "context": None,
        "additional_instructions": [],
    }
]

LEFT_OUT = {"peer_key.ed25519"}


def run_first_start(binary, work):
    home = os.path.join(work, "home")
    os.makedirs(home)
    state = os.path.join(work, "state")
    os.makedirs(state)
    env = {
        "PATH": "/usr/bin:/bin",
        "LANG": "C.UTF-8",
        "HOME": home,
        "XDG_CONFIG_HOME": os.path.join(home, "config"),
        "XDG_DATA_HOME": os.path.join(home, "data"),
        "XDG_CACHE_HOME": os.path.join(home, "cache"),
        "XDG_STATE_HOME": os.path.join(work, "xdg-state"),
    }
    stderr = open(os.path.join(work, "gateway-stderr.log"), "w")
    child = subprocess.Popen(
        [binary, "--persistent"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=stderr,
        env=env,
        cwd=work,
        text=True,
        bufsize=1,
    )
    lines = []
    arrived = threading.Condition()

    def read():
        for line in child.stdout:
            with arrived:
                lines.append(line)
                arrived.notify_all()
        with arrived:
            lines.append(None)
            arrived.notify_all()

    threading.Thread(target=read, daemon=True).start()
    next_id = [0]

    def send(message):
        child.stdin.write(json.dumps(message) + "\n")
        child.stdin.flush()

    def call(method, params, seconds=180):
        next_id[0] += 1
        wanted = next_id[0]
        send({"jsonrpc": "2.0", "id": wanted, "method": method, "params": params})
        deadline = time.time() + seconds
        while True:
            with arrived:
                while not lines:
                    left = deadline - time.time()
                    if left <= 0:
                        raise RuntimeError(f"{method} was not answered")
                    arrived.wait(left)
                line = lines.pop(0)
            if line is None:
                raise RuntimeError(f"the gateway closed its output during {method}")
            start = line.find("{")
            if start < 0:
                continue
            try:
                message = json.loads(line[start:])
            except ValueError:
                continue
            if message.get("method") == "callback/roster_provider/roster" and "id" in message:
                send({"jsonrpc": "2.0", "id": message["id"], "result": ROSTER})
                continue
            if message.get("id") == wanted and "method" not in message:
                if "error" in message:
                    raise RuntimeError(f"{method} answered {message['error']}")
                return message.get("result")

    call(
        "meta/init",
        {
            "persistent_state": state,
            "mob_config": MOB,
            "has_roster_provider": True,
            "runtime_options": {
                "demo_llm": True,
                "identity_bootstrap_mode": {"mode": "eager_materialize"},
            },
        },
    )
    call("meta/wait_identity_bootstrap", {"timeout_ms": 60000})
    call("meta/shutdown", {})
    child.stdin.close()
    code = child.wait(timeout=120)
    stderr.close()
    return state, code


def pack(state, archive):
    names = []
    for folder, _, files in os.walk(state):
        for name in files:
            relative = os.path.relpath(os.path.join(folder, name), state)
            if relative not in LEFT_OUT:
                names.append(relative)
    names.sort()
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.PAX_FORMAT) as tar:
        for relative in names:
            path = os.path.join(state, relative)
            info = tarfile.TarInfo("state/" + relative)
            info.size = os.path.getsize(path)
            info.mode = 0o644
            info.mtime = 0
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            with open(path, "rb") as handle:
                tar.addfile(info, handle)
    with open(archive, "wb") as out:
        with gzip.GzipFile(filename="", mode="wb", fileobj=out, mtime=0, compresslevel=9) as zipped:
            zipped.write(raw.getvalue())
    return names, len(raw.getvalue())


def main():
    binary, work, archive = sys.argv[1], os.path.abspath(sys.argv[2]), os.path.abspath(sys.argv[3])
    if os.path.exists(work):
        raise SystemExit(f"the work directory exists already: {work}")
    with open(binary, "rb") as handle:
        print("gateway sha256:", hashlib.sha256(handle.read()).hexdigest())
    state, code = run_first_start(binary, work)
    print("first start: stopped with exit", code)
    if code != 0:
        raise SystemExit("the gateway did not stop cleanly; nothing is packed")
    names, unpacked = pack(state, archive)
    with open(archive, "rb") as handle:
        data = handle.read()
    print("files packed:", len(names), "left out:", sorted(LEFT_OUT))
    print("unpacked bytes:", unpacked)
    print("archive bytes:", len(data))
    print("archive sha256:", hashlib.sha256(data).hexdigest())
    for name in names:
        print("  ", name, os.path.getsize(os.path.join(state, name)))


main()
