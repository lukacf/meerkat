"""From an empty catalog to a workbook through two untrusted bundle leads.

Run python3 -B prepare_acceptance.py PATH_TO_MEERKAT_CONNECT. The model endpoint
is scripted. The operator supplies independent pins, classification and settings.
Set CONNECT_RETAIN_INSTALLS=1 to reuse the installations in a fresh session.
"""
import hashlib
import http.server
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
import xml.etree.ElementTree as xml
import zipfile

import retained_acceptance as retained
from acceptance import GENERATOR, HISTORY, LOOPBACK, result, terminal
from workbook_acceptance import WORKBOOK, request


def mirror_archives(root, env):
    mirror = root / "mirror"
    mirror.mkdir(mode=0o700)
    pins = {}
    # Keep only the actual MCPBs. The host gets no pre-authored recipe,
    # selection, activation document or configuration from the generator.
    with tempfile.TemporaryDirectory() as staging:
        folder = Path(staging).resolve()
        subprocess.run([sys.executable, "-I", "-B", GENERATOR, folder], env=env,
                       cwd=folder, check=True, timeout=20)
        for name in ("slack", "excel"):
            archive = folder / name / "artifact.mcpb"
            pins[name] = hashlib.sha256(archive.read_bytes()).hexdigest()
            shutil.copyfile(archive, mirror / f"{pins[name]}.mcpb")
    return mirror, pins


def proposal(name, operation, pin, key, field):
    # Supply the fixture contract as research evidence. Use a non-canonical
    # spelling to ensure the host binds the schema itself, not its formatting.
    schema = {"type": "object", "properties": {key: field},
              "required": [key], "additionalProperties": False}
    source = f"https://example.org/{name}/releases"
    return dict(need=name, provider=name.title(), source=source, operation=operation,
                rationale="Support the channel report.",
                bundle=dict(archive_url=f"{source}/{name}.mcpb", archive_sha256=pin,
                            input_schema_json=json.dumps(schema)))


def script(provider, pins):
    slack = proposal("slack", "channel_history", pins["slack"], "channel",
                     {"type": "string", "enum": ["#launch"]})
    excel = proposal("excel", "create_workbook", pins["excel"], "values",
                     {"type": "array", "minItems": 3, "maxItems": 3,
                      "items": {"type": "integer", "minimum": -1000000, "maximum": 1000000}})

    def values(message):
        return {"values": [int(row["text"]) for row in result(message, 12)["messages"]]}

    provider.calls, provider.paths = [], []
    provider.reads = {0: "find_connector", 1: "find_connector",
                      2: "propose_connector", 3: "propose_connector", 5: "find_connector",
                      7: "find_connector", 8: "find_connector", 9: "request_connector",
                      10: "request_connector", 12: HISTORY, 13: WORKBOOK}
    provider.arguments = {0: {"need": "Slack"}, 1: {"need": "Excel"}, 2: slack, 3: excel,
                          5: {"need": "Slack"}, 7: {"need": "Slack"}, 8: {"need": "Excel"},
                          9: request(7), 10: request(8), 12: {"channel": "#launch"}, 13: values}
    provider.replies = {4: "Please review both proposals.", 6: "No reviewed Slack yet.",
                        11: "Please review both requests.", 14: "The workbook is ready."}


def prepare(send, index, service, pin, output, *, cancel=False, resume=False):
    send(f"/prepare {index}", b"Verified archive SHA-256 > ")
    send(pin, b"Verified publisher ID > ")
    send("fixture", b"Verified license > ")
    classify = b"Classify all arguments as read or write > "
    if service == "excel":
        send("fixture-only", b"Public setting output > ")
        send(str(output.parent), classify)
    else:
        send("fixture-only", classify)
    review = send("read" if service == "slack" else "write", f"Type accept {service} > ".encode())
    assert pin in review and "server.mjs" in review, review
    if service == "excel":
        assert str(output.parent) in review
    choice = f"accept {service}" + (" and continue" if resume else "")
    return send("cancel" if cancel else choice)


