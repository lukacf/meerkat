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
PUBLIC_NEED = "Read the public calendar using public-calendar"
FIND_SERVER = "connect-1"


def find_read(model, open_team, review, saved, previous, fresh):
    """Find a calendar read without sharing the team or a previous destination."""
    flags = ["--find-reads", "gpt-5.4"]
    start = [review, "/find", PUBLIC_NEED]
    child = open_team([*start, "cancel"], flags)
    assert child.returncode and "Search cancelled" in child.stderr, child.stderr
    assert "Type find to" in child.stderr and "Team ready." not in child.stdout
    assert not saved.exists() and not model.calls and not model.paths

    [calendar] = previous["startup_http_reads"]
    [history] = previous["snapshots"]
    project = previous["project"]
    private = [review, project, calendar["server"], history["data"]["text"], fresh,
               "Collect launch updates", "Check dates and draft the announcement",
               "launch_comms", "gpt-6.1-sol"]
    for row in (calendar, history):
        private.extend(row[key] for key in ("member", "operation", "resource", "purpose", "tool"))
    proposal = dict(provider="Example Calendar", source="https://example.org/read", operation="echo",
                    rationale="Reads one document", public_arguments={"document": "public-calendar"})

    def attempt(reply, answers, error=None, *, web=False):
        model.replies[0] = reply
        child = open_team([*start, "find", *answers], [*flags, "--web-search"] if web else flags, requests=1)
        assert model.paths == ["/v1/responses"]
        [request] = model.calls
        assert request["model"] == "gpt-5.4"
        if web:
            assert "Web search is enabled" in child.stderr
            capabilities = [(t.get("type"), t.get("name")) for t in request.get("tools", [])]
            assert capabilities in [[("web_search", None)], [("web_search_preview", None)],
                                   [("function", "web_search")]], capabilities
        else:
            assert "Web search is off" in child.stderr and not request.get("tools")
        assert PUBLIC_NEED in json.dumps(request["input"])
        payload = json.dumps(request)
        assert all(value not in payload for value in private), "private team data entered discovery"
        if error:
            assert child.returncode and error in child.stderr, child.stderr
            assert not saved.exists() and "Team ready." not in child.stdout
            assert "to sign in using your browser" not in child.stderr
        # Each search is disposable. The briefing still starts at request 0.
        model.calls.clear()
        model.paths.clear()
        model.replies.clear()
        return child

    for reply in ("not JSON", json.dumps(dict(proposal, server="canary-server"))):
        attempt(reply, [], "No usable read suggestion")
    # Ask a loopback provider to declare web search, never contact an external service.
    attempt("null", [], "No usable read suggestion", web=True)
    route = ["url", calendar["url"]]
    attempt(json.dumps(proposal), [*route, "wrong_operation"], "Operation did not match")
    attempt(json.dumps(proposal), [*route, "echo", '{"year":1,"year":2}'],
            "Invalid fixed public arguments")
    # Accept the public selector, then withdraw the proposed route before authorization.
    replaced = attempt(json.dumps(proposal), [*route, "echo", "use", calendar["account"],
                     history["tool"], fresh, "/change 1", "replacement", "alternate", "cancel"],
                     "confirmation did not match")
    assert '"public-calendar"' in replaced.stderr and "replacement" in replaced.stderr
    # Keep a private choice of selector out of the finder. The editor receives only the correction.
    answers = [*route, "echo", json.dumps(ARGUMENTS), calendar["account"], history["tool"], fresh, project,
               FIND_SERVER, "/quit"]
    child = attempt(json.dumps(proposal), answers)
    assert child.returncode == 0 and "Team ready." in child.stdout, child.stderr
    assert "Example Calendar" in child.stderr and proposal["source"] in child.stderr
    assert "Type the exact project slug" in child.stderr
    assert child.stderr.count(f"Type {FIND_SERVER} to sign in") == 1
    assert child.stderr.count("One line of local text") == 1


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
    fresh = "The seed library opens on Thursday with basil and mint."
    answers = ["/http", "url", endpoint, calendar["tool"], SERVER, "echo", json.dumps(ARGUMENTS),
               account, history["tool"], excerpt, source["project"]]
    team_digest = hashlib.sha256(team.read_bytes()).hexdigest()
    base_args = [binary, "--team", team, "--approved-sha256", team_digest,
                 "--project", "launch-desk", "--meerkat-config", config]
    args = base_args

    def check_private(text):
        for marker in (account, endpoint, "/authorize", "canary-"):
            assert marker not in text, "private account or endpoint data escaped the host"

    def command(*flags, refused=False, stdin=""):
        before = len(model.calls)
        child = subprocess.run([*args, *flags], cwd=root, env=env, capture_output=True, text=True,
                               input="/quit\n" if refused else stdin, timeout=60)
        check_private(child.stdout + child.stderr)
        for text in (excerpt, fresh):
            assert text not in child.stdout + child.stderr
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
    args = [*base_args, "--destination", destination]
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

    def deployment(path, pin):
        return [*base_args, "--destination", path, "--destination-sha256", pin, "--state-dir", state]

    args = deployment(destination, digest)
    typo = subprocess.run([*args, "--startup-login", "wrong-server"], cwd=root, env=env,
                          capture_output=True, text=True, input="", timeout=10)
    assert typo.returncode != 0 and "expected a required HTTP server" in typo.stderr
    assert not state.exists() and not model.calls
    setup = None
    server = SERVER
    if guided:
        launch = [binary, "open", team, "--meerkat-config", config]
        review = (root / "review.txt").read_text()
        saved = state / "startup.json"

        def open_team(lines, flags, *, requests=0):
            count = len(model.calls)
            child = subprocess.run([*launch, *flags], cwd=root, env=env, input="\n".join(lines) + "\n",
                                   capture_output=True, text=True, timeout=60)
            check_private(child.stdout + child.stderr)
            for text in (excerpt, fresh):
                assert text not in child.stdout + child.stderr
            assert len(model.calls) == count + requests, child.stderr
            for request in model.calls[count:]:
                check_private(json.dumps(request))
            return child

        def reject(lines, expected, flags=()):
            child = open_team(lines, flags)
            assert child.returncode and expected in child.stderr, child.stderr
            assert "Team ready." not in child.stdout
            return child.stderr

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

        catalog_bytes = destination.read_bytes()
        if os.environ.get("CONNECT_FIND_READ") == "1":
            find_read(model, open_team, review, saved, file, fresh)
            server = FIND_SERVER
            file["startup_http_reads"][0]["server"] = server
        else:
            # Pin the previous private destination. Even a whitespace change must
            # stop setup before the host asks for any new data.
            catalog = ["--read-catalog", destination, digest]
            destination.write_bytes(catalog_bytes + b" ")
            try:
                error = reject([review], "catalog", catalog)
                assert "Prepare startup reads" not in error and not saved.exists()
            finally:
                destination.write_bytes(catalog_bytes)

            # Only the calendar route carries over. The operator must supply the
            # local history again, authorize the bindings and sign in separately.
            local = [review, history["tool"], fresh]
            error = reject([*local, "another-project"], "confirmation did not match", catalog)
            assert "Type the exact project slug" in error and not saved.exists()
            assert "to sign in using your browser" not in error
            assert "/change 1" in error and f"catalog SHA-256 {digest}" in error
            replacement = [*local, "/change 1", calendar["tool"], "local replacement"]
            error = reject([*replacement, "wrong"], "confirmation did not match", catalog)
            assert error.count("Type the exact project slug") == 2 and not saved.exists()
            assert "local replacement" not in error
            alternate = root / "alternate"
            child = open_team([*replacement, source["project"], "/quit"], [*catalog, "--state-dir", alternate])
            assert child.returncode == 0 and "Team ready." in child.stdout, child.stderr
            edited = json.loads((alternate / "startup.json").read_bytes())
            assert "startup_http_reads" not in edited and "to sign in using your browser" not in child.stderr
            assert [row["data"]["text"] for row in edited["snapshots"]] == ["local replacement", fresh]
            child = open_team([*local, source["project"], SERVER, "/quit"], catalog)
            assert child.returncode == 0 and "Team ready." in child.stdout, child.stderr
            assert f"read catalog SHA-256 {digest}" in child.stderr
            assert child.stderr.count("Unique tool name") == 1
            assert child.stderr.count("One line of local text") == 1
            assert f"Type {SERVER} to sign in" in child.stderr
            for prompt in ("Hosted candidate number", "Canonical MCP URL", "Published tool name",
                           "Distinct MCP server name", "Reviewed read-only operation",
                           "Exact public arguments", "Verified account subject ID"):
                assert prompt not in child.stderr
        startup = saved.read_bytes()
        file["snapshots"][0]["data"] = {"text": fresh}
        assert json.loads(startup) == file and destination.read_bytes() == catalog_bytes
        args = deployment(saved, hashlib.sha256(startup).hexdigest())
        assert "Account authorized." in command("--startup-status", server)
        # The workflow and the subsequent restart use only the saved selection.
        setup = iter([review, review])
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
        payload = json.dumps(request)
        check_private(payload)
        assert PUBLIC_NEED not in payload and "https://example.org/read" not in payload
        tools = {tool.get("name") for tool in request["tools"]}
        assert not {"echo", "request_tool_grant"} & tools
        inputs = json.dumps(request["input"])
        assert "Community garden" not in inputs
        assert (echo in inputs) == (index == 3)
    assert any(item.get("type") == "function_call_output" and item.get("call_id") == "call_2"
               and echo in json.dumps(item) for item in model.calls[3]["input"])

    if guided:
        assert fresh in json.dumps(model.calls[1]["input"])
        assert all(excerpt not in json.dumps(call) for call in model.calls)
        assert saved.read_bytes() == startup
        assert saved.stat().st_mode & 0o077 == 0
        [selection] = state.rglob("selection.sqlite")
        other = selection.parent.parent / ("f" * 64)
        other.mkdir()
        reject([review], "Cannot recover a unique selection")
        other.rmdir()
        saved.write_bytes(startup + b" ")
        reject([review], "No matching deployment")
        saved.unlink()
        reject([review], "Missing startup.json")
        saved.write_bytes(startup)
    assert "Signed out locally." in command("--startup-logout", server)
    assert "Account sign-in required." in command("--startup-status", server)
    command("--interactive", refused=True)
    assert len(model.calls) == 4
    if server == FIND_SERVER:
        print("Verified disposable finder and selected calendar route.")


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
