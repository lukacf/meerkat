"""Linux process test for a required live calendar read in Forge's briefing workflow.

The Rust test supplies the example binary and Core's loopback OAuth/MCP fixture.
Only the researcher uses a local excerpt. The operator must sign in before startup.
"""
import hashlib
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading

from acceptance import CONFIG, HERE, Provider
from forge_acceptance import exercise_workflow, operator_environment
from http_acceptance import install_browser


TEAM = HERE.parents[1] / "tests/fixtures/portable/briefing.json"
SERVER = "release-documents"
ARGUMENTS = {"document": "release-calendar"}


def run(root, model, binary, endpoint, account, echo):
    team = TEAM
    guided = os.environ.get("CONNECT_GUIDED_INTERVIEW") == "1"
    if guided:
        from guided_download import interview
        team = interview(root)
    install_browser(root, endpoint)
    env = operator_environment(root)
    env["PATH"] = str(root)
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=model.server_port))

    # Keep the exact paired scope, but remove the entire local calendar answer.
    source = json.loads((HERE / "paired.snapshots.json").read_bytes())
    history, calendar = source["snapshots"]
    live = {key: calendar[key] for key in ("member", "operation", "resource", "purpose", "tool")}
    live.update(server=SERVER, url=endpoint, account=account, raw_operation="echo",
                public_arguments=ARGUMENTS)
    destination = root / "destination.json"
    excerpt = history["data"]["messages"][0]
    answers = ["/http", "url", endpoint, calendar["tool"], SERVER, "echo", json.dumps(ARGUMENTS),
               account, history["tool"], excerpt, source["project"]]
    team_digest = hashlib.sha256(team.read_bytes()).hexdigest()
    args = [binary, "--team", team, "--approved-sha256", team_digest, "--project", "launch-desk",
            "--meerkat-config", config]

    def check_private(text):
        for marker in (account, endpoint, "/authorize", "canary-"):
            assert marker not in text, "private account or endpoint data escaped the host"

    def command(*flags, refused=False, stdin=""):
        before = len(model.calls)
        child = subprocess.run([*args, *flags], cwd=root, env=env, capture_output=True, text=True,
                               input="/quit\n" if refused else stdin, timeout=60)
        check_private(child.stdout + child.stderr)
        assert excerpt not in child.stdout + child.stderr
        assert len(model.calls) == before, "startup and account checks must not prompt a member"
        assert "Team ready." not in child.stdout
        if refused:
            assert child.returncode != 0 and "--startup-login" in child.stderr, child.stderr
        else:
            assert child.returncode == 0, child.stderr
        return child.stdout

    draft = command("--check", "--draft-startup", destination, stdin="\n".join(answers) + "\n")
    file = json.loads(destination.read_bytes())
    assert file["startup_http_reads"] == [live] and "http_reads" not in file
    assert file["snapshots"][0]["data"] == {"text": excerpt}
    digest = hashlib.sha256(destination.read_bytes()).hexdigest()
    args.extend(["--destination", destination])
    report = json.loads(command("--check"))
    assert report == json.loads(draft)
    assert report["team_sha256"] == team_digest and report["destination_sha256"] == digest
    assert report["optional_reads"] == report["unconfigured_reads"] == []
    assert sorted(report["startup_reads"], key=lambda row: row["identity"]) == [
        dict(identity="editor:main", operation="documents.read", resource="release-calendar",
             purpose="check-dates", tool="release_calendar", server=SERVER, public_arguments=ARGUMENTS),
        dict(identity="research:main", operation="messages.history", resource="launch-channel",
             purpose="collect-updates", tool="launch_history"),
    ]
    state = root / ".local/state/meerkat/portable-teams" / team_digest if guided else root / "state"
    args.extend(["--destination-sha256", digest, "--state-dir", state])
    typo = subprocess.run([*args, "--startup-login", "wrong-server"], cwd=root, env=env,
                          capture_output=True, text=True, input="", timeout=10)
    assert typo.returncode != 0 and "expected a required HTTP server" in typo.stderr
    assert not state.exists() and not model.calls
    setup = None
    if guided:
        launch = [binary, "open", team, "--meerkat-config", config]
        review = (root / "review.txt").read_text()
        saved = state / "startup.json"

        def reject(lines, expected, flags=()):
            count = len(model.calls)
            child = subprocess.run([*launch, *flags], cwd=root, env=env, input="\n".join(lines) + "\n",
                                   capture_output=True, text=True, timeout=20)
            check_private(child.stdout + child.stderr)
            assert excerpt not in child.stdout + child.stderr
            assert child.returncode and expected in child.stderr, child.stderr
            assert "Team ready." not in child.stdout and len(model.calls) == count

        original = team.read_bytes()
        team.write_bytes(original + b" ")
        reject([review], "team does not match")
        team.write_bytes(original)
        reject(["other " + team_digest], "does not match the host project")
        assert not state.exists()
        reject([review, *answers[:-1], "another-project"], "confirmation did not match")
        assert not saved.exists()
        # Check ordinary first-use setup too, with sign-in declined.
        separate = root / "new-team"
        reject([review, *answers, "cancel"], "Sign-in cancelled", ["--state-dir", separate])
        assert (separate / "startup.json").read_bytes() == destination.read_bytes()
        assert (separate / "startup.json").stat().st_mode & 0o077 == 0
        # Simulate interruption after publishing startup.json but before selection.
        interrupted = root / "interrupted"
        interrupted.mkdir()
        (interrupted / "startup.json").write_bytes(destination.read_bytes())
        where = ["--state-dir", interrupted]
        reject([review], "Cannot recover a unique selection", where)
        reject([review], "No matching deployment", [*where, "--destination-sha256", "0" * 64])
        reject([review, "cancel"], "Sign-in cancelled", [*where, "--destination-sha256", digest])
        setup = iter(["\n".join([review, *answers, SERVER]), review])
    else:
        launch = [*args, "--interactive"]
        command("--interactive", refused=True)
        assert "Account sign-in required." in command("--startup-status", SERVER)
        assert "Account authorized." in command("--startup-login", SERVER)
        assert "Account authorized." in command("--startup-status", SERVER)

    # Exercise the real run, inspect both results, then reopen the editor's
    # output from the same durable state without a second model turn.
    model.arguments = {2: ARGUMENTS}
    exercise_workflow(launch, root, env, model, setup=setup, calendar_result=echo,
                      edit="Live calendar response: " + echo)
    assert model.paths == ["/v1/responses"] * 4
    for index, request in enumerate(model.calls):
        check_private(json.dumps(request))
        tools = {tool.get("name") for tool in request["tools"]}
        assert not {"echo", "request_tool_grant"} & tools
        inputs = json.dumps(request["input"])
        assert "Community garden" not in inputs
        assert (echo in inputs) == (index == 3)
    assert any(item.get("type") == "function_call_output" and item.get("call_id") == "call_2"
               and echo in json.dumps(item) for item in model.calls[3]["input"])

    if guided:
        assert saved.read_bytes() == destination.read_bytes()
        assert saved.stat().st_mode & 0o077 == 0
        [selection] = state.rglob("selection.sqlite")
        other = selection.parent.parent / ("f" * 64)
        other.mkdir()
        reject([review], "Cannot recover a unique selection")
        other.rmdir()
        saved.write_bytes(destination.read_bytes() + b" ")
        reject([review], "No matching deployment")
        saved.unlink()
        reject([review], "Missing startup.json")
        saved.write_bytes(destination.read_bytes())
    assert "Signed out locally." in command("--startup-logout", SERVER)
    assert "Account sign-in required." in command("--startup-status", SERVER)
    command("--interactive", refused=True)
    assert len(model.calls) == 4


if __name__ == "__main__":
    if not __debug__ or sys.platform != "linux":
        raise SystemExit("Requires Linux and enabled assertions")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), Provider) as model:
        model.reads, model.replies, model.calls, model.paths = {}, {}, [], []
        worker = threading.Thread(target=model.serve_forever)
        worker.start()
        try:
            run(Path(tmp), model, *sys.argv[1:])
        finally:
            model.shutdown()
            worker.join()
