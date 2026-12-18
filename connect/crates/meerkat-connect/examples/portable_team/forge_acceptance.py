"""Exercise actual Forge browser downloads with the compiled Connect operator on Linux."""
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

from busy_acceptance import prompt
from acceptance import CONFIG, HERE, PIN, Provider, prepare_running_read

FORGE = HERE.parents[4] / "meta/installer"


def download(root):
    # Reserve the loopback port through startup. Never use the operator's real Forge state.
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        address = listener.getsockname()
        env = dict(HOME=str(root), META_FORGE_HOME=str(root / "forge"), PATH=os.defpath)
        command = [sys.executable, "-B", "-m", "uvicorn", "launchkit.server:app",
                   "--fd", str(listener.fileno()), "--log-level", "warning"]
        with subprocess.Popen(command, cwd=FORGE, env=env, pass_fds=(listener.fileno(),)) as forge:
            try:
                deadline = time.monotonic() + 30
                while True:
                    if forge.poll() is not None or time.monotonic() > deadline:
                        raise RuntimeError("Forge did not start")
                    try:
                        with socket.create_connection(address, timeout=1):
                            break
                    except ConnectionRefusedError:
                        time.sleep(0.1)
                subprocess.run(["node", HERE / "forge_download.mjs", f"http://127.0.0.1:{address[1]}",
                                root], check=True, timeout=120)
            finally:
                forge.send_signal(signal.SIGINT)
                try:
                    forge.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    forge.kill()
                    raise
            assert forge.returncode in (0, -signal.SIGINT), forge.returncode


def draft_destination(args, root, env):
    """Supply the two required local excerpts without hand-authoring a destination."""
    path = root / "reviewed.json"
    cmd = [*args, "--check", "--draft-startup", path]
    calendar = "Community garden opening is Friday at 10 a.m."
    channel = "The seed library opens Thursday. Seeds include basil. Is an exchange planned?"
    answers = f"release_calendar\n{calendar}\nlaunch_history\n{channel}\n"

    def draft(confirmation):
        result = subprocess.run(cmd, input=answers + confirmation, text=True, env=env,
                                cwd=root, capture_output=True, timeout=20)
        assert calendar not in result.stdout + result.stderr
        assert channel not in result.stdout + result.stderr
        return result

    assert draft("wrong\n").returncode and not path.exists()
    result = draft("launch-desk\n")
    assert result.returncode == 0, result.stderr
    assert path.stat().st_mode & 0o077 == 0
    assert hashlib.sha256(path.read_bytes()).hexdigest() == json.loads(result.stdout)["destination_sha256"]
    data = path.read_bytes()
    assert draft("launch-desk\n").returncode and path.read_bytes() == data
    return path


def run_briefing(binary, root, config, env, server, *, guided=False):
    """Launch only from the reviewed download and host data, then reopen the run."""
    team = root / ("launch-desk.team.json" if guided else "briefing.json")
    assert team.read_bytes() == (HERE.parents[1] / "tests/fixtures/portable/briefing.json").read_bytes()
    digest = hashlib.sha256(team.read_bytes()).hexdigest()
    args = [binary, "--team", team, "--approved-sha256", digest, "--project", "launch-desk",
            "--meerkat-config", config]
    refused = subprocess.run([*args, "--check"], env=env, cwd=root, capture_output=True, timeout=15)
    assert refused.returncode and (b"messages.history" in refused.stderr or
                                   b"documents.read" in refused.stderr), refused.stderr
    destination = draft_destination(args, root, env) if guided else HERE / "paired.snapshots.json"
    args.extend(["--destination", destination])
    report = json.loads(subprocess.check_output([*args, "--check"], env=env, cwd=root, timeout=15))
    assert len(report["startup_reads"]) == 2 and not report["optional_reads"]
    workflow = report["workflows"]["briefing"]
    assert workflow["all_steps_receive_parameters"]
    # Native TOML iteration order is independent of the handoff. Check the two bindings.
    assert sorted(workflow["steps"], key=lambda row: row["member"], reverse=True) == [
        {"step": "research", "member": "research:main", "receives_outputs_from": []},
        {"step": "edit", "member": "editor:main", "receives_outputs_from": ["research"]}]
    args.extend(["--destination-sha256", report["destination_sha256"],
                 "--state-dir", root / "briefing-state", "--interactive"])

    exercise_workflow(args, root, env, server)


