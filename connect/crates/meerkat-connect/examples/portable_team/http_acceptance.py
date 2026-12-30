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

from acceptance import ASK, CONFIG, HERE, HINT, MEMBER, PIN, TEAM, Provider, ask_for_configured_read


def install_browser(root, endpoint):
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


def run(root, model, binary, endpoint, account, echo):
    install_browser(root, endpoint)
    env = dict(HOME=str(root), PATH=str(root), XDG_CONFIG_HOME=str(root / "config"),
               OPENAI_API_KEY="fixture-only")
    config = root / "loopback.toml"
    config.write_text(CONFIG.format(port=model.server_port))
    doc = json.loads((HERE / "launch-brief.destination.json").read_bytes())
    example = HERE / "launch-brief.github.json"
    read = json.loads(example.read_bytes())["http_reads"][0]
    arguments = read["public_arguments"]

    def select_recipe(request):
        listed = next(item for item in request["input"] if item.get("call_id") == "call_0"
                      and item.get("type") == "function_call_output")
        block, = listed["output"]
        page = json.loads(block["text"])
        item, = [entry for entry in page["entries"] if entry["identity"] == read["hosted"]["identity"]]
        assert item["library_digest"] == read["hosted"]["library_digest"]
        return {key: item[key] for key in ("identity", "digest", "library_digest")}

    def suggest_recipe(request):
        inspected = next(item for item in request["input"] if item.get("call_id") == "call_1"
                         and item.get("type") == "function_call_output")
        block, = inspected["output"]
        choice, = json.loads(block["text"])["review_options"]
        reference = choice.pop("reference")
        assert choice == dict(member=MEMBER, operation=read["operation"], resource=read["resource"],
                              purpose=read["purpose"], strategy=read["hosted"]["strategy"])
        assert reference.startswith(f"read-{MEMBER}/") and len(reference.split("/")[-1]) == 64
        return f"{ASK} Please review {reference}"

    model.replies[2] = suggest_recipe
    model.replies[3] = ask_for_configured_read
    model.arguments = {0: {"limit": 20}, 1: select_recipe, 5: arguments, 7: dict(reversed(list(arguments.items())))}
    doc["http_reads"][0].update(url=endpoint, account=account, raw_operation="echo",
                                public_arguments=arguments)
    other_account = "other-fixture-subject"
    decision = dict(identity=MEMBER, operation="documents.read", resource="project-documents",
                    purpose="decision-context")
    target = dict(kind="mcp_server", server="launch-documents", tools=["launch_decision"])

    def command(destination):
        return [binary, "--team", TEAM, "--approved-sha256", PIN, "--project", doc["project"],
                "--destination", destination, "--meerkat-config", config]

    def checked(destination, *additions, configured=True, draft_report=None):
        args = command(destination)
        digest = hashlib.sha256(destination.read_bytes()).hexdigest()
        pins = ["--destination-sha256", digest]
        digests = []
        for addition in additions:
            args.extend(["--add-reads", addition])
            pin = hashlib.sha256(addition.read_bytes()).hexdigest()
            digests.append(pin)
            pins.extend(["--add-reads-sha256", pin])
        output = subprocess.check_output([*args, "--check"], env=env, cwd=root, timeout=15, text=True)
        assert endpoint not in output and account not in output and other_account not in output
        report = json.loads(output)
        if draft_report is not None:
            assert report == draft_report
        assert report["destination_sha256"] == digest
        assert report["add_reads_sha256"] == digests
        assert report["startup_reads"] == [{
            "identity": MEMBER, "operation": "messages.history", "resource": "launch-channel",
            "purpose": "weekly-summary", "tool": "launch_history"}]
        assert report["unconfigured_reads"] == ([] if configured else [decision])
        expected = json.loads(additions[-1].read_bytes()) if additions else json.loads(destination.read_bytes())
        assert report["hosted_recipes"] == []
        assert report["optional_reads"] == ([dict(decision, target=target,
            public_arguments=expected["http_reads"][0]["public_arguments"])] if configured else [])
        return [*args, *pins, "--state-dir", root / "state", "--interactive"]

    def interactive(command, *lines):
        child = subprocess.run(command, cwd=root, env=env, input="\n".join(lines) + "\n",
                               capture_output=True, text=True, timeout=60)
        output = child.stdout + child.stderr
        assert "/authorize" not in output and "canary-" not in output
        assert account not in output and other_account not in output and endpoint not in output
        assert child.returncode == 0, output
        return child

    def chat(command, *lines):
        return interactive(command, *lines).stdout

    def rejected(command, message=None):
        result = subprocess.run(command, cwd=root, env=env, input="/quit\n",
                                capture_output=True, text=True, timeout=15)
        assert result.returncode == 1 and "Error:" in result.stderr
        assert "Team ready." not in result.stdout
        assert account not in result.stderr and other_account not in result.stderr
        if message:
            assert message in result.stderr, result.stderr

    # The team can start and ask about a logical scope before a destination
    # supplies a route. Its ordinary reply survives the clean process exit.
    base = HERE / "launch-brief.discovery.json"
    # Verify the shipped example against the compiled inventory offline.
    candidates = json.loads(subprocess.check_output([binary, "hosted-reads"], env=env, cwd=root, timeout=15))
    (index, selected), = [(i, entry) for i, entry in enumerate(candidates, 1)
                          if entry["hosted"] == read["hosted"]]

    def draft(path, route, *, cancel=False):
        source = [str(index)] if "hosted" in route else ["url", route["url"]]
        lines = ["1", *source, route["tool"], route["server"], route["raw_operation"],
                 json.dumps(route["public_arguments"]), route["account"],
                 "cancel" if cancel else route["tool"]]
        existing = path.read_bytes() if path.exists() else None
        result = subprocess.run([*command(base), "--check", "--draft-read", path],
                                env=env, cwd=root, timeout=15, capture_output=True,
                                text=True, input="\n".join(lines) + "\n")
        output = result.stdout + result.stderr
        assert endpoint not in output and route["account"] not in output
        if existing is not None:
            assert result.returncode != 0 and path.read_bytes() == existing
            return
        if cancel:
            assert not path.exists() and not result.stdout
            return
        assert result.returncode == 0, result.stderr
        assert result.stderr.strip(), "expected operator prompts on stderr"
        assert path.is_file() and path.stat().st_mode & 0o777 == 0o600
        data = path.read_bytes()
        assert json.loads(data) == dict(project=doc["project"], http_reads=[route])
        report = json.loads(result.stdout)
        assert report["add_reads_sha256"] == [hashlib.sha256(data).hexdigest()]
        return report

    hosted = root / "github.json"
    preview = draft(hosted, read)
    assert json.loads(hosted.read_bytes()) == json.loads(example.read_bytes())
    assert preview == json.loads(subprocess.check_output(
        [*command(base), "--add-reads", hosted, "--check"], env=env, cwd=root, timeout=15))
    assert preview["hosted_discovery"] == [MEMBER]
    assert preview["hosted_recipes"] == [dict(selected, identity=MEMBER, tool=read["tool"])]
    assert preview["optional_reads"] == [dict(decision, target=target, public_arguments=arguments)]
    draft(hosted, doc["http_reads"][0])  # A different draft cannot overwrite the first.
    assert not (root / "state").exists() and not model.calls
    initial = checked(base, configured=False)
    reply = chat(initial, "What do you need?", "/quit")
    assert ASK in reply
    member_reply = json.loads(reply.split(f'Agent "{MEMBER}"  ', 1)[1].splitlines()[0])
    reference = member_reply.split("Please review ", 1)[1]
    assert reference.startswith(f"read-{MEMBER}/") and len(reference.split("/")[-1]) == 64, reply
    request, listed, inspected = model.calls
    assert selected["endpoint"] in json.dumps(inspected["input"])
    assert read["hosted"]["library_digest"] in json.dumps(listed["input"])
    assert "documents.read on project-documents for decision-context" in json.dumps(request["input"])
    assert "launch_decision" not in json.dumps(request) and "example-org" not in json.dumps(request)

    # Paste the agent's exact reference in a fresh host. The operator
    # supplies every route detail. Saving the draft leaves the team unchanged.
    suggested = root / "suggested.json"
    fields = [read["tool"], read["server"], read["raw_operation"],
              json.dumps(arguments), read["account"], read["tool"]]
    result = interactive(initial, f"/prepare-read {suggested}", reference, *fields,
                         "", "/reads", "/quit")
    assert selected["endpoint"] in result.stderr
    assert read["account"] not in result.stdout + result.stderr
    assert json.loads(suggested.read_bytes()) == json.loads(hosted.read_bytes())
    assert "Needs setup" in result.stdout and "Meta updated" not in result.stderr
    saved = root / "offline.json"
    subprocess.run([*command(base), "--check", "--draft-read", saved], env=env, cwd=root,
                   input="\n".join([reference, *fields, ""]), text=True, timeout=15,
                   capture_output=True, check=True)
    assert saved.read_bytes() == suggested.read_bytes()
    invalid = root / "invalid.json"
    # On an early error the rest of a pasted draft must never become
    # messages or commands for the running team.
    refused = interactive(initial, f"/prepare-read {invalid}", reference + "0",
                          *fields, "/grant 1", "/resume-chat", "/reads", "/quit")
    assert "unknown reference" in refused.stdout and "Needs setup" in refused.stdout
    assert not invalid.exists() and len(model.calls) == 3
    assert read["account"] not in refused.stdout + refused.stderr
    for sources, token in ((command(base), reference + "0"),
                           (command(HERE / "launch-brief.history.json"), reference),
                           ([*command(base), "--add-reads", hosted], reference)):
        refused = subprocess.run([*sources, "--check", "--draft-read", invalid],
                                 env=env, cwd=root, input=token + "\n", text=True,
                                 timeout=15, capture_output=True)
        assert refused.returncode and not invalid.exists() and not refused.stdout
        assert "unknown reference" in refused.stderr or "no unconfigured" in refused.stderr

    addition = root / "documents.json"
    draft(addition, doc["http_reads"][0], cancel=True)
    report = draft(addition, doc["http_reads"][0])
    original_bytes = addition.read_bytes()
    routes = json.loads(original_bytes)
    cmd = checked(base, addition, draft_report=report)
    rejected(cmd, "--apply-reads-at 1")
    rejected([*cmd, "--apply-reads-at", "2"], "--apply-reads-at 1")
    # Start without the route. Each rejected live addition must leave the
    # same team serving /reads. Accept the exact draft in this process.
    digest, = report["add_reads_sha256"]
    add = f"/add-read {digest} {addition}"
    live = interactive(initial,
                       f"/add-read {'0' * 64} {addition}", "/reads",
                       add, "apply 2", "/reads",
                       add, "apply 1",
                       "Can you read it after configuration?", "/account 1", "/reads",
                       "/login 1", "/reads", "Did login alone grant access?",
                       "/grant 1", "launch_decision", "/grant 1",
                       "/respawn 1", MEMBER, "/reads", "Check the document.", "/quit")
    update = "Meta updated the team definition from epoch 1 to 2."
    assert live.stderr.count(update) == 1, live.stderr
    assert live.stdout.count("Team ready.") == 2, live.stdout
    _, unchanged, first = live.stdout.split("Team ready.")
    assert unchanged.count(f"Needs setup   {MEMBER} may request documents.read") == 2, unchanged
    assert "Needs setup" not in first and first.count(HINT) == 1, first
    hint = first.split(HINT)[1].split("operator >")[0]
    assert f"1. {MEMBER} may request documents.read" in hint and "example-org" in hint, hint
    assert "launch-documents" in hint and "launch_decision" in hint, hint
    assert endpoint not in hint and account not in hint, hint
    # Requesting the same grant again must preserve the one active grant.
    assert first.count("Granted for ten minutes.") == 1, first
    granted = first.split("Granted for ten minutes.")[1]
    counts = [line.split()[-1] for line in granted.splitlines() if "Active direct grants" in line]
    assert counts == ["1", "1", "1"], granted
    before, authorized, after = first.partition("Account authorized.")
    assert "Account sign-in required." in before and "Active direct grants   0" in before, first
    assert authorized and "Active direct grants   0" in after, first
    assert "next member build" in after and "on the same session" in after, first
    recovered = json.dumps(model.calls[3]["input"])
    assert "What do you need?" in recovered and ASK in recovered
    assert "Exact public arguments" in first and "example-org" in first
    guidance = [message for message in model.calls[5]["input"] if message.get("role") == "system"]
    assert "example-org" in json.dumps(guidance), "missing reviewed selectors on rebuild"

    # The original state now requires this exact addition. Even a valid,
    # separately reviewed change to its account cannot replace it.
    rejected(initial)
    other_routes = [dict(doc["http_reads"][0], account=other_account)]
    addition.write_text(json.dumps(dict(routes, http_reads=other_routes)))
    rejected(cmd, "SHA-256")
    rejected(checked(base, addition))
    moved = dict(doc["http_reads"][0], public_arguments=dict(arguments, issue_number=43))
    addition.write_text(json.dumps(dict(routes, http_reads=[moved])))
    rejected(checked(base, addition), "previously pinned")
    addition.write_bytes(original_bytes)
    second = chat(cmd, "/account 1", "/reads", "Read it again.", "/revoke 1", "Check access.", "/quit")
    assert "Account authorized." in second and "Active direct grants   1" in second, second
    assert "Revoked grant" in second, second
    third = chat(cmd, "/account 1", "/reads", "Can you still read it?",
                 "/logout 1", "launch-documents", "/quit")
    assert "Account authorized." in third and "Active direct grants   0" in third, third
    assert "Signed out locally." in third, third
    fourth = chat(cmd, "/account 1", "/quit")
    assert "Account sign-in required." in fourth, fourth

    # A complete destination has its own state. A different account on the
    # same URL, server and tool inherits neither login nor grant.
    full = root / "destination.json"
    full.write_text(json.dumps(doc))
    original = checked(full)
    signed_in = chat(original, "/login 1", "/grant 1", "launch_decision", "/quit")
    assert "Account authorized." in signed_in and "next member build" in signed_in, signed_in
    full.write_text(json.dumps(dict(doc, http_reads=other_routes)))
    rejected(original, "SHA-256")
    isolated = chat(checked(full), "/account 1", "/reads", "/quit")
    assert "Account sign-in required." in isolated and "Active direct grants   0" in isolated, isolated
    full.write_text(json.dumps(doc))
    restored = chat(original, "/account 1", "/reads", "/quit")
    assert "Account authorized." in restored and "Active direct grants   1" in restored, restored

    assert len(model.calls) == 11, len(model.calls)
    assert model.paths == ["/v1/responses"] * 11
    for index, call in enumerate(model.calls):
        names = {t.get("name") for t in call["tools"]}
        assert "launch_history" in names and "request_tool_grant" not in names
        assert {"list_integration_recipes", "read_integration_recipe"} <= names
        assert ("launch_decision" in names) == (index in (5, 6, 7, 8)), (index, names)
        payload = json.dumps(call)
        assert account not in payload and endpoint not in payload and "canary-" not in payload
        if index in (6, 8):
            assert any(item.get("call_id") == f"call_{index-1}" and
                       item.get("type") == "function_call_output" and echo in json.dumps(item)
                       for item in call["input"])
    assert "Test reply 6" in json.dumps(model.calls[7]["input"])


if __name__ == "__main__":
    if not __debug__ or sys.platform != "linux":
        raise SystemExit("Requires Linux and enabled assertions")
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), Provider) as model:
        model.calls, model.paths, model.replies = [], [], {}
        model.reads = {0: "list_integration_recipes", 1: "read_integration_recipe",
                       5: "launch_decision", 7: "launch_decision"}
        worker = threading.Thread(target=model.serve_forever)
        worker.start()
        try:
            run(Path(tmp), model, *sys.argv[1:])
        finally:
            model.shutdown()
            worker.join()
