"""Take a Forge studio through one daily run, source review and private handoff.

Use the same prerequisites as guided_download.py. Only the architect and
model are scripted. The actual minute boundary and restarts take 1–2 minutes.
Set CONNECT_LOCAL_STUDIO=1 and CONNECT_STUDIO_SERVICE=1 on Linux to run
the first occurrence without an operator, then reopen for private publication.
Use CONNECT_STUDIO_BACKGROUND=1 instead of CONNECT_STUDIO_SERVICE=1 to
transfer the team directly from the operator and take it back with open.
"""
from contextlib import ExitStack, nullcontext
import http.server
import json
import os
import re
import shutil
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import threading
import time

from background_acceptance import BACKGROUND, READY, STOP, STOPPED, own_children, send, terminal
from daily_acceptance import RUNS, SCHEDULES, TimedProvider, review_prompt
from forge_acceptance import operator_environment
from guided_download import interview
from local_acceptance import open_from_browser
from release_acceptance import CONFIG, CONTENT, DIGEST, PROPOSAL, Provider, audit_entries, session
from service_acceptance import SERVICE, check_command, digest as file_digest, service


FEEDBACK = "The two parcels are tap targets. Test their spacing on a phone before release."
OPEN = re.compile(r"(paste Project and SHA-256 to open it here) > $")


def check_profile(review, team, state, config):
    plan, _ = json.JSONDecoder().raw_decode(review[review.index("{"):])
    assert plan["project"] == "daily-arcade" and plan["state"] == str(state), plan
    for key, path in [("team", team), ("destination", state / "startup.json"), ("model_config", config)]:
        assert plan[key] == {"path": str(path), "sha256": file_digest(path)}, plan
    assert plan["selection"]["active"] == plan["team"]["sha256"] and not plan["additions"], plan
    return plan


def approve_service(command, profile, team, state, config, binary):
    review, answer = command(f"/service {profile}", challenge=SERVICE)
    assert answer and not profile.exists(), review
    plan = check_profile(review, team, state, config)
    saved = command(answer)
    assert profile.is_file() and profile.stat().st_mode & 0o077 == 0
    assert json.loads(profile.read_bytes()) == plan
    pin = file_digest(profile)
    check_command(saved, binary, profile, pin)
    return pin


def wait_for_first_turn(server, due):
    assert time.time() < due and not server.started.is_set(), "Missed the pre-occurrence handoff"
    assert server.started.wait(due - time.time() + 60), "No scheduled studio turn"
    assert due <= server.first_request < due + 60, "First turn outside the approved UTC minute"


def wait_for_studio(server, due, child):
    wait_for_first_turn(server, due)
    server.proceed.set()
    while len(server.calls) < 3:
        assert child.poll() is None, "Studio service exited early"
        assert time.time() < due + 120, "Incomplete unattended studio run"
        time.sleep(0.1)
    assert len(server.calls) == 3


def run_unattended(binary, root, profile, pin, server, due):
    with service([binary, "serve", profile, pin], root, server) as child:
        wait_for_studio(server, due, child)
        child.send_signal(signal.SIGTERM)
    assert len(server.calls) == 3
    print("The unattended studio handled three model calls. The service stopped cleanly.", flush=True)


def stop_background(args, root, server, *, review_line=None, status=None):
    """Take over via open, or use the standalone stop command during cleanup."""
    if not review_line:
        server.proceed.set()
    with terminal(args, root) as child:
        if review_line:
            review, prompt = review_prompt(child, OPEN)
            assert prompt, review
            send(child, review_line)
        review, answer = review_prompt(child, STOP)
        assert answer and READY in review, review
        send(child, answer)
        commands = b""
        if review_line:
            assert review_line.split()[1] in review, review
            deadline = time.monotonic() + 15
            while True:
                result = subprocess.run(status, cwd=root, env=operator_environment(root),
                                        capture_output=True, text=True, timeout=6, check=True)
                if "Background team stopping." in result.stdout:
                    break
                assert time.monotonic() < deadline and READY in result.stdout, result
                time.sleep(0.05)
            assert child.poll() is None and not server.calls
            print("Status remained available while the first model response was held.", flush=True)
            server.proceed.set()
            commands = b"/schedules\n/quit\n"
        output, _ = child.communicate(commands, timeout=155)
        text = output.decode()
        assert child.returncode == 0 and STOPPED in text, text
        return text


