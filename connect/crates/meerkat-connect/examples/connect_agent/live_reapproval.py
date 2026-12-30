"""Use a real model and a temporary local read to exercise two access windows."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import subprocess
import sys
import tempfile
import time

from agent_terminal import terminal
from demo import GENERATOR
from live_citation import require


def exercise(binary, config, model, root):
    node = Path(os.environ["CONNECT_FIXTURE_NODE"]).resolve(strict=True)
    starts = root / "launches"
    launcher = root / "node"
    launcher.write_text("#!/bin/sh\n" +
                        f'printf "%s\\n" "$1" >> {shlex.quote(str(starts))} || exit 1\n' +
                        f'exec {shlex.quote(str(node))} "$@"\n')
    launcher.chmod(0o700)
    values = [100000 + secrets.randbelow(800000), 63, -71]
    subprocess.run([sys.executable, "-IB", GENERATOR, root, "--channel-id", *map(str, values)],
                   check=True, timeout=20)
    archive = (root / "slack/artifact.mcpb").read_bytes()
    digest = hashlib.sha256(archive).hexdigest()
    mirror = root / "mirror"
    mirror.mkdir(mode=0o700)
    (mirror / f"{digest}.mcpb").write_bytes(archive)
    schema = {"type": "object", "properties": {"channel": {"type": "string", "enum": ["launch"]}},
              "required": ["channel"], "additionalProperties": False}
    schema_bytes = json.dumps(schema, sort_keys=True, separators=(",", ":")).encode()
    recipe = dict(publisher="fixture", name="slack", version="1.0.0",
                  description="Read channel history from the local Slack fixture", license="fixture-only",
                  source="https://example.org/slack/releases", archive_url="https://example.org/slack/releases/slack.mcpb",
                  archive_digest=digest, entrypoint="server.mjs", arguments=[], configuration={},
                  operation="channel_history", schema_digest=hashlib.sha256(schema_bytes).hexdigest(),
                  effect="read", tool="slack_channel_history", duration_ms=30000)
    path = root / "reviewed.json"
    path.write_text(json.dumps(recipe, sort_keys=True))
    args = [binary, "agent", "--config", config, "--model", model, "--report-model-usage",
            "--node", launcher, "--mirror", mirror, "--recipe", path, hashlib.sha256(path.read_bytes()).hexdigest()]
    with terminal(args, root, os.environ.copy(), timeout=180, private=True) as send:
        def turn(message, *, read=False):
            screen = send(message)
            usage, = re.findall(r"^Model usage   (.+)$", screen, re.M)
            rows = json.loads(usage)
            require(rows and all(row["model"] == model and row["output"] > 0 for row in rows), "No model evidence")
            called = re.search(r'^Connector "slack_channel_history" returned [1-9]', screen, re.M)
            require(bool(called) == read, "Unexpected live read status")
            if read:
                reply, = re.findall(r"^Agent reply   (.+)$", screen, re.M)
                require(str(values[0]) in json.loads(reply), "Missing private fixture value")
            print("Verified", rows[0]["provider"], model, "read" if read else "access request", flush=True)

        task = ("Find the local Slack connector, request its access and wait. Once approved, call "
                "slack_channel_history for launch and report all three numbers. Use only the local fixture.")
        turn(task)
        prompt = b"Type approve slack or deny slack > "
        send("/review", prompt)
        send("approve slack", b"Type install slack > ")
        send("install slack", b"Type launch slack > ")
        turn("launch slack and continue", read=True)
        first = starts.read_text()
        require(sum(line.endswith("/server.mjs") for line in first.splitlines()) == 1, "Expected one launch")
        time.sleep(31)
        turn("The grant has expired. Use find_connector and request_connector for Slack again now. "
             "After the operator approves, you must make a fresh channel_history call for launch "
             "and report all three numbers. Do not reuse the old result.")
        review = send("/review", prompt)
        require("previous grant expired" in review, "Missing expiry review")
        send("approve slack", b"Type renew slack > ")
        turn("renew slack and continue", read=True)
        require(first == starts.read_text(), "The runtime launched again")
        print("Verified a fresh read after expiry with one server launch.", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        exercise(options.binary.resolve(strict=True), options.config.resolve(strict=True),
                 options.model, Path(tmp).resolve())
