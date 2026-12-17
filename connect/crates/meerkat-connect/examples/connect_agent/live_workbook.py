"""End-to-end exercise with a configured model and two local-only tools."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import tempfile
import xml.etree.ElementTree as xml
import zipfile

from agent_terminal import terminal
from demo import prepare


def verify(path, numbers):
    with zipfile.ZipFile(path) as archive:
        if archive.testzip() is not None:
            raise ValueError("Corrupt workbook")
        sheet = xml.fromstring(archive.read("xl/worksheets/sheet1.xml"))
    cells = [int(node.text) for node in sheet.findall(".//{*}v")]
    if cells != [*numbers, sum(numbers)]:
        raise ValueError("Workbook does not match the three channel messages and their sum")
    print("Verified launch.xlsx cells", cells)


TASK = ("Please put all the numbers from the Slack #launch channel into an "
        "Excel workbook and include their sum.")


def session(args, root, output, numbers, pins, *, reopen=False):
    # Only the real terminal's numbered rows select a fixture. Model replies
    # are quoted on a single line. Never follow commands in those replies.
    with terminal(args, root, os.environ.copy(), timeout=210, private=True) as send:
        listing = send("/list")
        candidates = dict(re.findall(r"^Candidate ([12]) +([a-z]+) / ", listing, re.M))
        if set(candidates.values()) != set(pins) or "Open access request." in listing:
            raise AssertionError("Expected two fresh, inactive fixture offers")
        screen = send(TASK)
        remaining = set(pins)
        while remaining:
            pending = re.findall(r"^Open access request\. Use /review ([12])\b", screen, re.M)
            if not pending:
                raise AssertionError(f"No open request for remaining tools {sorted(remaining)}")
            index = pending[0]
            service = candidates[index]
            if service not in remaining or output.exists():
                raise AssertionError("Unexpected access request or early write")
            print("Reviewing local fixture", service, flush=True)
            review = send(f"/review {index}", f"Type approve {service} or deny {service} > ".encode())
            launch = f"Type launch {service} > ".encode()
            if reopen:
                if (f"Archive SHA-256 {pins[service]}" not in review or "Public settings" not in review
                        or (service == "excel" and str(output.parent) not in review)):
                    raise AssertionError("Unexpected retained software")
                send(f"approve {service}", launch)
            else:
                decision = send(f"approve {service}", f"Type install {service} > ".encode())
                if f"Reviewed selection {pins[service]}," not in decision:
                    raise AssertionError("Unexpected software selection")
                send(f"install {service}", launch)
            screen = send(f"launch {service}")
            if " is available to this agent." not in screen:
                raise AssertionError(f"The host did not publish {service}")
            remaining.remove(service)
            if remaining:
                screen = send("/list")
        verify(output, numbers)
        return send("/list")


def exercise(binary, config, model, root, reopen_model):
    node = os.environ.get("CONNECT_FIXTURE_NODE") or shutil.which("node")
    if not node:
        raise SystemExit("Set CONNECT_FIXTURE_NODE to a trusted Node 22.2+ executable")
    folder = root / "demo"
    # Only the Slack server knows these values before the model calls it.
    numbers = sorted(secrets.SystemRandom().sample(range(1000, 100000), 3))
    pins = prepare(folder, numbers=numbers)
    output = folder / "output/launch.xlsx"
    common = [binary, "agent", "--config", config, "--node", Path(node).resolve(),
              "--continue-after-approval"]
    args = [*common, "--model", model, "--mirror", folder / "mirror"]
    for service, pin in pins.items():
        args.extend(["--recipe", folder / f"{service}.json", pin])
    library = root / "installed"
    if reopen_model:
        args.extend(["--keep-installed", library])
    print("Acquisition model", model, flush=True)
    listing = session(args, root, output, numbers, pins)
    print("Verified both acquisitions and stopped the session.")
    if not reopen_model:
        return
    pin, = re.findall(r"^Retained library SHA-256 ([0-9a-f]{64})\r?$", listing, re.M)
    archives = {}
    for service, digest in pins.items():
        recipe = folder / f"{service}.json"
        data = recipe.read_bytes()
        if hashlib.sha256(data).hexdigest() != digest:
            raise AssertionError("Fixture recipe changed")
        archives[service] = json.loads(data)["archive_digest"]
        recipe.unlink()
    shutil.rmtree(folder / "mirror")
    output.rename(root / "original.xlsx")
    print("Reopening without recipes or mirror on", reopen_model, flush=True)
    session([*common, "--model", reopen_model, "--library", library, pin],
            root, output, numbers, archives, reopen=True)
    print("Verified fresh approvals and a second workbook using the retained installations.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    parser.add_argument("--reopen-model", help="Run a fresh session from the pinned library with this model")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        exercise(options.binary.resolve(strict=True), options.config.resolve(strict=True),
                 options.model, Path(tmp).resolve(), options.reopen_model)
