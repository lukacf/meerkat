"""One real agent discovers an unconfigured Swiss departure board and writes a workbook."""
import argparse
import json
import os
from pathlib import Path
import re
import tempfile

from agent_terminal import CONNECT, terminal
from live_public_read import recommended_listing, require
from report import Report, verify_departures, workbook_cells


# Operator decisions from https://transport.opendata.ch/docs.html and a
# separate, reviewed tools/list. No service-specific production profile.
ENDPOINT = "https://transport.opendata.ch/mcp"
# The server omits UI visibility. Core projects this as model_and_app.
DEFINITION = "41855f17f9e296b2fc65e5c7d1e475158977ea165e6411df7c4e97f190b3d42b"
TASK = (
    "I'd like a complete live departures board from Bern station in Switzerland in Excel. "
    "Request a limit of four departures. If the service returns more, include every one. "
    "Use one row per returned departure, with columns Time, Destination, Source, Heading. "
    "Copy the time as HH:MM and destination as printed. In Source copy the whole "
    "original departure line verbatim including its leading dash, and in Heading "
    "repeat the exact original board heading including the date and punctuation. "
    "Use the live board once and keep that snapshot for the workbook. "
    "Keep the original row order even for tied times and repeated services. "
    "Use the writer's automatic copy with null in each Source and Heading cell. "
    "For Destination copy the full place name between ' to ' and the carrier, "
    "excluding the carrier in parentheses. Keep the accents."
)


def check_initial_suggestions(output):
    # The need is model-authored prose. Only the host can match a suggestion
    # to its built-in writer and offer /workbook directly below that row.
    writer = re.compile(r'Unverified suggestion [1-9][0-9]*   "(?ai:meerkat)" for "(?:[^"\\\r]|\\.)+" '
                        r'via "save_workbook"   "[^"\\\r]+"\r?')
    lines = output.split("\n")
    for index, line in enumerate(lines):
        if not line.startswith("Unverified suggestion "):
            continue
        if (not writer.fullmatch(line) or index + 1 == len(lines)
                or not lines[index + 1].startswith("Local setup available. Use /workbook ")):
            raise AssertionError("Unexpected operation proposed before inspection")


def select(send, first):
    require(r"^Registry search started\.", first)
    check_initial_suggestions(first)
    lead, _ = recommended_listing(first, "ch.opendata/transport", ENDPOINT)
    print("Matched the agent recommendation to the independent Swiss transport listing.", flush=True)
    review = send("/explore " + lead[1], b"Server name > ")
    require(r"^Unverified registry listing   " + re.escape(lead[2]) + r"\r?$", review)
    require(r'^Unverified website   "https://transport\.opendata\.ch/docs\.html" \(not visited\)\r?$', review)
    confirmation = "inspect rail at transport.opendata.ch"
    setup = send("rail", f"Type {confirmation} > ".encode())
    require(r'^Inspect "' + re.escape(ENDPOINT) + '" for available operations', setup)
    listing = send(confirmation, b"Type choose rail > ")
    names = json.loads(require(r"^Untrusted operation names   (.+)$", listing)[1])
    if "departures" not in names or len(names) < 2:
        raise AssertionError("Expected multiple live options including the reviewed operation")
    choose = b"Type use to review this scope or edit to replace it > "
    missing = b"Type draft to share the schema or edit for manual scope > "
    inspection = send("choose rail", (choose, missing, CONNECT))
    if not re.search(r"^Agent selected ", inspection, re.M):
        count = len(re.findall(r"^Unverified suggestion ", inspection, re.M))
        for marker in ("Expected one new public read suggestion", "Expected an operation from",
                       "Expected one matching public operation", "Finder stopped", "No new proposal"):
            if marker in inspection:
                raise AssertionError(f"Inspection stopped at {marker}. Suggestions {count}")
        raise AssertionError(f"No operation selected from the inspected listing. Suggestions {count}")
    require(r'^Agent selected departures on "' + re.escape(ENDPOINT) +
            r'" citing "https://transport\.opendata\.ch/docs\.html" ', inspection)
    require("^Inspected definition SHA-256 " + DEFINITION + r"\r?$", inspection)
    if inspection.endswith(missing.decode()):
        inspection = send("draft", choose)
    draft = require(r"^Unverified agent draft   Read ([A-Za-z0-9_.-]+) for ([A-Za-z0-9_.-]+) via departures with (.+)$",
                    inspection)
    selectors = json.loads(draft[3])
    # The pinned schema defaults to departures. Accept an explicit false too.
    scope = ['"limit": Number(4)', '"station": String("Bern")']
    if "arrivals" in selectors and selectors["arrivals"] is False:
        scope.insert(0, '"arrivals": Bool(false)')
        del selectors["arrivals"]
    if selectors != {"limit": 4, "station": "Bern"} or type(selectors["limit"]) is not int:
        raise AssertionError("Expected the approved limit of four from Bern")
    offer = send("use", b"Type accept rail > ")
    require(r'^No account on "' + re.escape(ENDPOINT) +
            r'"\. Inspected tool definition SHA-256 ' + DEFINITION + r'\r?$', offer)
    require(r'^Read only ' + re.escape(draft[1]) + ' for ' + re.escape(draft[2]) +
            r' with exactly \{' + re.escape(", ".join(scope)) + r'\}\r?$', offer)
    pin = require(r"^Review SHA-256 ([0-9a-f]{64})\.", offer)[1]
    pending = send("accept rail and continue")
    require(r"^Candidate 1 +rail / departures as rail_departures", pending)
    require(r"^Open access request\. Use /review 1\b", pending)
    grant = send("/review 1", b"Type approve rail or deny rail > ")
    if pin not in grant or DEFINITION not in grant or "Grant request " not in grant:
        raise AssertionError("Unexpected grant review")
    send("approve rail", b"Type connect rail > ")
    print("Verified the proposed operation, live definition, selectors and grant.", flush=True)


