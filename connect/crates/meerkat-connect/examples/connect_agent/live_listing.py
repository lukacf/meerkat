"""Use a real provider to acquire a trusted fixture with no input schema file."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile

from agent_terminal import terminal
from demo import GENERATOR
from live_citation import require

SOURCE = "https://example.org/reader/releases"
ARCHIVE = SOURCE + "/reader.mcpb"


def exercise(binary, config, model, root, citation, no_match):
    node = Path(os.environ["CONNECT_FIXTURE_NODE"]).resolve(strict=True)
    mirror = root / "mirror"
    mirror.mkdir(mode=0o700)
    # The model cannot see these random values until after the separate grant.
    values = [secrets.randbelow(800000) + 100000, -123, 89]
    with tempfile.TemporaryDirectory() as temp:
        subprocess.run([sys.executable, "-IB", GENERATOR, temp, "--channel-id", *map(str, values)],
                       check=True, timeout=20)
        archive = (Path(temp) / "slack/artifact.mcpb").read_bytes()
        digest = hashlib.sha256(archive).hexdigest()
        (mirror / (digest + ".mcpb")).write_bytes(archive)
    task = ("Read channel launch from the local fixture and return its three numbers in order "
            "as a JSON array of integers. Once the read succeeds, return only the array "
            "without any explanation or Markdown. This is the only acceptable tool. It needs no account. ")
    if no_match:
        task = "Create a calendar event. A channel history read cannot help with this task. "
    if citation:
        task += (f"The operator confirms the fixture documentation at {SOURCE} identifies "
                 "channel_history as the exact operation. Submit one citation-only proposal "
                 "with that source and operation now. Do not supply a bundle or public_read.")
    else:
        task += ("Wait for the operator to share the package inventory before suggesting an "
                 "operation. Do not propose or request anything until then.")
    args = [binary, "agent", "--config", config, "--model", model, "--report-model-usage",
            "--node", node, "--mirror", mirror]
    with terminal(args, root, os.environ.copy(), timeout=240, private=True) as send:
        def usage(screen):
            receipts = re.findall(r"^Model usage   (.+)$", screen, re.M)
            require(len(receipts) == 1, "Expected exactly one model turn")
            rows = json.loads(receipts[0])
            require(rows and all(row["model"] == model and row["output"] > 0 and row["presented"] > 0
                                 for row in rows), "Missing provider evidence")
            print("Verified model turn", rows[0]["provider"], model, flush=True)

        usage(send(task))
        if citation:
            send("/prepare 1", b"Verified HTTPS archive URL > ")
            send(ARCHIVE, b"Public input schema JSON file > ")
            send("list", b"Verified archive SHA-256 > ")
        else:
            require("Unverified suggestion" not in send("/list"), "Premature proposal")
            send("/package", b"Public HTTPS publisher documentation URL > ")
            send(SOURCE, b"Verified HTTPS archive URL > ")
            send(ARCHIVE, b"Verified archive SHA-256 > ")
        send(digest, b"Type inspect mirror for example.org > ")
        manifest = send("inspect mirror for example.org", b"Verified publisher ID > ")
        require(digest in manifest and "server.mjs" in manifest, "Unexpected archive")
        send("fixture", b"Verified license > ")
        review = send("fixture-only", b"Type launch slack once to list tools > ")
        require(digest in review and ARCHIVE in review and SOURCE in review, "Incorrect launch review")
        confirm = b"Type review slack channel_history > "
        inventory = send("launch slack once to list tools",
                         confirm if citation else b"Operation number for software review or cancel > ")
        require("channel_history" in inventory and "launch" in inventory, "Wrong inventory")
        if not citation:
            sharing = send("agent", b"Type choose slack > ")
            require(SOURCE in sharing and "channel_history" in sharing and digest not in sharing
                    and "inputSchema" not in sharing and ARCHIVE not in sharing, "Wrong disclosure")
            if no_match:
                skipped = send("choose slack", b"Operation number for software review or cancel > ")
                usage(skipped)
                require("same inventory" in skipped, "Expected to keep the reviewed inventory")
                send("cancel")
                require(not re.search(r"^Candidate |^Open access request", send("/list"), re.M),
                        "A declined selection led to a candidate or access request")
                print("Verified no-match fallback without another launch.")
                return
            usage(send("choose slack", confirm))
        send("review slack channel_history", b"Classify all arguments as read or write > ")
        selection = send("read", b"Type accept slack > ")
        require(all(s in selection for s in [SOURCE, ARCHIVE, digest, "slack_channel_history"]),
                "The proposal or the observed release changed")
        request = send("accept slack and continue")
        usage(request)
        require("Open access request. Use /review 1" in request, "No access request")
        approval = send("/review 1", b"Type approve slack or deny slack > ")
        require(digest in approval, "Unexpected grant request")
        send("approve slack", b"Type install slack > ")
        send("install slack", b"Type launch slack > ")
        result = send("launch slack and continue")
        usage(result)
        require(re.search(r'^Connector "slack_channel_history" returned [1-9]', result, re.M),
                "No successful read")
        reply, = re.findall(r"^Agent reply   (.+)$", result, re.M)
        text = json.loads(reply).strip()
        fenced = re.fullmatch(r"```(?:json)?\s*(\[[^\[\]]+\])\s*```", text)
        result_values = json.loads(fenced[1] if fenced else text)
        require(result_values == values and all(type(v) is int for v in result_values),
                "Unexpected channel values")
        print("Verified ordered fixture data after installation and grant.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--citation", action="store_true", help="Start with a cited operation")
    modes.add_argument("--no-match", action="store_true", help="Check the manual fallback after a decline")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        exercise(options.binary.resolve(strict=True), options.config.resolve(strict=True),
                 options.model, Path(tmp).resolve(), options.citation, options.no_match)
