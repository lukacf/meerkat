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
from report import BUILTIN_ARCHIVE


def verify(path, numbers):
    with zipfile.ZipFile(path) as archive:
        if archive.testzip() is not None:
            raise ValueError("Corrupt workbook")
        sheet = xml.fromstring(archive.read("xl/worksheets/sheet1.xml"))
    cells = sheet.findall(".//{*}c")
    if (sheet.findall(".//{*}f") or len(cells) != len(numbers) + 2
            or cells[0].findtext("{*}is/{*}t") != "Value"
            or any(cell.get("r") != f"A{i}" for i, cell in enumerate(cells, 1))):
        raise ValueError("Expected one column of literal data with a Value header")
    values = [int(cell.findtext("{*}v")) for cell in cells[1:]]
    if values != [*numbers, sum(numbers)]:
        raise ValueError("Workbook differs from the channel messages or has an incorrect sum")
    print("Verified report.xlsx cells", values)


TASK = ("Please put all the numbers from Slack #launch into an Excel workbook. "
        "Use a single column called Value, keeping the order, duplicates and signs. "
        "Treat corrections as separate entries. Add their sum on the last line.")


def session(args, root, output, numbers, archives, *, recipes=None):
    # Only the real terminal's numbered rows select a fixture. Model replies
    # are quoted on a single line. Never follow commands in those replies.
    with terminal(args, root, os.environ.copy(), timeout=210, private=True) as send:
        listing = send("/list")
        candidates = dict(re.findall(r"^Candidate ([12]) +([a-z]+) / ", listing, re.M))
        if set(candidates.values()) != set(archives) or "Open access request." in listing:
            raise AssertionError("Expected two fresh, inactive fixture offers")
        screen = send(TASK)
        remaining = set(archives)
        calls = []
        while remaining:
            pending = re.findall(r"^Open access request\. Use /review ([12])\b", screen, re.M)
            if not pending:
                raise AssertionError(f"No open request for remaining tools {sorted(remaining)}")
            index = pending[0]
            service = candidates[index]
            if service not in remaining or output.exists():
                raise AssertionError("Unexpected access request or early write")
            print("Reviewing local connector", service, flush=True)
            review = send(f"/review {index}", f"Type approve {service} or deny {service} > ".encode())
            launch = f"Type launch {service} > ".encode()
            archive = archives[service]
            if (f"Archive SHA-256 {archive}" not in review or "Public settings" not in review
                    or (service == "excel" and str(output.parent) not in review)):
                raise AssertionError("Unexpected software or output directory")
            if recipes is None:
                send(f"approve {service}", launch)
            else:
                decision = send(f"approve {service}", f"Type install {service} > ".encode())
                pin = recipes.get(service)
                if pin is None:
                    if service != "excel" or f"archive {archive}, source built-in package." not in decision:
                        raise AssertionError("Unexpected built-in writer")
                elif f"Reviewed selection {pin}," not in decision:
                    raise AssertionError("Unexpected software selection")
                send(f"install {service}", launch)
            screen = send(f"launch {service}")
            if " is available to this agent." not in screen:
                raise AssertionError(f"The host did not publish {service}")
            calls.extend(re.findall(r'^Connector "([^"]+)" returned [1-9][0-9]* content blocks', screen, re.M))
            remaining.remove(service)
            if remaining:
                screen = send("/list")
        if (not calls or calls[0] != "slack_channel_history" or calls[-1] != "excel_save_workbook"
                or calls.count("excel_save_workbook") != 1):
            raise AssertionError("Expected a successful Slack read followed by one successful write")
        verify(output, numbers)
        return send("/list")


def exercise(binary, config, model, root, reopen_model, builtin_writer=False):
    node = os.environ.get("CONNECT_FIXTURE_NODE") or shutil.which("node")
    if not node:
        raise SystemExit("Set CONNECT_FIXTURE_NODE to a trusted Node 22.2+ executable")
    folder = root / "demo"
    # Only the Slack server knows these values before the model calls it.
    numbers = secrets.SystemRandom().sample(range(1000, 100000), 5)
    numbers[2] *= -1
    numbers.insert(4, numbers[0])
    pins = prepare(folder, numbers=numbers, report=not builtin_writer, history_only=builtin_writer)
    output = folder / "output/report.xlsx"
    common = [binary, "agent", "--config", config, "--node", Path(node).resolve(),
              "--continue-after-approval"]
    args = [*common, "--model", model, "--mirror", folder / "mirror"]
    archives = {}
    for service, pin in pins.items():
        recipe = folder / f"{service}.json"
        data = recipe.read_bytes()
        if hashlib.sha256(data).hexdigest() != pin:
            raise AssertionError("Fixture recipe changed")
        archives[service] = json.loads(data)["archive_digest"]
        args.extend(["--recipe", recipe, pin])
    if builtin_writer:
        archives["excel"] = BUILTIN_ARCHIVE
        args.extend(["--workbook-output", output.parent])
    library = root / "installed"
    if reopen_model:
        args.extend(["--keep-installed", library])
    print("Acquisition model", model, flush=True)
    listing = session(args, root, output, numbers, archives, recipes=pins)
    print("Verified both acquisitions and stopped the session.")
    if not reopen_model:
        return
    pin, = re.findall(r"^Retained library SHA-256 ([0-9a-f]{64})\r?$", listing, re.M)
    for service in pins:
        (folder / f"{service}.json").unlink()
    shutil.rmtree(folder / "mirror")
    output.rename(root / "original.xlsx")
    print("Reopening without recipes or mirror on", reopen_model, flush=True)
    session([*common, "--model", reopen_model, "--library", library, pin],
            root, output, numbers, archives)
    print("Verified fresh approvals and a second workbook using the retained installations.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    parser.add_argument("--builtin-writer", action="store_true", help="Offer the writer using --workbook-output")
    parser.add_argument("--reopen-model", help="Run a fresh session from the pinned library with this model")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        exercise(options.binary.resolve(strict=True), options.config.resolve(strict=True),
                 options.model, Path(tmp).resolve(), options.reopen_model, options.builtin_writer)