def changed_schema(args, root, env, provider, pins, output):
    # A valid, independently pinned archive is insufficient when the actual
    # live tool has a different schema from the one accepted at review.
    lead = proposal("slack", "channel_history", pins["slack"], "channel",
                    {"type": "string", "enum": ["#different"]})
    provider.calls, provider.paths = [], []
    provider.reads = {0: "propose_connector", 2: "find_connector", 3: "request_connector"}
    provider.arguments = {0: lead, 2: {"need": "Slack"}, 3: request(2)}
    provider.replies = {1: "Review the release.", 4: "Review the request."}
    with terminal(args, root, env, expect_failure=True) as send:
        assert "Review the release." in send("Suggest a Slack connector.")
        assert "Review the request." in prepare(send, 1, "slack", pins["slack"], output, resume=True)
        send("/review 1", b"Type approve slack or deny slack > ")
        send("approve slack", b"Type install slack > ")
        send("install slack", b"Type launch slack > ")
        ended = send("launch slack", b'inspect the router before retrying"\r\n')
        assert "Connector attachment failed for slack" in ended
        assert "available to this agent" not in ended
    assert len(provider.calls) == 5 and not list(root.glob("connect-agent-*"))
    print("Verified refusal to continue with a mismatched live tool schema.")


def check_workbook(output):
    with zipfile.ZipFile(output) as archive:
        assert archive.testzip() is None
        sheet = xml.fromstring(archive.read("xl/worksheets/sheet1.xml"))
        assert [node.text for node in sheet.findall(".//{*}v")] == ["12", "18", "24", "54"]


