"""Exercise /connect against the loopback model and Core OAuth/MCP fixtures."""
import hashlib
import http.server
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading

from acceptance import CONFIG, MEMBER, PIN, TEAM, Provider
from busy_acceptance import prompt
from forge_acceptance import operator_environment
from http_acceptance import install_browser
from playtest_acceptance import wait_for


PROJECT = "launch-brief"
SERVER = "connect-1"
TOOL = "project_documents"
ARGUMENTS = {"document": "agenda"}
NEED = "Read public document agenda"
QUESTION = "What do you need?"
EXCERPT = "fresh excerpt"
REPLY = (f"Need dates.\nPublic search {NEED}\n"
         f"Please find documents.read on project-documents for decision-context ({MEMBER}).")
LEAD = dict(provider="Example Calendar", source="https://example.org/read", operation="echo",
            rationale="Reads one document", public_arguments=ARGUMENTS)


def run(root, model, binary, endpoint, account, echo):
    install_browser(root, endpoint)
    env = operator_environment(root)
    env["PATH"] = str(root)
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=model.server_port))
    state = root / "state"
    launch = [binary, "open", TEAM, "--state-dir", state, "--meerkat-config", config]
    model.calls, model.paths = [], []
    model.replies = dict.fromkeys((1, 2, 3), json.dumps(LEAD))
    model.replies.update({0: REPLY, 5: "First agenda read.", 7: "Second agenda read."})
    model.reads = {4: TOOL, 6: TOOL}
    model.arguments = {4: ARGUMENTS, 6: ARGUMENTS}
    review = f"{PROJECT} {PIN}"
    reads = state / "reads"

    def private_check(text):
        for marker in (account, endpoint, "/authorize", "canary-", EXCERPT):
            assert marker not in text, "private data escaped setup"

    def open_team(*lines, refuse=False):
        count = len(model.calls)
        child = subprocess.run(launch, cwd=root, env=env, input="\n".join([review, *lines, "/quit", ""]),
                               text=True, capture_output=True, timeout=90)
        private_check(child.stdout + child.stderr)
        if refuse:
            assert child.returncode and "Error:" in child.stderr, child.stderr
            assert "Team ready." not in child.stdout and len(model.calls) == count
        else:
            assert child.returncode == 0 and child.stdout.count("Team ready.") == 1, child.stderr
        return child

    # The member can suggest a public phrase. Only the operator sends it to the
    # finder and supplies the verified endpoint, operation and account.
    with subprocess.Popen([*launch, "--find-reads", "gpt-5.4"], cwd=root, env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
        def send(*lines):
            child.stdin.write(("\n".join(lines) + "\n").encode())
            child.stdin.flush()

        def command(*lines):
            send(*lines)
            text = prompt(child, 80)
            private_check(text)
            return text

        def challenge(description):
            send("/connect 1", description, "find", "url", endpoint, "echo", "use", account)
            text = wait_for(child, b" to declare this update or press Enter to cancel > ")
            private_check(text)
            assert "Type find to" in text and LEAD["source"] in text
            assert all(value in text for value in (MEMBER, TOOL, SERVER, "agenda"))
            [answer] = re.findall(r"Type (connect [0-9a-f]{64}) to declare this update", text)
            return answer

        try:
            initial = command(review, "launch_history", EXCERPT, PROJECT)
            assert initial.count("Team ready.") == 1, initial
            reply, hint = command(QUESTION).split(f'Agent "{MEMBER}"  ', 1)[1].split("\n", 1)
            assert json.loads(reply) == REPLY and "/connect 1" in hint
            assert len(model.calls) == 1

            # Decline disclosure. Any pasted answers are discarded, including
            # private fields that might otherwise become messages.
            stopped = command("/connect 1", "suggested", "cancel", endpoint, account, "/resume-chat")
            assert "Type find to" in stopped and "/resume-chat" in stopped and len(model.calls) == 1

            # Even identical routes require a fresh confirmation. A cancelled
            # or stale answer cannot publish a file, change the team or grant.
            stale = challenge("suggested")
            assert "Cancelled" in command("")
            retry = challenge(NEED)
            assert retry != stale and "Cancelled" in command(stale)
            assert not list(reads.glob("*.json"))
            assert "Needs setup" in command("/reads") and len(model.calls) == 3
            current = challenge("suggested")
            assert current not in (stale, retry)
            ready = command(current)
            assert ready.count("Meta updated the team definition from epoch 1 to 2.") == 1, ready
            assert ready.count("Team ready.") == 1, ready
            send("/account 1", "/reads", "/login 1", "/reads", "/grant 1", TOOL,
                 "/respawn 1", MEMBER, "/reads", "Check the agenda.", "/quit")
            updated = child.communicate(timeout=90)[0].decode()
            private_check(updated)
            assert child.returncode == 0, updated
        finally:
            if child.poll() is None:
                child.kill()
    before, after = updated.split("Account authorized.")
    assert "Account sign-in required." in before and "Active direct grants   0" in before
    unsigned, granted = after.split("Granted for ten minutes.")
    assert "Active direct grants   0" in unsigned and "Active direct grants   1" not in before + unsigned
    assert f"Meta rebuilt {MEMBER} on the same session" in granted and "First agenda read." in granted
    assert "Exact public arguments" in updated and "agenda" in updated
    grants = re.findall(r"Active direct grants   1\s+(\S+) about ", granted)
    assert len(set(grants)) == 1
    assert len(model.calls) == 6
    for finder in model.calls[1:4]:
        assert finder["model"] == "gpt-5.4" and not finder.get("tools")
        assert NEED in json.dumps(finder["input"])
        payload = json.dumps(finder)
        for marker in (QUESTION, "Need dates.", "Please find", PROJECT, PIN, MEMBER, "documents.read",
                       "project-documents", "decision-context", "launch-channel", "weekly-summary",
                       "launch_history", "Prepare the weekly launch brief", TOOL, SERVER, LEAD["source"]):
            assert marker not in payload, "the finder received private team context"

    # The saved addition is a private, ordinary destination document. A second
    # file with a valid digest and a conflicting account has no selection.
    [path] = reads.glob("*.json")
    data = path.read_bytes()
    assert path.name == hashlib.sha256(data).hexdigest() + ".json"
    assert path.stat().st_mode & 0o777 == 0o600
    route = dict(member=MEMBER, operation="documents.read", resource="project-documents",
                 purpose="decision-context", tool=TOOL, server=SERVER, raw_operation="echo",
                 public_arguments=ARGUMENTS, url=endpoint, account=account)
    assert json.loads(data) == dict(project=PROJECT, http_reads=[route])
    extra = json.dumps(dict(project=PROJECT, http_reads=[dict(route, account="canary-extra")])).encode()
    other = reads / (hashlib.sha256(extra).hexdigest() + ".json")
    other.write_bytes(extra)
    other.chmod(0o600)
    path.write_bytes(data + b" ")
    open_team(refuse=True)
    path.unlink()
    open_team(refuse=True)
    path.write_bytes(data)
    path.chmod(0o600)

    # Reopen using only the team and state. The same grant and conversation
    # must survive both the live rebuild and a full process restart.
    second = open_team("/account 1", "/reads", "Read it again.", "/revoke 1", "/reads",
                       "/logout 1", SERVER, "/account 1")
    assert "Meta updated" not in second.stderr and "Granted for ten minutes." not in second.stdout
    active, revoked = second.stdout.split(f'Revoked grant {grants[0]}.')
    assert "Account authorized." in active and "Second agenda read." in active
    assert f"Active direct grants   1\n  {grants[0]} " in active
    assert "Active direct grants   0" in revoked and "Signed out locally." in revoked
    assert "Account sign-in required." in revoked
    assert path.read_bytes() == data and other.read_bytes() == extra

    assert model.paths == ["/v1/responses"] * 8
    for index, request in enumerate(model.calls):
        payload = json.dumps(request)
        private_check(payload)
        if index in (1, 2, 3):
            continue
        names = {tool.get("name") for tool in request["tools"]}
        assert "launch_history" in names and not {"echo", "request_tool_grant"} & names
        assert (TOOL in names) == (index >= 4)
        assert LEAD["source"] not in payload
        context = json.dumps(request["input"])
        if index in (4, 6):
            assert QUESTION in context and "Need dates." in context
        if index in (5, 7):
            assert any(item.get("type") == "function_call_output" and
                       item.get("call_id") == f"call_{index - 1}" and echo in json.dumps(item)
                       for item in request["input"])
    assert "First agenda read." in json.dumps(model.calls[6]["input"])
    print("Verified /connect through live read, restart and revocation.")


if __name__ == "__main__":
    if not __debug__ or sys.platform != "linux":
        raise SystemExit("Requires Linux and enabled assertions")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), Provider) as model:
        worker = threading.Thread(target=model.serve_forever)
        worker.start()
        try:
            run(Path(tmp), model, *sys.argv[1:])
        finally:
            model.shutdown()
            worker.join()
