"""End-to-end exercise with a configured model and two local-only tools."""
import argparse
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


def exercise(binary, config, model, root):
    node = os.environ.get("CONNECT_FIXTURE_NODE") or shutil.which("node")
    if not node:
        raise SystemExit("Set CONNECT_FIXTURE_NODE to a trusted Node 22.2+ executable")
    folder = root / "demo"
    # Only the Slack server knows these values before the model calls it.
    numbers = sorted(secrets.SystemRandom().sample(range(1000, 100000), 3))
    pins = prepare(folder, numbers=numbers)
    output = folder / "output/launch.xlsx"
    args = [binary, "agent", "--config", config, "--model", model, "--node", Path(node).resolve(),
            "--continue-after-approval", "--mirror", folder / "mirror"]
    for service, pin in pins.items():
        args.extend(["--recipe", folder / f"{service}.json", pin])
    # Only the real terminal's numbered rows select a fixture. Model replies
    # are quoted on a single line. Never follow commands in those replies.
    with terminal(args, root, os.environ.copy(), timeout=210, private=True) as send:
        screen = send("Please put all the numbers from the Slack #launch channel into an Excel workbook and include their sum.")
        remaining = set(pins)
        while remaining:
            pending = re.findall(r"^Open access request\. Use /review ([12])\b", screen, re.M)
            if not pending:
                raise AssertionError("The model did not request both missing tools")
            index = int(pending[0])
            service = list(pins)[index - 1]
            if service not in remaining or output.exists():
                raise AssertionError("Unexpected access request or early write")
            print("Reviewing local fixture", service, flush=True)
            send(f"/review {index}", f"Type approve {service} or deny {service} > ".encode())
            review = send(f"approve {service}", f"Type install {service} > ".encode())
            if f"Reviewed selection {pins[service]}," not in review:
                raise AssertionError("Unexpected software selection")
            send(f"install {service}", f"Type launch {service} > ".encode())
            screen = send(f"launch {service}")
            remaining.remove(service)
            if remaining:
                screen = send("/list")
        verify(output, numbers)
    print("Verified both acquisitions and stopped the session.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        exercise(options.binary.resolve(strict=True), options.config.resolve(strict=True),
                 options.model, Path(tmp))
