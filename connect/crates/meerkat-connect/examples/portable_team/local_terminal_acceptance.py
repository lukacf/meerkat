"""Exercise the real launcher's terminal, retry and Ctrl-C in an isolated PTY."""
import hashlib
import json
import os
from pathlib import Path
import pty
import select
import signal
import socket
import subprocess
import sys
import tempfile
import time

import httpx

from acceptance import CONFIG
from forge_acceptance import FORGE, operator_environment
from guided_download import PLAN, TEAM


def exercise(operator, root):
    sys.path.insert(0, str(FORGE))
    from launchkit.guide_store import GuideStore

    env = operator_environment(root)
    env["META_FORGE_HOME"] = str(root / "forge")
    saved = GuideStore(root / "forge").create(dict(
        status="ready", proposal=None, blueprint=json.loads(PLAN.read_bytes())))
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    origin = f"http://127.0.0.1:{port}"
    config = root / "local.toml"
    config.write_text(CONFIG.format(port=1))
    # A different team supplied these two destination routes. No private
    # endpoint or account is present in the team or sent to the browser.
    catalog = root / "previous setup.json"
    source = json.loads(Path(__file__).with_name("paired.snapshots.json").read_bytes())
    routes = []
    for row in source["snapshots"]:
        route = {key: row[key] for key in ("operation", "resource", "purpose", "tool")}
        route.update(member="previous:main", server=row["resource"], raw_operation="read",
                     url="https://private.invalid/" + row["resource"], account="private-subject")
        routes.append(route)
    catalog.write_text(json.dumps({"project": "prior-team", "startup_http_reads": routes}))
    pin = hashlib.sha256(catalog.read_bytes()).hexdigest()
    master, slave = pty.openpty()

    def read_until(expected):
        data = bytearray()
        deadline = time.monotonic() + 60
        while expected not in data:
            assert select.select([master], [], [], max(0, deadline - time.monotonic()))[0], data
            part = os.read(master, 16384)
            assert part, data
            data.extend(part)
        return data

    args = [sys.executable, "-B", "-m", "launchkit.local_team", "--operator", operator,
            "--meerkat-config", config, "--port", str(port), "--read-catalog", catalog, pin,
            "--find-reads", "private-finder", "--web-search"]
    try:
        with subprocess.Popen(args, cwd=FORGE, env=env, stdin=slave, stdout=slave, stderr=slave,
                              start_new_session=True) as child, \
                httpx.Client(base_url=origin, headers={"Origin": origin}, trust_env=False) as client:
            try:
                read_until(origin.encode())
                path = "/api/guide/" + saved["id"] + "/local-team"
                digest = hashlib.sha256(TEAM.read_bytes()).hexdigest()
                body = {"version": saved["version"], "sha256": digest}
                deadline = time.monotonic() + 20
                while True:
                    try:
                        reply = client.post(path, json=body)
                        break
                    except httpx.ConnectError:
                        assert time.monotonic() < deadline and child.poll() is None
                        time.sleep(0.1)
                assert reply.status_code == 202, reply.text
                assert pin not in reply.text and catalog.name not in reply.text
                assert "private-finder" not in reply.text and "web-search" not in reply.text
                marker = b"Type open launch-desk to approve this exact team and continue > "
                assert digest.encode() in read_until(marker)
                assert client.post(path, json=body).status_code == 409
                os.write(master, b"\n")
                read_until(b"Choose Review team JSON")
                assert not (root / ".local/state/meerkat/portable-teams").exists()
                deadline = time.monotonic() + 5
                while True:
                    reply = client.post(path, json=body)
                    if reply.status_code != 409:
                        break
                    assert time.monotonic() < deadline
                    time.sleep(0.1)
                assert reply.status_code == 202, reply.text
                assert digest.encode() in read_until(marker)
                os.write(master, b"open launch-desk\n")
                approval = b"save privately and start setup > "
                proposed = read_until(approval)
                assert b"Unique tool name" not in proposed
                assert b"/change 1" in proposed and b"/change 2" in proposed
                review = proposed.split(b"Review all startup reads")[-1]
                assert pin.encode() in review and review.count(b"from project prior-team") == 2
                assert b"private.invalid" not in proposed and b"private-subject" not in proposed
                assert not (root / ".local/state/meerkat/portable-teams").exists()
                os.write(master, b"/change 1\nrelease_calendar\nFriday\n")
                edit = read_until(approval)
                assert b"Type /find for help" in edit
                revised = edit.split(b"Review all startup reads")[-1]
                assert b"/change 1" not in revised and b"/change 2" in revised
                os.write(master, b"/change 2\nlaunch_history\nThursday\n")
                assert b"/change" not in read_until(approval).split(b"Review all startup reads")[-1]
                os.write(master, b"launch-desk\n")
                assert b"Team ready" in read_until(b"operator > ")
                print("Both live routes matched without manual fields. Both edits required a new review.")
                os.killpg(child.pid, signal.SIGINT)
                assert child.wait(timeout=45) in (0, -signal.SIGINT)
                deadline = time.monotonic() + 10
                while True:
                    try:
                        os.killpg(child.pid, 0)
                    except ProcessLookupError:
                        break
                    assert time.monotonic() < deadline, "Team operator outlived the Forge terminal"
                    time.sleep(0.1)
                print("The local Forge CLI refused a concurrent request, canceled, reopened and started the team.")
                print("Ctrl-C stopped the foreground group.")
            finally:
                if child.poll() is None:
                    os.killpg(child.pid, signal.SIGKILL)
                    child.wait()
    finally:
        os.close(master)
        os.close(slave)


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 2:
        raise SystemExit("Usage: python -B local_terminal_acceptance.py PATH_TO_MEERKAT_COLONY")
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve())
