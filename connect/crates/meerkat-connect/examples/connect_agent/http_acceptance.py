"""Driven by tests/connected_read/http_agent.rs against Core's loopback OAuth fixture."""
import hashlib
import http.server
import json
import os
from pathlib import Path
import runpy
import shutil
import sys
import tempfile
import threading
import types
from unittest.mock import patch
import xml.etree.ElementTree as xml
import zipfile

from acceptance import HERE, HISTORY, LOOPBACK, result, terminal
from demo import prepare
from workbook_acceptance import WORKBOOK, request

# portable_team/http_acceptance.py also imports a sibling named acceptance.
# Load that helper against the same portable_team module used by our provider.
with patch.dict(sys.modules, acceptance=types.SimpleNamespace(**LOOPBACK)):
    install_browser = runpy.run_path(str(HERE.parent / "portable_team/http_acceptance.py"))["install_browser"]


def checkpoint(label):
    print(label, flush=True)
    assert sys.stdin.readline() == "next\n"


def script(provider, echo):
    def first_attempt(message):
        checkpoint("before-selector")
        return {"channel": "other"}

    def tool_output(message, index):
        item, = (part for part in message["input"] if part.get("type") == "function_call_output"
                 and part["call_id"] == f"call_{index}")
        return json.dumps(item["output"])

    def approved(message):
        assert echo not in tool_output(message, 5)
        checkpoint("wrong-selector")
        return {"channel": "launch"}

    def write_workbook(message):
        # Core's fixture returns a constant echo. Only on success may the
        # model pass the numbers from the original user request to Excel.
        assert echo in tool_output(message, 6)
        checkpoint("approved-selector")
        return {"values": [12, 18, 24]}

    provider.calls, provider.paths = [], []
    provider.reads = {0: "find_connector", 1: "find_connector",
                      2: "request_connector", 3: "request_connector",
                      5: HISTORY, 6: HISTORY, 7: WORKBOOK}
    provider.arguments = {0: {"need": "Slack"}, 1: {"need": "Excel"},
                          2: request(0), 3: request(1), 5: first_attempt,
                          6: approved, 7: write_workbook}
    provider.replies = {4: "Please review both requests.", 8: "The workbook is ready."}


def verify_model(provider, count, private):
    assert provider.paths == ["/v1/responses"] * count
    for i, call in enumerate(provider.calls):
        names = {tool["name"] for tool in call["tools"]}
        assert (HISTORY in names) == (i >= 5) and (WORKBOOK in names) == (i >= 5)
        assert "echo" not in names
        payload = json.dumps(call)
        assert not any(value in payload for value in private)


def live_setup(root, env, config, provider, binary, endpoint, account, echo):
    # No Node, mirror, recipe, existing route or catalog entry. The citation
    # is never followed. Only the operator terminal supplies the actual route.
    args = [binary, "agent", "--config", config, "--model", "gpt-6.1-sol", "--continue-after-approval"]
    provider.paths, provider.calls = [], []
    lead = dict(need="Slack", provider="Hosted service", operation="echo",
                source="https://example.org/provider/docs", rationale="Check channel access.")
    provider.reads = {0: "find_connector", 1: "propose_connector", 3: "find_connector",
                      4: "request_connector", 6: "slack_echo"}
    def live_read(message):
        checkpoint("live-before-read")
        return {"channel": "launch"}

    provider.arguments = {0: {"need": "Slack"}, 1: lead, 3: {"need": "Slack"},
                          4: request(3), 6: live_read}
    provider.replies = {2: "Please review a new read.", 5: "Request ready.", 7: "Read complete."}
    with terminal(args, root, env, expect_exit=True) as send:
        assert "Please review a new read." in send("Check access to the launch channel.")
        assert result(provider.calls[1], 0)["candidates"] == []
        assert result(provider.calls[2], 1)["status"] == "submitted_for_review"

        def describe(operation):
            send("/http 1", b"Server name > ")
            send("slack", b"Verified read operation > ")
            if operation != "echo":
                assert "differs" in send(operation)
                return
            send(operation, b"Verified HTTP MCP endpoint > ")
            send(endpoint, b"Expected account subject > ")
            send(account, b"Resource ID > ")
            send("launch", b"Purpose ID > ")
            send("channel-report", b"Public read description > ")
            send("Read the Slack channel", b"Public argument > ")
            send("channel=launch", b"Public argument > ")
            summary = send("", b"Type accept slack > ")
            assert endpoint in summary and account in summary and "slack_echo" in summary

        describe("different")
        describe("echo")
        assert "Cancelled" in send("cancel")
        assert "Candidate 1" not in send("/list")
        describe("echo")
        assert "Request ready." in send("accept slack and continue")
        choice, = result(provider.calls[4], 3)["candidates"]
        assert choice["tool"] == "slack_echo" and '{"channel":"launch"}' in choice["description"]
        assert "AuthorizationRequired" in send("/account 1")
        send("/review 1", b"Type approve slack or deny slack > ")
        send("approve slack", b"Type login slack > ")
        checkpoint("live-before-login")
        send("login slack", b"Type connect slack > ")
        assert "No grant decision made" in send("cancel")
        assert len(provider.calls) == 6 and "Authorized" in send("/account 1")
        send("/review 1", b"Type approve slack or deny slack > ")
        send("approve slack", b"Type connect slack > ")
        checkpoint("live-before-connect")
        assert "Read complete." in send("connect slack")
        assert echo in json.dumps(provider.calls[7]["input"])
        checkpoint("live-after-read")
        assert "Authorized" in send("/account 1")
        send("/logout 1", b"Type logout slack > ")
        send("logout slack", b"Signed out locally. Closing session.\r\n")
    assert not list(root.glob("connect-agent-*"))
    assert len(provider.calls) == 8
    for index, message in enumerate(provider.calls):
        assert ("slack_echo" in {t["name"] for t in message["tools"]}) == (index >= 6)
        assert not any(s in json.dumps(message) for s in (account, endpoint, "/authorize?", "code_challenge=", "canary-"))
    checkpoint("live-complete")


