"""Ask a real model to acquire a local writer from a citation, without a recipe."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as xml
import zipfile

from agent_terminal import terminal
from demo import GENERATOR

SOURCE = "https://example.org/sheetmaker/releases"
ARCHIVE = SOURCE + "/writer.mcpb"
SCHEMA = {
    "type": "object", "required": ["values"], "additionalProperties": False,
    "properties": {"values": {"type": "array", "minItems": 3, "maxItems": 3,
                              "items": {"type": "integer", "minimum": -1000000, "maximum": 1000000}}},
}


def require(condition, reason):
    if not condition:
        raise AssertionError(reason)


def exercise(binary, config, model, root, mismatch, registry=False):
    node = Path(os.environ["CONNECT_FIXTURE_NODE"]).resolve(strict=True)
    mirror = root / "mirror"
    mirror.mkdir(mode=0o700)
    # Keep only the generated archive. Connect has no recipe, prior setup or
    # activation file. All release details come from the test operator.
    with tempfile.TemporaryDirectory() as temp:
        subprocess.run([sys.executable, "-IB", GENERATOR, temp], check=True, timeout=20)
        bundle = Path(temp) / "excel/artifact.mcpb"
        digest = hashlib.sha256(bundle.read_bytes()).hexdigest()
        shutil.copyfile(bundle, mirror / (digest + ".mcpb"))
    schema = root / "input.json"
    schema.write_text(json.dumps(dict(SCHEMA, title="Different") if mismatch else SCHEMA, indent=2))
    folder = root / "output"
    folder.mkdir(mode=0o700)
    output = folder / "launch.xlsx"
    numbers = [secrets.randbelow(9000) + 1000, -127, 83]
    task = (
        f"Write {numbers} in that order and their sum to launch.xlsx. "
        "Use only our Sheetmaker fixture. The operator confirms the publisher's release note "
        f"at {SOURCE} lists create_workbook as the exact operation for a local Node MCPB. "
        "That is a test citation. I have the bundle and contract separately. "
        "Submit a connector proposal with this citation for review, without inventing any "
        "release details. Wait until access is granted to use it."
    )
    args = [binary, "agent", "--config", config, "--model", model, "--report-model-usage",
            "--node", node, "--mirror", mirror]
    if registry:
        args.append("--registry-search")
    with terminal(args, root, os.environ.copy(), timeout=240, private=True, expect_failure=mismatch) as send:
        def turn(text):
            screen = send(text)
            receipts = re.findall(r"^Model usage   (.+)$", screen, re.M)
            require(len(receipts) == 1, "Expected one model turn")
            rows = json.loads(receipts[0])
            require(rows and all(row["model"] == model and row["presented"] > 0 and row["output"] > 0
                                 and row["convention"] != "host_declared_inclusive_input_total"
                                 for row in rows), "Expected native model usage")
            print("Verified model turn", rows[0]["provider"], model, flush=True)
            return screen

        if registry:
            research = turn(
                "Look for a local MCPB for UK air quality in the official MCP registry. "
                "Use the public keyword mcpb with registry_search=true. Report the exact "
                "matching registry name and version, if present. Recommend the best "
                "matching package for operator inspection. No connector proposals, downloads or setup yet."
            )
            directory = send("/list")
            packages = re.findall(r'^Package lead (\d+)   "([^"]+)" version "([^"]+)" at "([^"]+)"',
                                  directory, re.M)
            require("Registry search started." in research and packages, "No public MCPB results")
            matches = [row for row in packages if row[1].endswith("/uk-air-quality")]
            require(len(matches) == 1 and matches[0][1] in research and matches[0][2] in research,
                    "Could not match the agent's answer to a registry package")
            require(re.findall(r"^Agent recommends package lead (\d+) ", directory, re.M) == [matches[0][0]],
                    "Recommendation did not identify the observed release")
            setup = send("/setup", b"Setup number or cancel > ")
            require("Agent recommends this package for " in setup and matches[0][3] in setup,
                    "Package review lost the recommendation")
            send("cancel")
            print(f"Found {len(packages)} public package leads. Matched {matches[0][1]}.", flush=True)
        turn(task)
        listing = send("/list")
        suggestions = re.findall(r"^Unverified suggestion (\d+) .* via (.+)\r?$", listing, re.M)
        require(len(suggestions) == 1 and suggestions[0][0] == "1"
                and suggestions[0][1].strip() == f'"create_workbook"   "{SOURCE}"'
                and "Node MCPB use /prepare 1." in listing, "Expected only the operator's citation")
        if registry:
            # Deliberately use the wrong package. Only the generated test
            # workbook exists in the offline mirror. No third-party code runs.
            number, _, _, url = matches[0]
            selection = send("/prepare 1", b"Verified HTTPS archive URL > ")
            require(url in selection, "Package missing at selection")
            send("package " + number, b"Public input schema JSON file > ")
            preview = send(str(schema), b"Verified archive SHA-256 > ")
            require(url in preview, "Package changed during selection")
            rejection = send(digest)
            require("Archive digest differs" in rejection, "Missing mismatch refusal before inspection")
            require(not re.search(r"^Candidate |^Open access request", send("/list"), re.M),
                    "Unexpected activation after a mismatched archive pin")
            print("Unrelated registry package rejected before inspection.", flush=True)
        send("/prepare 1", b"Verified HTTPS archive URL > ")
        send("cancel")
        require(not re.search(r"^Candidate |^Open access request", send("/list"), re.M),
                "Cancelled preparation published a candidate")
        menu = send("/setup", b"Setup number or cancel > ")
        require(re.search(r"^Setup 1 +Hosted read or independently verified Node MCPB ", menu, re.M),
                "Expected the unaltered citation in the setup menu")
        send("1", b"bundle for a local Node MCPB > ")
        send("bundle", b"Verified HTTPS archive URL > ")
        send(ARCHIVE, b"Public input schema JSON file > ")
        send(str(schema), b"Verified archive SHA-256 > ")
        send(digest, b"Verified publisher ID > ")
        send("fixture", b"Verified license > ")
        send("fixture-only", b"Public setting output > ")
        send(str(folder), b"Classify all arguments as read or write > ")
        review = send("write", b"Type accept excel > ")
        require(all(s in review for s in (ARCHIVE, digest, str(folder), "excel_create_workbook",
                                          "Schema SHA-256", "Selection SHA-256")), "Wrong selection")
        request = turn("accept excel and continue")
        require(re.search(r"^Open access request\. Use /review 1\b", request, re.M),
                "The agent did not request the new candidate")
        details = send("/review 1", b"Type approve excel or deny excel > ")
        require(digest in details and str(folder) in details, "Wrong grant request")
        send("approve excel", b"Type install excel > ")
        send("install excel", b"Type launch excel > ")
        require(not output.exists(), "Premature workbook")
        if mismatch:
            end = send("launch excel", b'inspect the router before retrying"\r\n')
            require("Connector attachment failed for excel" in end and
                    "available to this agent" not in end and not output.exists(), "Schema mismatch accepted")
            print("Rejected differing live schema before use.")
            return
        final = turn("launch excel and continue")
        require(re.search(r'^Connector "excel_create_workbook" returned [1-9]', final, re.M),
                "Missing successful call")
    with zipfile.ZipFile(output) as book:
        require(book.testzip() is None, "Damaged workbook")
        sheet = xml.fromstring(book.read("xl/worksheets/sheet1.xml"))
    require(not sheet.findall(".//{*}f") and
            [int(row.text) for row in sheet.findall(".//{*}v")] == numbers + [sum(numbers)],
            "Workbook differs from the original task")
    print("Verified three ordered values and their sum in launch.xlsx.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    parser.add_argument("--mismatch", action="store_true")
    parser.add_argument("--registry", action="store_true",
                        help="Use a real public registry search and check rejection of an unrelated archive first")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        exercise(options.binary.resolve(strict=True), options.config.resolve(strict=True),
                 options.model, Path(tmp).resolve(), options.mismatch, options.registry)
