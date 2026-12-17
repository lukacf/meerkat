"""Linux process exercise with Core's own loopback OAuth and MCP fixture."""
import hashlib
import http.server
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
from urllib.parse import urlsplit

from acceptance import CONFIG, HERE, MEMBER, PIN, TEAM, Provider


def run(root, model, binary, endpoint, account, echo):
    # The example launches the browser normally. Only this child sees
    # the test browser, which accepts the local fixture and its callback.
    peer = urlsplit(endpoint)
    assert peer.scheme == "http" and peer.hostname == "127.0.0.1" and peer.port
    browser = root / "xdg-open"
    browser.write_text(f"""#!{sys.executable}
import http.client
import sys
from urllib.parse import urlsplit

def visit(target):
    connection = http.client.HTTPConnection("127.0.0.1", target.port, timeout=5)
    connection.request("GET", target.path + "?" + target.query)
    return connection.getresponse()

start = urlsplit(sys.argv[1])
if (start.scheme, start.hostname, start.port, start.path) != ("http", "127.0.0.1", {peer.port}, "/authorize"):
    sys.exit(1)
response = visit(start)
if response.status != 307:
    sys.exit(1)
callback = urlsplit(response.getheader("location"))
if callback.scheme != "http" or callback.hostname != "127.0.0.1" or not callback.port:
    sys.exit(1)
visit(callback)
""")
    browser.chmod(0o700)
    env = dict(HOME=str(root), PATH=str(root), XDG_CONFIG_HOME=str(root / "config"),
               OPENAI_API_KEY="fixture-only")
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=model.server_port))
    doc = json.loads((HERE / "launch-brief.destination.json").read_bytes())
    doc["http_reads"][0].update(url=endpoint, account=account, raw_operation="echo")
    destination = root / "destination.json"
    destination.write_text(json.dumps(doc))
    args = [binary, "--team", TEAM, "--approved-sha256", PIN, "--project", "launch-brief",
            "--destination", destination, "--meerkat-config", config]
    report = json.loads(subprocess.check_output([*args, "--check"], env=env, cwd=root, timeout=15))
    digest = hashlib.sha256(destination.read_bytes()).hexdigest()
    assert report["destination_sha256"] == digest
    assert report["startup_reads"] == [{
        "identity": MEMBER, "operation": "messages.history", "resource": "launch-channel",
        "purpose": "weekly-summary", "tool": "launch_history"}]
    assert report["optional_reads"][0]["target"] == {
        "kind": "mcp_server", "server": "launch-documents", "tools": ["launch_decision"]}
    assert endpoint not in json.dumps(report) and account not in json.dumps(report)
    cmd = [*args, "--state-dir", root / "state", "--destination-sha256", digest, "--interactive"]

    def chat(*lines, command=cmd):
        child = subprocess.run(command, cwd=root, env=env, input="\n".join(lines) + "\n",
                               capture_output=True, text=True, timeout=60)
        output = child.stdout + child.stderr
        assert "/authorize" not in output and account not in output and "canary-" not in output
        assert child.returncode == 0, output
        return output

    first = chat("What do you need?", "/account 1", "/login 1", "/reads",
                 "Did login alone grant access?", "/grant 1", "launch_decision",
                 "/respawn 1", MEMBER, "Check the document.", "/quit")
    assert "Account sign-in required." in first and "Account authorized." in first, first
    assert "Active direct grants   0" in first and "next member build" in first, first
    assert "on the same session" in first, first
    # A different account on the same URL, server and tool must inherit
    # neither an authorized account nor a grant for the original mapping.
    original = destination.read_bytes()
    doc["http_reads"][0]["account"] = "other-fixture-subject"
    destination.write_text(json.dumps(doc))
    rejected = subprocess.run(cmd, cwd=root, env=env, input="/quit\n",
                              capture_output=True, text=True, timeout=15)
    assert rejected.returncode and "SHA-256" in rejected.stderr
    other = cmd.copy()
    other[other.index("--destination-sha256") + 1] = hashlib.sha256(destination.read_bytes()).hexdigest()
    isolated = chat("/account 1", "/reads", "/quit", command=other)
    assert "Account sign-in required." in isolated and "Active direct grants   0" in isolated, isolated
    destination.write_bytes(original)

    second = chat("/account 1", "/reads", "Read it again.", "/revoke 1", "Check access.", "/quit")
    assert "Account authorized." in second and "Active direct grants   1" in second, second
    assert "Revoked grant" in second, second
    third = chat("/account 1", "/reads", "Can you still read it?",
                 "/logout 1", "launch-documents", "/quit")
    assert "Account authorized." in third and "Active direct grants   0" in third, third
    assert "Signed out locally." in third, third
    fourth = chat("/account 1", "/quit")
    assert "Account sign-in required." in fourth, fourth

    assert len(model.calls) == 8, len(model.calls)
    assert model.paths == ["/v1/responses"] * 8
    for index, call in enumerate(model.calls):
        names = {t.get("name") for t in call["tools"]}
        assert "launch_history" in names and "request_tool_grant" not in names
        assert ("launch_decision" in names) == (index in (2, 3, 4, 5)), (index, names)
        payload = json.dumps(call)
        assert account not in payload and endpoint not in payload and "canary-" not in payload
        if index in (3, 5):
            assert any(item.get("call_id") == f"call_{index-1}" and
                       item.get("type") == "function_call_output" and echo in json.dumps(item)
                       for item in call["input"])
    assert "Test reply 3" in json.dumps(model.calls[4]["input"])


if __name__ == "__main__":
    if not __debug__ or sys.platform != "linux":
        raise SystemExit("Requires Linux and enabled assertions")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), Provider) as model:
        model.calls, model.paths, model.replies = [], [], {}
        model.reads = {2: "launch_decision", 4: "launch_decision"}
        worker = threading.Thread(target=model.serve_forever)
        worker.start()
        try:
            run(Path(tmp), model, *sys.argv[1:])
        finally:
            model.shutdown()
            worker.join()
