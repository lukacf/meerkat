"""Exercise the local example with a scripted Responses API on loopback."""
import contextlib
import http.server
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import threading


HERE = Path(__file__).resolve().parent
TEAM = HERE.parents[1] / "tests/fixtures/portable/team.json"
PIN = "705e7373d5bc8b44ca96e5112e65637e036187ec03d062d28ddc3bad10a477d9"
MEMBER = "researcher:main"
CONFIG = """
[realm.global]
default_binding = "loopback"

[realm.global.backend.fixture]
provider = "openai"
backend_kind = "openai_api"
base_url = "http://127.0.0.1:{port}"

[realm.global.auth.fixture]
provider = "openai"
auth_method = "api_key"
source = {{ kind = "env", env = "OPENAI_API_KEY" }}

[realm.global.binding.loopback]
backend_profile = "fixture"
auth_profile = "fixture"
"""


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        index = len(self.server.calls)
        self.server.calls.append(request)
        self.server.paths.append(self.path)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def event(kind, **fields):
            self.wfile.write(b"data: " + json.dumps(dict(type=kind, **fields)).encode() + b"\n\n")

        if index in (0, 2):
            item = dict(type="function_call", id=f"fc_{index}", call_id=f"call_{index}",
                        name="launch_history" if index == 0 else "launch_decision")
            event("response.output_item.added", output_index=0,
                  item=dict(item, status="in_progress", arguments=""))
            event("response.function_call_arguments.delta", output_index=0,
                  item_id=item["id"], delta="{}")
            event("response.function_call_arguments.done", output_index=0,
                  item_id=item["id"], arguments="{}")
            event("response.output_item.done", output_index=0,
                  item=dict(item, status="completed", arguments="{}"))
        else:
            event("response.output_text.delta", delta=f"Test reply {index}")
        event("response.completed", response=dict(status="completed", output=[],
              usage=dict(input_tokens=10, output_tokens=5)))


@contextlib.contextmanager
def boot(cmd, env):
    with subprocess.Popen(cmd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          text=True, cwd=env["HOME"]) as child:
        def call(method, **params):
            line = json.dumps(dict(jsonrpc="2.0", id=1, method="meta/" + method, params=params))
            child.stdin.write(line + "\n")
            child.stdin.flush()
            if not select.select([child.stdout], [], [], 80)[0]:
                raise TimeoutError(method)
            response = json.loads(child.stdout.readline())
            assert response["id"] == 1
            assert "error" not in response, response
            return response["result"]
        try:
            yield call
        finally:
            child.stdin.close()
            try:
                code = child.wait(timeout=30)
                assert code == 0
            except subprocess.TimeoutExpired:
                child.kill()
                raise


def turn(call, text):
    sent = call("send", identity=MEMBER, content=text, track_turn=True)
    result = call("wait_for_turn", identity=MEMBER, ticket=sent["turn"]["ticket"], timeout_ms=20000)
    assert result["state"] == "completed", result
    assert result["identity"] == MEMBER
    return result["output"]


def run(binary, root, server):
    env = dict(HOME=str(root), PATH=os.defpath, XDG_CONFIG_HOME=str(root / "config"),
               OPENAI_API_KEY="fixture-only", RUST_MIN_STACK="16777216")
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=server.server_port))
    cmd = [binary, "--team", TEAM, "--approved-sha256", PIN, "--project", "launch-brief",
           "--snapshots", HERE / "launch-brief.snapshots.json", "--meerkat-config", config,
           "--state-dir", root / "state"]
    with boot(cmd, env) as call:
        agents = call("identity/list")["agents"]
        assert [agent["name"] for agent in agents] == [MEMBER]
        assert turn(call, "Read the launch discussion.") == "Test reply 1"
        session = call("status_identity", identity=MEMBER)["session_id"]
        assert session
        receipt = call("tool_grants/grant", identity=MEMBER,
                       target=dict(kind="tool", name="launch_decision"),
                       duration_ms=600000, reason="Read the launch date")
        assert receipt["grant"]["status"] == "active"
    with boot(cmd, env) as call:
        assert turn(call, "Read the decision.") == "Test reply 3"
        assert call("status_identity", identity=MEMBER)["session_id"] == session
        revoked = call("tool_grants/revoke", grant_id=receipt["grant"]["grant_id"], reason="Done")
        assert revoked["changed"] and revoked["grant"]["status"] == "revoked"
        assert turn(call, "Check available tools.") == "Test reply 4"

    requests = server.calls
    assert server.paths == ["/v1/responses"] * 5, server.paths
    for i, request in enumerate(requests):
        names = {t.get("name") for t in request["tools"]}
        assert "launch_history" in names
        assert ("launch_decision" in names) == (i in (2, 3))
    assert "All six routes" in json.dumps(requests[1]["input"])
    assert "Test reply 1" in json.dumps(requests[2]["input"])
    assert "Friday morning" not in json.dumps(requests[2]["input"])
    assert "Friday morning" in json.dumps(requests[3]["input"])
    print("Passed startup read, resumed operator-approved read, revocation and three attributed turns.")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so the acceptance checks execute.")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), Provider) as server:
        server.calls = []
        server.paths = []
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            run(Path(sys.argv[1]).resolve(), Path(tmp), server)
        finally:
            server.shutdown()
            worker.join()
