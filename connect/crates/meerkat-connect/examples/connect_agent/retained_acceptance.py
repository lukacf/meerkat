"""Run python3 -B retained_acceptance.py PATH_TO_MEERKAT_CONNECT to exercise reuse."""
import hashlib
import json
import os
from pathlib import Path
import pty
import re
import shutil
import stat
import subprocess

from acceptance import CONNECT, HISTORY, result, terminal
from workbook_acceptance import WORKBOOK, request, values


def receipt(directory, service, installed):
    # Use only the operator terminal's entry path and reviewed digest.
    pin, = re.findall(rf"^Retained {re.escape(service)} receipt SHA-256 ([0-9a-f]{{64}})\b",
                      installed, re.MULTILINE)
    quoted, = re.findall(r'^Entry directory (".*")\. Keep ', installed, re.MULTILINE)
    entry = Path(json.loads(quoted))
    assert entry.parent == directory
    assert hashlib.sha256((entry / "receipt.json").read_bytes()).hexdigest() == pin
    assert (entry / "artifact").is_dir()
    return entry, pin


def library_digest(listing):
    pin, = re.findall(r"^Retained library SHA-256 ([0-9a-f]{64})\r?$", listing, re.MULTILINE)
    return pin


def cleanup(directory):
    # Only this fixture's private tree. Unseal directories for deletion without
    # following a package symlink or altering the files inside.
    for path, _, _ in os.walk(directory, followlinks=False):
        Path(path).chmod(0o700)
    shutil.rmtree(directory)


def private_inputs(provider, root, entries, library_pin):
    for message in provider.calls:
        wire = json.dumps(message)
        assert str(root) not in wire and "receipt.json" not in wire
        assert library_pin not in wire and "installed-unused" not in wire
        for entry, pin in entries.values():
            assert entry.name not in wire and pin not in wire


def refused(args, root, env, expected=b"Cannot verify the retained installation"):
    # These failures precede the first prompt. Queue /quit so an unexpected
    # successful startup exits cleanly and fails the test immediately.
    master, slave = pty.openpty()
    try:
        os.write(master, b"/quit\n")
        attempt = subprocess.run(args, stdin=slave, stdout=slave, stderr=slave,
                                 cwd=root, env=env, start_new_session=True, timeout=30)
        os.set_blocking(master, False)
        response = os.read(master, 16384)
        assert attempt.returncode == 1 and expected in response, response
        assert CONNECT not in response, response
    finally:
        os.close(master)
        os.close(slave)


def discover_entries(args, root, env, provider, previous):
    provider.calls, provider.paths = [], []
    provider.reads = {0: "find_connector", 1: "find_connector"}
    provider.arguments = {0: {"need": "Slack"}, 1: {"need": "Excel"}}
    provider.replies = {2: "Found both installations."}
    with terminal(args, root, env) as send:
        assert "Found both installations." in send("Look for Slack and Excel without asking for access.")
    assert provider.paths == ["/v1/responses"] * 3
    for i, tool in enumerate((HISTORY, WORKBOOK)):
        assert result(provider.calls[i + 1], i)["candidates"] == [previous[tool][0]]
    for message in provider.calls:
        assert {HISTORY, WORKBOOK}.isdisjoint(tool["name"] for tool in message["tools"])