def exercise(binary, root, server, *, unattended=False, background=False):
    local = os.getenv("CONNECT_LOCAL_STUDIO") == "1"
    if unattended and (not local or not sys.platform.startswith("linux")):
        raise SystemExit("Unattended studio exercises need CONNECT_LOCAL_STUDIO=1 on Linux.")
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=server.server_port))
    server.calls, server.paths = [], []
    server.reads = {0: "read_ideas"}
    server.replies = {1: PROPOSAL, 2: FEEDBACK}
    if local:
        due = (int(time.time() + 60) // 60 + 1) * 60
        clock = time.strftime("%H:%M", time.gmtime(due))
        with (own_children() if background else nullcontext()), ExitStack() as cleanup:
            with open_from_browser(binary, root, shutil.which("node"), server, "approve", clock, studio=True) as opened:
                command, (schedule,) = opened
                assert "prototype" in command("/flows") and not server.calls
                team, = (root / "forge/local-teams").glob("*.team.json")
                digest = file_digest(team)
                line = f"daily-arcade {digest}"
                state = root / ".local/state/meerkat/portable-teams" / digest
                if background:
                    review, cancelled = command("/background", challenge=BACKGROUND)
                    assert cancelled, review
                    check_profile(review, team, state, config)
                    assert "Cancelled. No background handoff." in command("")
                    assert SCHEDULES.findall(command("/schedules")) == [schedule] and not server.calls
                    review, answer = command("/background", challenge=BACKGROUND)
                    assert answer and answer != cancelled, review
                    check_profile(review, team, state, config)
                    cleanup.callback(stop_background, [binary, "background", state, digest, "--stop"], root, server)
                    command(answer, exit_operator=True)
                elif unattended:
                    profile = root / "studio-service.json"
                    pin = approve_service(command, profile, team, state, config, binary)
            print(f"Approved the studio start at {clock} UTC in the terminal. Forge has stopped.", flush=True)
            if background:
                wait_for_first_turn(server, due)
                listing = stop_background([binary, "open", team, "--meerkat-config", config],
                                          root, server, review_line=line, status=[binary, "background", state, digest])
                cleanup.pop_all()
                assert "Team ready. Entrypoint producer:main." in listing, listing
                assert SCHEDULES.findall(listing) == [schedule], listing
                original_run, = RUNS.findall(listing)
                print(f"Reopened the studio and recovered background run {original_run}.", flush=True)
            elif unattended:
                run_unattended(binary, root, profile, pin, server, due)
            if unattended:
                assert not (state / "releases").exists(), "Service published a build without operator review"
    else:
        team = interview(root, studio=True)
        line = (root / "review.txt").read_text()
        state = root / "state"
        with session(binary, root, team, line, first=True) as (command, hold, _):
            assert "prototype" in command("/flows")
            assert not SCHEDULES.search(command("/schedules"))
            assert hold() is None and not server.calls
            due = (int(time.time() + 60) // 60 + 1) * 60
            clock = time.strftime("%H:%M", time.gmtime(due))
            command(f'/daily {clock} UTC prototype {{"theme":"moon-post"}}')
            schedule, = SCHEDULES.findall(command("/schedules"))
            print(f"Approved daily prototype at {clock} UTC. Reopening before its first run.", flush=True)

    releases = state / "releases"
    with session(binary, root, team, line, state=state) as (command, hold, _):
        if not unattended:
            assert time.time() < due and not server.calls
            while time.time() < due:
                assert not server.calls, "A model ran early"
                time.sleep(0.25)
        while True:
            result = command("/schedules")
            assert SCHEDULES.findall(result) == [schedule], result
            runs = RUNS.findall(result)
            if runs:
                run, = runs
                if background:
                    assert run == original_run
                break
            assert not unattended and time.time() < due + 120, result
            time.sleep(0.5)
        build = command(f"/status {run} build")
        assert "Moon Post" in build and f"/publish 1 {run} build" in build, build
        feedback = command(f"/status {run} review")
        assert FEEDBACK in feedback and "/publish " not in feedback, feedback
        assert len(server.calls) == 3
        assert "local idea" in json.dumps(server.calls[1]["input"])
        tester = json.dumps(server.calls[2]["input"])
        assert "A crate of craters" in tester and "local idea" not in tester
        assert ("moon-post" in tester) == (not local)
        assert hold() is None and not releases.exists()
        command("/unschedule " + schedule)
        print(f"Run {run} delivered the source to the playtester. No file released.", flush=True)

    with session(binary, root, team, line, state=state) as (command, hold, _):
        assert not SCHEDULES.search(command("/schedules"))
        assert FEEDBACK in command(f"/status {run} review")
        assert len(server.calls) == 3 and hold() is None
        assert hold(f"{run} review") is None
        assert hold("00000000-0000-0000-0000-000000000001 build") is None
        assert not releases.exists()
        selected = f"{run} build"
        stale, review = hold(selected)
        assert "turn" not in review
        assert review["content_sha256"] == DIGEST
        source = review["workflow"]
        assert source["run_id"] == run and source["flow_id"] == "prototype" and source["step"] == "build"
        assert source["responses"] == [dict(member="tester:main", step="review", output=FEEDBACK)]
        assert "Rejected" in command("") and not releases.exists()
        second, repeated = hold(selected)
        assert second != stale and repeated["workflow"] == source
        assert "Rejected" in command("publish " + stale) and not releases.exists()
        challenge, final = hold(selected)
        assert final["workflow"] == source and final["content_sha256"] == DIGEST
        assert "Delivered locally" in command("publish " + challenge)
        target, = releases.rglob("*.html")
        assert target.read_bytes() == CONTENT

    rows = audit_entries(binary, root, team, line, state=state)
    for digest, outcome in [(stale, "rejection_decided"), (second, "rejection_decided"),
                            (challenge, "approval_decided")]:
        creation, = (r for r in rows if r["event_type"] == "pending_created"
                     and r["detail"]["action"] == "publish_local_file:sha256:" + digest)
        assert creation["actor_id"] == "producer:main"
        assert creation["detail"]["origin"]["interaction_id"] == f"workflow/{run}/build"
        assert any(r["pending_id"] == creation["pending_id"] and r["event_type"] == outcome for r in rows)
    assert server.paths == ["/v1/responses"] * 3
    for index, request in enumerate(server.calls):
        tools = {tool["name"] for tool in request["tools"]}
        assert ("read_ideas" in tools) == (index != 2), tools
        assert not any(any(key in name for key in ("schedule", "publish", "upload", "write", "shell"))
                       for name in tools), tools
    print("Approved the reviewed HTML from the original run with no new turn. Verified all three Meta decisions.")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so the acceptance checks execute.")
    background = os.getenv("CONNECT_STUDIO_BACKGROUND") == "1"
    service_mode = os.getenv("CONNECT_STUDIO_SERVICE") == "1"
    if background and service_mode:
        raise SystemExit("Choose one of CONNECT_STUDIO_BACKGROUND and CONNECT_STUDIO_SERVICE.")
    unattended = service_mode or background
    with tempfile.TemporaryDirectory() as tmp, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), TimedProvider if unattended else Provider) as server:
        if unattended:
            server.started, server.proceed, server.crash = threading.Event(), threading.Event(), False
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve(), server,
                     unattended=unattended, background=background)
        finally:
            if unattended:
                server.proceed.set()
            server.shutdown()
            worker.join()
