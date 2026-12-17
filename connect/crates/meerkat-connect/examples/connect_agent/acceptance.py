"""Exercise the interactive connector host with a loopback model and local MCPB.

Run python3 -B acceptance.py PATH_TO_CONNECT_AGENT with Node 22.2+ on PATH or
set CONNECT_FIXTURE_NODE to the executable. No public search or live Slack.
"""
import contextlib
import hashlib
import http.server
import json
import os
from pathlib import Path
import pty
import runpy
import select
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time


HERE = Path(__file__).resolve().parent
# Load the shared Responses API fixture by path. Both examples use acceptance.py.
LOOPBACK = runpy.run_path(str(HERE.parent / "portable_team/acceptance.py"))
GENERATOR = HERE.parents[1] / "tests/provisioning/fixtures/generate.py"
CONNECT = b"connect > "
HISTORY = "slack_channel_history"
SOURCE = "https://example.org/slack/releases"
FIND = {"need": "Slack"}
PROPOSAL = dict(need="Slack", provider="Slack", source=SOURCE,
                operation="channel_history", rationale="Read channel messages for a report.")


def software(root, env):
    subprocess.run([sys.executable, "-I", "-B", GENERATOR, root], env=env, cwd=root,
                   check=True, timeout=20)
    archive = (root / "slack/artifact.mcpb").read_bytes()
    digest = hashlib.sha256(archive).hexdigest()
    mirror = root / "mirror"
    mirror.mkdir(mode=0o700)
    (mirror / f"{digest}.mcpb").write_bytes(archive)

    # The host chooses every software field independently of the model.
    schema = {"type": "object", "properties": {"channel": {"type": "string", "enum": ["#launch"]}},
              "required": ["channel"], "additionalProperties": False}
    schema_bytes = json.dumps(schema, sort_keys=True, separators=(",", ":")).encode()
    recipe = dict(publisher="fixture", name="slack", version="1.0.0",
                  description="Read messages from the Slack fixture", license="fixture-only",
                  source=SOURCE, archive_url="https://example.org/slack/releases/slack.mcpb",
                  archive_digest=digest, entrypoint="server.mjs", arguments=[], configuration={},
                  operation="channel_history", schema_digest=hashlib.sha256(schema_bytes).hexdigest(),
                  effect="read", tool=HISTORY, duration_ms=600_000)
    path = root / "reviewed.json"
    path.write_text(json.dumps(recipe, sort_keys=True, indent=2))
    return mirror, path, hashlib.sha256(path.read_bytes()).hexdigest()


def result(request, index):
    item, = (row for row in request["input"]
             if row.get("type") == "function_call_output" and row["call_id"] == f"call_{index}")
    block, = item["output"]
    return json.loads(block["text"])


def script(server, *, preapproved=False):
    first = 0 if preapproved else 5
    read = first + 3

    # The request must use the candidate returned by this session's discovery.
    def request_access(request):
        candidate, = result(request, first)["candidates"]
        return {"id": candidate["id"]}

    def summarize(request):
        messages = result(request, read)["messages"]
        return "Launch messages: " + ", ".join(message["text"] for message in messages)

    server.calls, server.paths = [], []
    server.reads = {first: "find_connector", first + 1: "request_connector", read: HISTORY}
    server.arguments = {first: FIND, first + 1: request_access, read: {"channel": "#launch"}}
    server.replies = {first + 2: "Waiting for access approval.", read + 1: summarize}
    if not preapproved:
        server.reads.update({0: "find_connector", 1: "propose_connector", 3: "find_connector"})
        server.arguments.update({0: FIND, 1: PROPOSAL, 3: FIND})
        server.replies.update({2: "Waiting for software review.", 4: "No reviewed connector yet."})


@contextlib.contextmanager
def terminal(args, root, env, *, expect_failure=False, expect_exit=False):
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(args, stdin=slave, stdout=slave, stderr=slave,
                              start_new_session=True, cwd=root, env=env) as child:
            def exchange(line=None, expected=CONNECT):
                if line is not None:
                    data = (line + "\n").encode()
                    assert os.write(master, data) == len(data)
                output = bytearray()
                deadline = time.monotonic() + 60
                while not output.endswith(expected):
                    assert child.poll() is None, output
                    remaining = deadline - time.monotonic()
                    if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
                        raise TimeoutError(f"Missing {expected!r} after {output!r}")
                    chunk = os.read(master, 16384)
                    assert chunk, output
                    output.extend(chunk)
                    if output.endswith(CONNECT) and expected != CONNECT:
                        raise AssertionError(f"Expected {expected!r}, received {output!r}")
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
                    raise AssertionError((code, os.read(master, 65536)))
            finally:
                if child.poll() is None:
                    os.killpg(child.pid, signal.SIGKILL)
                    child.wait()
    finally:
        os.close(master)
        os.close(slave)


def request_and_review(send, server, first):
    assert len(server.calls) == first
    assert "Waiting for access approval." in send("Request access to the reviewed Slack read.")
    candidate, = result(server.calls[first + 1], first)["candidates"]
    assert candidate["operation"] == "channel_history" and candidate["tool"] == HISTORY
    assert candidate["effect"] == "read" and candidate["duration_ms"] == 600_000
    receipt = result(server.calls[first + 2], first + 1)
    assert receipt["phase"] == "open" and receipt["request_id"] and not receipt["joined"], receipt
    assert receipt["tool"] == HISTORY and receipt["duration_ms"] == 600_000
    send("/review 1", b"Type approve slack or deny slack > ")


def launch_and_read(send, server, read):
    send("launch slack")
    assert len(server.calls) == read
    assert "Launch messages: 12, 18, 24" in send("Read #launch.")
    assert result(server.calls[read + 1], read) == {
        "channel": "#launch", "messages": [{"text": "12"}, {"text": "18"}, {"text": "24"}]}