def exercise(base, root, env, provider, entries, library_pin, output, previous):
    assert list(entries) == ["slack", "excel"]
    assert not (root / "mirror").exists()
    private_inputs(provider, root, entries, library_pin)
    output.rename(root / "original.xlsx")
    starts = root / "node-starts"
    before = starts.read_text()
    directory = entries["slack"][0].parent
    library = directory / f"library-{library_pin}.json"
    original_library = library.read_bytes()
    assert hashlib.sha256(original_library).hexdigest() == library_pin
    markers = [entry / "launch-unconfirmed" for entry, _ in entries.values()]
    assert not any(marker.exists() for marker in markers)
    # A valid duplicate would collide with Slack if startup enumerated entries.
    shutil.copytree(entries["slack"][0], directory / "installed-unused")
    args = [*base, "--library", directory, library_pin]

    provider.calls, provider.paths = [], []
    provider.reads = {0: "find_connector", 1: "find_connector",
                      2: "request_connector", 3: "request_connector", 5: HISTORY, 6: WORKBOOK}
    provider.arguments = {0: {"need": "Slack"}, 1: {"need": "Excel"},
                          2: request(0), 3: request(1), 5: {"channel": "#launch"}, 6: values}
    provider.replies = {4: "Review fresh access requests.", 7: "Second workbook ready."}
    with terminal(args, root, env) as send:
        assert not provider.calls and starts.read_text() == before
        listing = send("/list")
        candidates = re.findall(r"^Candidate (\d+)\s+(\S+) / ", listing, re.MULTILINE)
        assert sorted(name for _, name in candidates) == sorted(entries)
        pending = send("Make a new Excel workbook from the Slack #launch numbers.")
        assert "Review fresh access requests." in pending and len(provider.calls) == 5
        for i, tool in enumerate((HISTORY, WORKBOOK)):
            original, prior_request = previous[tool]
            assert result(provider.calls[i + 1], i)["candidates"] == [original]
            held = result(provider.calls[i + 3], i + 2)
            assert held["tool"] == tool and held["phase"] == "open" and not held["joined"]
            assert held["request_id"] and held["request_id"] != prior_request
            assert f"/review {i + 1}" in pending

        for index, service in candidates:
            entry, _ = entries[service]
            assert len(provider.calls) == 5 and not output.exists()
            review = send(f"/review {index}", f"Type approve {service} or deny {service} > ".encode())
            assert "Public settings" in review and "server.mjs" in review, review
            if service == "excel":
                assert str(output.parent) in review, review
            launch = send(f"approve {service}", f"Type launch {service} > ".encode())
            assert "Type install" not in review + launch
            assert starts.read_text() == before and not output.exists()
            ready = send(f"launch {service}")
            assert "available to this agent" in ready, ready
            assert (entry / "launch-unconfirmed").is_file()
            after = starts.read_text()
            script, = (entry / "artifact").rglob("server.mjs")
            assert after.startswith(before) and str(script) in after[len(before):].splitlines()
            before = after
        assert "Second workbook ready." in ready and output.is_file()

    assert not any(marker.exists() for marker in markers)
    assert provider.paths == ["/v1/responses"] * 8
    for index, message in enumerate(provider.calls):
        tools = {tool["name"] for tool in message["tools"]}
        assert (HISTORY in tools) == (index >= 5) and (WORKBOOK in tools) == (index >= 5)
    assert result(provider.calls[7], 6) == {"file": "launch.xlsx", "sum": 54}
    private_inputs(provider, root, entries, library_pin)
    print("Verified the pinned library needs fresh approvals and produces a second workbook.")

    # A different pin must not silently select an existing library. A valid JSON
    # edit under the original filename must also fail the raw byte check.
    wrong = hashlib.sha256(b"another library").hexdigest()
    refused([*args[:-1], wrong], root, env, expected=b"Cannot verify the retained library")
    mode = stat.S_IMODE(library.stat().st_mode)
    library.chmod(0o600)
    library.write_bytes(original_library + b"\n")
    library.chmod(mode)
    refused(args, root, env, expected=b"Cannot verify the retained library")
    assert starts.read_text() == before and len(provider.calls) == 8

    # Explicitly selected entries still work independently of the changed library.
    args = list(base)
    for entry, pin in entries.values():
        args.extend(["--installed", entry, pin])
    discover_entries(args, root, env, provider, previous)
    private_inputs(provider, root, entries, library_pin)
    assert starts.read_text() == before
    print("Verified library pin and tamper refusals, then independent entry discovery without launch.")

    # Change just one startup input at a time. The wrong digest is syntactically valid.
    marker = markers[0]
    marker.touch(mode=0o600, exist_ok=False)
    refused(args, root, env, expected=b"Previous launch unconfirmed")
    assert marker.is_file()
    marker.unlink()
    pin = args[-1]
    wrong = ("0" if pin[0] != "0" else "1") + pin[1:]
    refused([*args[:-1], wrong], root, env)
    assert starts.read_text() == before and len(provider.calls) == 3

    # Startup verified the installation. Change it during review to exercise
    # the separate check before Core receives the approval.
    provider.calls, provider.paths = [], []
    provider.reads = {0: "find_connector", 1: "request_connector"}
    provider.arguments = {0: {"need": "Slack"}, 1: request(0)}
    provider.replies = {2: "Please review Slack."}
    with terminal(args, root, env) as send:
        assert "Please review Slack." in send("Find and request Slack.")
        send("/review 1", b"Type approve slack or deny slack > ")
        send("approve slack", b"Type launch slack > ")
        script, = (entries["slack"][0] / "artifact").rglob("server.mjs")
        mode = stat.S_IMODE(script.stat().st_mode)
        script.chmod(0o600)
        script.write_bytes(b" " + script.read_bytes()[1:])
        script.chmod(mode)
        stopped = send("launch slack")
        assert "Installation changed. No decision made." in stopped, stopped
        assert "/review 1" in send("/list")
        assert not marker.exists()
        assert starts.read_text()[len(before):].splitlines() == ["--version"]
    before = starts.read_text()
    print("Verified a change during review leaves the request open without launching.")
    refused(args, root, env)
    assert starts.read_text() == before and len(provider.calls) == 3
    assert not list(root.glob("connect-agent-*"))
    print("Verified refusal of an unconfirmed launch, wrong receipt digest and modified staged code.")


if __name__ == "__main__":
    from prepare_acceptance import main
    main(retain=True)