def exercise_workflow(args, root, env, server, *, setup=None, calendar_result="Community garden",
                      edit="Calendar confirms Friday at 10 a.m. Flag the conflicting dates."):
    start = len(server.calls)
    server.reads.update({start: "launch_history", start + 2: "release_calendar"})
    research = "Channel reports Thursday. The seed exchange is unconfirmed."
    server.replies.update({start + 1: research, start + 3: edit})

    @contextlib.contextmanager
    def session():
        with subprocess.Popen(args, cwd=root, env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
            def command(line):
                child.stdin.write((line + "\n").encode())
                child.stdin.flush()
                return prompt(child)

            try:
                if setup is not None:
                    child.stdin.write((next(setup) + "\n").encode())
                    child.stdin.flush()
                ready = prompt(child, 80)
                assert "Team ready." in ready, ready
                yield command
                child.stdin.write(b"/quit\n")
                child.stdin.flush()
                assert child.wait(timeout=20) == 0
            finally:
                if child.poll() is None:
                    child.kill()

    with session() as command:
        assert "Workflow briefing" in command("/flows")
        assert "Choose an ID" in command("/run missing")
        assert "Workflow input rejected" in command('/run briefing {\n"input": "not chat"\n}\n/resume-chat')
        assert len(server.calls) == start
        admitted = command('/run briefing {"topic":"seed-library"}')
        match = re.search(r"Workflow briefing started\. Check /status ([\w-]+)", admitted)
        assert match, admitted
        status = "/status " + match.group(1)
        deadline = time.monotonic() + 60
        while True:
            response = command(status)
            if "   completed" in response:
                break
            assert "Workflow briefing run" in response and "   failed" not in response, response
            assert time.monotonic() < deadline, response
            time.sleep(0.25)
        assert research in response and edit in response, response

    with session() as command:
        restored = command(status + " edit")
        assert edit in restored and research not in restored, restored

    calls = server.calls[start:]
    assert len(calls) == 4, "unexpected calls or a replay after restart"
    for index, request in enumerate(calls):
        available = {tool.get("name") for tool in request["tools"]}
        assert ("launch_history" in available) == (index < 2), available
        assert ("release_calendar" in available) == (index >= 2), available
    inputs = [json.dumps(request["input"]) for request in calls]
    assert "seed-library" in inputs[0] and "seed-library" in inputs[2]
    assert "basil" in inputs[1] and research in inputs[2]
    assert "basil" not in inputs[2] and "basil" not in inputs[3]
    assert calendar_result in inputs[3]
    print("Forge briefing completed with two scoped reads. Restored the editor output without replay.")


def operator_environment(root):
    return dict(HOME=str(root), PATH=os.defpath, XDG_CONFIG_HOME=str(root / "config"),
                OPENAI_API_KEY="fixture-only", RUST_MIN_STACK="16777216")


def exercise(binary, root):
    # Forge has exited. The team must still work in an independent host.
    env = operator_environment(root)
    for variant in ("mixed", "optional", "startup"):
        team = root / f"{variant}.json"
        digest = hashlib.sha256(team.read_bytes()).hexdigest()
        if variant == "mixed":
            assert digest == PIN, "the browser export differs from the reviewed example"
        args = [binary, "--team", team, "--project", "launch-brief", "--approved-sha256", digest, "--check"]
        if variant != "optional":
            refused = subprocess.run(args, env=env, cwd=root, capture_output=True, timeout=15)
            assert refused.returncode and b"messages.history" in refused.stderr, refused.stderr
            args.extend(["--destination", HERE / "launch-brief.history.json"])
        report = json.loads(subprocess.check_output(args, env=env, cwd=root, timeout=15))
        assert len(report["startup_reads"]) == int(variant != "optional")
        assert len(report["unconfigured_reads"]) == int(variant != "startup")
        assert not report["optional_reads"]

    launch_download(binary, root, env, guided=False)


def launch_download(binary, root, env, *, guided):
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        server.reads, server.replies, server.calls, server.paths = {}, {}, [], []
        config = root / "loopback.toml"
        config.write_text(CONFIG.format(port=server.server_port))
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            run_briefing(binary, root, config, env, server, guided=guided)
            if not guided:
                prepare_running_read(binary, root, config, env, server, team=root / "mixed.json")
        finally:
            server.shutdown()
            worker.join()


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so the acceptance checks execute.")
    with tempfile.TemporaryDirectory() as tmp:
        download(Path(tmp))
        exercise(Path(sys.argv[1]).resolve(), Path(tmp))