def exercise(binary, config, model, root, *, choose_node=False):
    args = [binary, "agent", "--config", config, "--model", model, "--registry-search",
            "--continue-after-approval", "--public-result-digests", "--report-model-usage"]
    writer = Report(root, args, builtin=True, choose_node=choose_node)
    print("Live departure board and Excel with", model, flush=True)
    with terminal(args, root, os.environ.copy(), timeout=240, private=True) as terminal_send:
        providers = set()

        def exchange(*fields):
            output = terminal_send(*fields)
            receipts = re.findall(r"^Model usage   (.+)$", output, re.M)
            if len(receipts) != len(re.findall(r"^Agent reply   ", output, re.M)):
                raise AssertionError("Missing model usage for a reply")
            for receipt in receipts:
                rows = json.loads(receipt)
                if not rows or any(row["model"] != model or row["presented"] <= 0
                                   or row["output"] <= 0 or row["convention"] == "host_declared_inclusive_input_total"
                                   for row in rows):
                    raise AssertionError("Missing native accounting for the requested model")
                providers.update(row["provider"] for row in rows)
                if len(providers) != 1:
                    raise AssertionError("Provider changed during the task")
                print("Recorded", rows[0]["provider"], model, sum(row["output"] for row in rows),
                      "output tokens across", len(rows), "requests.", flush=True)
            return output

        def send(*fields):
            output = exchange(*fields)
            if re.search(r"^Connector ", output, re.M) or writer.output.exists():
                raise AssertionError("Unexpected execution before approval")
            return output

        if re.search(r"^(Candidate |Unverified suggestion )", send("/list"), re.M):
            raise AssertionError("Expected an empty catalog")
        first = send(TASK)
        select(send, first)
        result = exchange("connect rail")
        require(r'^Connector "rail_departures" returned 1 content blocks\.', result)
        digest = require(r'^Public result "rail_departures" text SHA-256 ([0-9a-f]{64})\r?$', result)[1]
        require(r'^Local setup available\. Use /workbook ', result)
        if writer.output.exists():
            raise AssertionError("Workbook created before writer review")
        outputs = [result]

        def track(*fields):
            outputs.append(exchange(*fields))
            return outputs[-1]

        writer.require_source(digest)
        writer.install_and_write(track, single_request=True)
        if len(re.findall(r'^Connector "rail_departures" ', "\n".join(outputs), re.M)) != 1:
            raise AssertionError("Expected a single snapshot across both grants")
        if not providers:
            raise AssertionError("No recorded provider")
        count = verify_departures(workbook_cells(writer.output), digest)
        print(f"Verified all {count} times, destinations and the complete source against Core.", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    parser.add_argument("--choose-node", action="store_true",
                        help="Start without --node and select the trusted runtime during Excel setup")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        exercise(options.binary.resolve(strict=True), options.config.resolve(strict=True),
                 options.model, Path(work).resolve(), choose_node=options.choose_node)
