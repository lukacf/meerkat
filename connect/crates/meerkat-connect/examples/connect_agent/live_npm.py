"""Exercise agent-led npm discovery and a real AllUnits conversion.

This billable, opt-in exercise automates operator decisions. It runs reviewed
third-party code as your OS user. Read the instructions before approving it.
"""

import argparse
import json
import os
import re
import secrets
import tempfile
from pathlib import Path

from agent_terminal import terminal

TARBALL = "084fd8d72904e2284d436c6980feba2c13fadcbbd87a64e95b62bdbb1bc9dcb5"


def check(condition):
    if not condition:
        raise AssertionError("Missing expected live evidence")


def usage(screen, model):
    (receipt,) = re.findall(r"^Model usage   (.+)$", screen, re.MULTILINE)
    rows = json.loads(receipt)
    check(
        rows
        and all(
            r["model"] == model
            and r["output"] > 0
            and r["presented"] > 0
            and r["convention"] != "host_declared_inclusive_input_total"
            for r in rows
        )
    )
    print("Provider", rows[0]["provider"], model, len(rows), flush=True)


def stage(text):
    print(text, flush=True)


def exercise(binary, config, model, node, pin, root):
    args = [
        binary,
        "agent",
        "--config",
        config,
        "--model",
        model,
        "--registry-search",
        "--node",
        node,
        "--report-model-usage",
    ]
    env = dict(os.environ, HOME=str(root), XDG_CONFIG_HOME=str(root / ".config"))
    with terminal(args, root, env, timeout=180, private=True) as exchange:

        def send(*args):
            output = exchange(*args)
            check(not re.search(r"^Connector ", output, re.MULTILINE))
            return output

        stage("Check empty local catalog")
        check(
            not re.search(
                r"^(Candidate |Unverified suggestion )", send("/list"), re.MULTILINE
            )
        )
        hours = secrets.randbelow(9000) + 101
        stage("Independent registry discovery from a unit conversion request")
        need = (
            f"I need to convert {hours} hours into minutes with a new local MCP tool. "
            "Please search the public MCP Registry for units. I want a general-purpose unit conversion "
            "npm stdio server that works locally without an account. Recommend the best matching npm "
            "release for review, and wait for the operator to share its tool inventory. Once connected, "
            "use the converter for the original task, using symbols h and min. Return only the integer result."
        )
        first = send(need)
        usage(first, model)
        stage("Check model recommendation against reviewed registry entry")
        menu = send("/setup", b"Setup number or cancel > ")
        (lead,) = re.findall(
            r'^Setup ([0-9]+)   Unverified npm stdio server · "org\.allunits/allunits-mcp" version "[^"]+" · npm "allunits-mcp" version "1\.0\.2"\r?\n    Agent recommends this npm package ',
            menu,
            re.MULTILINE,
        )
        stage(
            "Check fetched archive, dependency set and independent tarball pin before any launch"
        )
        send(lead, b"Type fetch npm allunits-mcp@1.0.2 > ")
        review = send(
            "fetch npm allunits-mcp@1.0.2", b"Approved archive SHA-256 or cancel > "
        )
        raw = review[review.index("{\r\n") :]
        data, _ = json.JSONDecoder().raw_decode(raw)
        (pkg,) = data["packages"]
        check(pkg["sha256"] == TARBALL and pkg["path"] == "node_modules/allunits-mcp")
        check(
            data["package"] == "allunits-mcp"
            and data["version"] == "1.0.2"
            and data["archive_sha256"] == pin
        )
        check(
            data["entrypoint"] == "node_modules/allunits-mcp/server.mjs"
            and data["license"] == "MIT"
        )
        name = data["server"]
        check(
            name == "npm-" + data["lock_sha256"][:24]
            and re.fullmatch("npm-[a-f0-9]{24}", name)
        )
        stage("Verify local listing and choose from public operation names")
        launch = f"launch {name} once to list tools"
        preview = send(pin, f"Type {launch} > ".encode())
        check(pin in preview and data["lock_sha256"] in preview)
        tools = send(launch, b"Operation number for software review or cancel > ")
        check(
            re.findall(r'^Operation \d+   "(\w+)"', tools, re.MULTILINE)
            == ["convert_unit", "get_factor", "list_units"]
        )
        sharing = send("agent", f"Type choose {name} > ".encode())
        check("convert_unit" in sharing and pin not in sharing)
        stage(
            "Check independent model operation choice and classify its observed schema"
        )
        choice = send("choose " + name, f"Type review {name} convert_unit > ".encode())
        usage(choice, model)
        check("Agent suggested convert_unit" in choice)
        send(
            "review " + name + " convert_unit",
            b"Classify all arguments as read or write > ",
        )
        offer = send("read", f"Type accept {name} > ".encode())
        check(pin in offer and name + "_convert_unit" in offer)
        stage("Require member request and separate grant, install and launch")
        pending = send("accept " + name + " and continue")
        usage(pending, model)
        check("Open access request. Use /review 1" in pending)
        grant = send("/review 1", f"Type approve {name} or deny {name} > ".encode())
        check(pin in grant)
        send("approve " + name, f"Type install {name} > ".encode())
        send("install " + name, f"Type launch {name} > ".encode())
        stage("Check connector execution and randomized numerical result")
        result = exchange("launch " + name + " and continue")
        usage(result, model)
        check(
            re.search(
                r'^Connector "' + name + r'_convert_unit" returned 1 content blocks\.',
                result,
                re.MULTILINE,
            )
        )
        (reply,) = re.findall(r"^Agent reply   (.+)$", result, re.MULTILINE)
        check(json.loads(reply).strip() == str(hours * 60))
        stage(
            "Verified agent-led discovery, listing, review, installation, grant and local use"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    parser.add_argument("--node", required=True, type=Path)
    parser.add_argument(
        "--approve-archive", required=True, help="Independently reviewed MCPB SHA-256"
    )
    parser.add_argument(
        "--approve-local-trial",
        required=True,
        action="store_true",
        help="Approve listing, installing, granting and running this pinned local converter",
    )
    options = parser.parse_args()
    if (
        not re.fullmatch("[0-9a-f]{64}", options.approve_archive)
        or options.approve_archive == TARBALL
    ):
        parser.error(
            "Provide the reviewed local MCPB SHA-256, distinct from the npm tarball digest."
        )
    with tempfile.TemporaryDirectory() as work:
        exercise(
            options.binary.resolve(strict=True),
            options.config.resolve(strict=True),
            options.model,
            options.node.resolve(strict=True),
            options.approve_archive,
            Path(work).resolve(),
        )