def check_calls(server, recipe, pin, read=None):
    expected = 3 if read is None else read + 2
    assert server.paths == ["/v1/responses"] * expected, server.paths
    for index, request in enumerate(server.calls):
        tools = {tool["name"] for tool in request["tools"]}
        assert {"find_connector", "propose_connector", "request_connector"} <= tools, tools
        assert (HISTORY in tools) == (read is not None and index >= read), (index, tools)
        assert "channel_history" not in tools
        assert str(recipe) not in json.dumps(request) and pin not in json.dumps(request)


def proposal_flow(args, root, env, server, recipe, pin):
    script(server)
    with terminal(args, root, env) as send:
        def select_recipe():
            send("/install 1", b"Reviewed recipe path > ")
            send(str(recipe), b"Approved recipe SHA-256 > ")

        assert not server.calls
        assert "Waiting for software review." in send("Find a Slack connector for channel history.")
        assert result(server.calls[1], 0)["candidates"] == []
        assert result(server.calls[2], 1)["status"] == "submitted_for_review"

        select_recipe()
        refusal = send(hashlib.sha256(recipe.read_bytes() + b"\n").hexdigest())
        assert "SHA-256" in refusal and "Type install" not in refusal, refusal
        assert len(server.calls) == 3
        assert "No reviewed connector yet." in send("Look for Slack again.")
        assert result(server.calls[4], 3)["candidates"] == []

        select_recipe()
        send(pin, b"Type install slack > ")
        send("install slack")
        request_and_review(send, server, first=5)
        send("approve slack", b"Type launch slack > ")
        launch_and_read(send, server, read=8)
    check_calls(server, recipe, pin, read=8)
    print("Verified the empty catalog, pin refusal, reviewed install, access approval and Slack read.")


def preapproved_flow(args, root, env, server, recipe, pin, node, mirror):
    # Keep the real archive out of the mirror until the operator elects to install.
    archive, = mirror.glob("*.mcpb")
    withheld = archive.rename(root / "withheld.mcpb")
    starts = root / "node-starts"
    launcher = root / "node"
    launcher.write_text(
        '#!/bin/sh\n'
        f'printf "%s\\n" "$1" >> {shlex.quote(str(starts))} || exit 1\n'
        f'exec {shlex.quote(str(node))} "$@"\n')
    launcher.chmod(0o700)
    args = [*args, "--node", launcher, "--recipe", recipe, pin]

    def uninstalled():
        assert not starts.exists(), "Node ran before the launch confirmation"
        assert not any(root.rglob("server.mjs")), "Software was installed before confirmation"

    script(server, preapproved=True)
    with terminal([*args, "--continue-after-approval"], root, env) as send:
        request_and_review(send, server, first=0)
        uninstalled()
        denial = send("deny slack")
        assert "Access denied." in denial and "Type install" not in denial, denial
        uninstalled()
    check_calls(server, recipe, pin)

    script(server, preapproved=True)
    with terminal(args, root, env) as send:
        request_and_review(send, server, first=0)
        send("approve slack", b"Type install slack > ")
        uninstalled()
        withheld.rename(archive)
        send("install slack", b"Type launch slack > ")
        assert any(root.rglob("server.mjs")) and not starts.exists()
        assert "No decision made" in send("cancel")
        assert not starts.exists() and len(server.calls) == 3
        send("/review 1", b"Type approve slack or deny slack > ")
        send("approve slack", b"Type launch slack > ")
        launch_and_read(send, server, read=3)
        assert any(line.endswith("/server.mjs") for line in starts.read_text().splitlines())
    check_calls(server, recipe, pin, read=3)
    print("Verified discovery, denial without installation, launch cancellation and review retry.")


def exercise(binary, root, server):
    node = shutil.which(os.getenv("CONNECT_FIXTURE_NODE", "node"))
    if not node:
        raise SystemExit("Set CONNECT_FIXTURE_NODE to a Node 22.2+ executable")
    node = Path(node).resolve()
    env = dict(HOME=str(root), PATH=os.defpath, TMPDIR=str(root), XDG_CONFIG_HOME=str(root / "config"),
               XDG_STATE_HOME=str(root / "state"), OPENAI_API_KEY="fixture-only")
    mirror, recipe, pin = software(root, env)
    config = root / "loopback.toml"
    config.write_text(LOOPBACK["CONFIG"].format(port=server.server_port))
    args = [binary, "--config", config, "--model", "gpt-6.1-sol", "--mirror", mirror]
    # Core chooses native search or a search helper. Check the actual
    # model-facing surface, with no search queries executed by the fixture.
    for enabled in (False, True):
        server.calls, server.paths, server.reads, server.replies = [], [], {}, {}
        with terminal([*args, "--node", node, *(["--web-search"] if enabled else [])], root, env) as send:
            assert "Test reply" in send("Which public research tools are available?")
        request, = server.calls
        search = [tool for tool in request["tools"]
                  if tool.get("name") == "web_search" or tool["type"].startswith("web_search")]
        assert bool(search) == enabled, (enabled, [(t["type"], t.get("name")) for t in request["tools"]])
    print("Verified optional Core search exposure with no public query.")
    proposal_flow([*args, "--node", node], root, env, server, recipe, pin)
    preapproved_flow(args, root, env, server, recipe, pin, node, mirror)


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 2:
        raise SystemExit("Usage: python3 -B acceptance.py PATH_TO_CONNECT_AGENT")
    with tempfile.TemporaryDirectory() as tmp, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), LOOPBACK["Provider"]) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), Path(tmp).resolve(), server)
        finally:
            server.shutdown()
            worker.join()