def exercise(root, provider, binary, endpoint, account, echo):
    node = shutil.which(os.getenv("CONNECT_FIXTURE_NODE", "node"))
    if not node:
        raise SystemExit("Set CONNECT_FIXTURE_NODE to a Node 22.2+ executable")
    install_browser(root, endpoint)
    env = dict(HOME=str(root), TMPDIR=str(root), PATH=str(root), XDG_CONFIG_HOME=str(root / "config"),
               XDG_STATE_HOME=str(root / "state"), OPENAI_API_KEY="fixture-only")
    config = root / "loopback.toml"
    config.write_text(LOOPBACK["CONFIG"].format(port=provider.server_port))
    folder = root / "demo"
    pins = prepare(folder)
    output = folder / "output/launch.xlsx"
    route = root / "route.json"
    route.write_text(json.dumps(dict(server="slack", operation="echo", tool=HISTORY, url=endpoint,
                                     account=account, resource="launch", purpose="channel-report",
                                     public_arguments={"channel": "launch"},
                                     description="Slack launch numbers")))
    digest = hashlib.sha256(route.read_bytes()).hexdigest()
    private = [str(root), account, endpoint, digest, "canary-", "/authorize?", "code_challenge="]
    args = [binary, "agent", "--config", config, "--model", "gpt-6.1-sol", "--node", Path(node).resolve(),
            "--mirror", folder / "mirror", "--recipe", folder / "excel.json", pins["excel"],
            "--http-read", route, digest, "--continue-after-approval"]

    def review(send):
        pending = send("Confirm Slack launch access, then put 12, 18 and 24 and their sum into Excel.")
        assert "Please review both requests." in pending
        assert "/review 1" in pending and "/review 2" in pending
        candidate, = result(provider.calls[1], 0)["candidates"]
        assert candidate["effect"] == "read" and candidate["operation"] == "echo"
        assert '{"channel":"launch"}' in candidate["description"]
        for i, tool in enumerate([HISTORY, WORKBOOK]):
            receipt = result(provider.calls[i + 3], i + 2)
            assert receipt["tool"] == tool and receipt["phase"] == "open"
        send("/review 2", b"Type approve slack or deny slack > ")

    script(provider, echo)
    with terminal(args, root, env) as send:
        review(send)
        assert "Access denied." in send("deny slack")
    checkpoint("denied")
    verify_model(provider, 5, private)
    assert not output.exists()

    script(provider, echo)
    with terminal(args, root, env) as send:
        review(send)
        send("approve slack", b"Type login slack > ")
        checkpoint("before-login")
        login = send("login slack", b"Type connect slack > ")
        assert "canary-" not in login and "/authorize?" not in login
        assert "available to this agent" in send("connect slack")
        verify_model(provider, 5, private)
        send("/review 1", b"Type approve excel or deny excel > ")
        send("approve excel", b"Type install excel > ")
        send("install excel", b"Type launch excel > ")
        assert not output.exists() and len(provider.calls) == 5
        assert "The workbook is ready." in send("launch excel")
    verify_model(provider, 9, private)
    assert result(provider.calls[8], 7) == {"file": "launch.xlsx", "sum": 54}
    with zipfile.ZipFile(output) as archive:
        assert archive.testzip() is None
        sheet = xml.fromstring(archive.read("xl/worksheets/sheet1.xml"))
        assert [node.text for node in sheet.findall(".//{*}v")] == ["12", "18", "24", "54"]
    assert not list(root.glob("connect-agent-*"))
    live_setup(root, env, config, provider, binary, endpoint, account, echo)


if __name__ == "__main__":
    if not __debug__ or sys.platform != "linux" or len(sys.argv) != 5:
        raise SystemExit("Run through the Linux connected_read test with the agent-cli feature.")
    with tempfile.TemporaryDirectory() as tmp, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), LOOPBACK["Provider"]) as provider:
        worker = threading.Thread(target=provider.serve_forever)
        worker.start()
        try:
            exercise(Path(tmp), provider, *sys.argv[1:])
        finally:
            provider.shutdown()
            worker.join()