def exercise(binary, root, provider, directory=None):
    node = shutil.which(os.getenv("CONNECT_FIXTURE_NODE", "node"))
    if not node:
        raise SystemExit("Set CONNECT_FIXTURE_NODE to a Node 22.2+ executable")
    starts = root / "node-starts"
    launcher = root / "node"
    launcher.write_text('#!/bin/sh\n'
                        f'printf "%s\\n" "$1" >> {shlex.quote(str(starts))} || exit 1\n'
                        f'exec {shlex.quote(str(Path(node).resolve()))} "$@"\n')
    launcher.chmod(0o700)
    env = dict(HOME=str(root), PATH=os.defpath, TMPDIR=str(root), XDG_CONFIG_HOME=str(root / "config"),
               XDG_STATE_HOME=str(root / "state"), OPENAI_API_KEY="fixture-only")
    mirror, pins = mirror_archives(root, env)
    script(provider, pins)
    config = root / "local.toml"
    config.write_text(LOOPBACK["CONFIG"].format(port=provider.server_port))
    output = root / "output/launch.xlsx"
    output.parent.mkdir(mode=0o700)
    base = [binary, "agent", "--config", config, "--model", "gpt-6.1-sol", "--node", launcher,
            "--continue-after-approval"]
    args = [*base, "--mirror", mirror]
    entries = {}
    library_pin = None
    if directory is not None:
        directory.mkdir(mode=0o700)
        args.extend(["--keep-installed", directory])
    with terminal(args, root, env) as send:
        assert "Please review both proposals." in send("Put numbers from Slack #launch in Excel.")
        for i in (0, 1):
            assert result(provider.calls[i + 1], i)["candidates"] == []
            assert result(provider.calls[i + 3], i + 2)["status"] == "submitted_for_review"
        send("/prepare 1", b"Verified archive SHA-256 > ")
        refused = send(pins["excel"])
        assert "verified SHA-256" in refused, refused
        listing = send("/list")
        assert "Candidate 1" not in listing and "input_schema_json" not in listing, listing
        prepare(send, 1, "slack", pins["slack"], output, cancel=True)
        assert len(provider.calls) == 5
        assert "No reviewed Slack yet." in send("Can you see Slack now?")
        assert result(provider.calls[6], 5)["candidates"] == []

        prepare(send, 1, "slack", pins["slack"], output)
        assert len(provider.calls) == 7
        pending = prepare(send, 2, "excel", pins["excel"], output, resume=True)
        assert len(provider.calls) == 12 and not starts.exists()
        assert not any(root.rglob("server.mjs"))
        assert "Please review both requests." in pending, pending
        assert "/review 1" in pending and "/review 2" in pending
        previous = {}
        for i, (tool, effect) in enumerate(((HISTORY, "read"), (WORKBOOK, "write"))):
            candidate, = result(provider.calls[8 + i], 7 + i)["candidates"]
            assert candidate["tool"] == tool and candidate["effect"] == effect
            receipt = result(provider.calls[10 + i], 9 + i)
            assert receipt["tool"] == tool and receipt["phase"] == "open"
            previous[tool] = (candidate, receipt["request_id"])
        # Change the held file in place after acceptance. The staging owner
        # must check the bytes again before it can launch or submit a grant.
        path = mirror / f"{pins['slack']}.mcpb"
        original = path.read_bytes()
        path.write_bytes(original + b"changed")
        send("/review 1", b"Type approve slack or deny slack > ")
        send("approve slack", b"Type install slack > ")
        stopped = send("install slack")
        assert "No decision made" in stopped and "digest mismatch" in stopped, stopped
        assert not starts.exists() and len(provider.calls) == 12
        path.write_bytes(original)
        # Removing the filenames now should have no effect. The example
        # stages from the inspected handles, with no second download.
        for archive in mirror.glob("*.mcpb"):
            archive.unlink()
        before = b""
        for index, service in enumerate(pins, 1):
            send(f"/review {index}", f"Type approve {service} or deny {service} > ".encode())
            send(f"approve {service}", f"Type install {service} > ".encode())
            installed = send(f"install {service}", f"Type launch {service} > ".encode())
            if directory is not None:
                entries[service] = retained.receipt(directory, service, installed)
            assert (starts.read_bytes() if starts.exists() else b"") == before
            assert not output.exists() and len(provider.calls) == 12
            ready = send(f"launch {service}")
            assert "available to this agent" in ready, ready
            if directory is not None:
                assert (entries[service][0] / "launch-unconfirmed").is_file()
            after = starts.read_bytes()
            assert b"/server.mjs" in after[len(before):]
            before = after
        assert "The workbook is ready." in ready, ready
        if directory is not None:
            library_pin = retained.library_digest(send("/list"))

    assert provider.paths == ["/v1/responses"] * 15
    assert result(provider.calls[14], 13) == {"file": "launch.xlsx", "sum": 54}
    for i, message in enumerate(provider.calls):
        tools = {tool["name"] for tool in message["tools"]}
        assert (HISTORY in tools) == (i >= 12) and (WORKBOOK in tools) == (i >= 12)
        assert str(root) not in json.dumps(message)
    check_workbook(output)
    assert not list(root.glob("connect-agent-*"))
    print("Verified pin refusal, cancelled review, changed archive refusal, two new bundles without recipes and workbook total 54.")
    mirror.rmdir()
    if library_pin is not None:
        retained.exercise(base, root, env, provider, entries, library_pin, output, previous)
        check_workbook(output)
    mirror_archives(root, env)
    changed_schema([*base, "--mirror", mirror], root, env, provider, pins, output)


def main(retain):
    if not __debug__ or len(sys.argv) != 2:
        raise SystemExit(f"Usage: python3 -B {Path(sys.argv[0]).name} PATH_TO_MEERKAT_CONNECT")
    with tempfile.TemporaryDirectory() as tmp, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), LOOPBACK["Provider"]) as server:
        root = Path(tmp).resolve()
        directory = root / "retained" if retain else None
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            exercise(Path(sys.argv[1]).resolve(), root, server, directory)
        finally:
            server.shutdown()
            worker.join()
            if directory is not None and directory.exists():
                retained.cleanup(directory)


if __name__ == "__main__":
    main(os.getenv("CONNECT_RETAIN_INSTALLS") == "1")
