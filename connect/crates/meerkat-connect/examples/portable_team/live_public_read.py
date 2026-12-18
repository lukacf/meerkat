"""Check the real Finder and a real colony member against one public service."""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import select
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import time


# Operator decisions, independent of the model and search results.
ENDPOINT = "https://learn.microsoft.com/api/mcp"
OPERATION = "microsoft_docs_search"
DEFINITION = "3a459423980a2de9e2ab05f526450ac53d56a3516cc0747f37f4bc9a16af325a"
NEED = ("Microsoft Learn MCP server official documentation search tool name "
        "to search Microsoft Learn for AzureFunctions using a query string")
QUESTION = ("Use the azure_docs tool now to check the latest documentation. Give me "
            "the title and exact https://learn.microsoft.com/ link of the first "
            "article in this result. If the tool fails, say so without guessing.")


def team_file(root, provider, model, optional):
    # Compile a minimal team through Forge. Only the destination supplies
    # the URL, implementation and reviewed public arguments.
    installer = Path(__file__).resolve().parents[5] / "meta/installer"
    sys.path.insert(0, str(installer))
    from launchkit.portable_team import export_team

    blueprint = json.loads((installer / "examples/capability-requirements/blueprint.json").read_bytes())
    blueprint["target"] = "linux"
    blueprint["agent_classes"][0].update(
        provider=provider, model=model,
        instructions="Research Azure Functions documentation for the launch brief. Cite links from the live documentation tool.")
    reads = blueprint["requirements"]["researcher:main"]
    reads["may_request"] = []
    reads["needs"][0].update(operation="documents.read", resource="azure-docs")
    if optional:
        reads["may_request"] = [dict(reads["needs"].pop(), review="operator")]
    data = export_team(blueprint)
    path = root / "team.json"
    path.write_bytes(data)
    return path, hashlib.sha256(data).hexdigest()


@contextlib.contextmanager
def host(command, root):
    with subprocess.Popen(command, cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, bufsize=0) as child:
        def send(text=None, prompt=" > "):
            if text is not None:
                child.stdin.write((text + "\n").encode())
            data = bytearray()
            deadline = time.monotonic() + 180
            while not data.endswith(prompt.encode()):
                left = deadline - time.monotonic()
                if left <= 0 or not select.select([child.stdout], [], [], left)[0]:
                    raise TimeoutError("No host prompt")
                part = os.read(child.stdout.fileno(), 65536)
                if not part or len(data) > 1_000_000:
                    raise RuntimeError("Unexpected host exit or excessive output")
                data.extend(part)
            return data.decode()
        try:
            yield send
            child.stdin.write(b"/quit\n")
            if child.wait(timeout=30):
                raise RuntimeError("Colony did not close cleanly")
        finally:
            if child.poll() is None:
                child.kill()


def require(pattern, output):
    match = re.search(pattern, output, re.M)
    if not match:
        raise AssertionError(f"Missing host evidence for {pattern!r}")
    return match


def first_article(item):
    data = json.loads(item["content"])
    if data.get("trust") != "untrusted":
        return None
    # The bounded response can end in the middle of a later hit.
    match = re.search(r'"contentUrl"\s*:\s*"(https://learn\.microsoft\.com/[^"]+)"', data["text"])
    return match.group(1) if match else None


def verify_receipt(root, result, expected=None):
    # Read only after clean shutdown. This private acceptance check observes
    # Core's transcript. Runtime authorization never depends on this query.
    database, = (root / "state").rglob("runtime.sqlite")
    calls = set()
    successes = set()
    matched = False
    with contextlib.closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
        for session, strand, raw in db.execute(
                "SELECT session_id, strand, message_json FROM session_strand_messages "
                "ORDER BY session_id, strand, seq"):
            message = json.loads(raw)
            if message["role"] == "block_assistant":
                for block in message["blocks"]:
                    if block["block_type"] == "tool_use":
                        tool = block["data"]
                        if tool["name"] == "azure_docs" and tool["args"] == {}:
                            calls.add((session, strand, tool["id"]))
            if message["role"] != "tool_results":
                continue
            for item in message["results"]:
                if (session, strand, item["tool_use_id"]) not in calls or item["is_error"] is not False:
                    continue
                successes.add((session, strand, item["tool_use_id"]))
                url = first_article(item)
                if url and url in result:
                    matched = True
    if not matched:
        raise AssertionError("No matching successful tool execution in the member session")
    if expected is not None and successes != expected:
        raise AssertionError("Successful reads changed after revocation and restart")
    print("Verified Core receipts against the first cited article.", flush=True)
    return successes


def approve_addition(send, approval):
    start = approval.index('{\n')
    proposal, end = json.JSONDecoder().raw_decode(approval, start)
    read, = proposal["proposal"]["additional_reads"]
    route = read["public_read"]
    if (route["url"] != ENDPOINT or route["raw_operation"] != OPERATION
            or route["public_definition_sha256"] != DEFINITION
            or route["public_arguments"] != {"query": "AzureFunctions"}
            or read["identity"] != "researcher:main" or read["resource"] != "azure-docs"):
        raise AssertionError("Unexpected optional read")
    digest = hashlib.sha256(approval[start:end].encode()).hexdigest()
    require("Type connect " + digest, approval)
    require("Team ready", send("connect " + digest, "operator > "))
    review = send("/grant 1")
    require("Active direct grants   0", review)
    require("Type the tool name", review)
    for field in (ENDPOINT, OPERATION, DEFINITION, "AzureFunctions"):
        require(re.escape(field), review)
    require("Granted for ten minutes", send("azure_docs", "operator > "))
    print("Verified separate grant for the reviewed public read.", flush=True)


def exercise(args, root):
    path, digest = team_file(root, args.provider, args.model, args.optional)
    command = [args.binary.resolve(strict=True), "open", path, "--state-dir", root / "state",
               "--meerkat-config", args.config.resolve(strict=True)]
    command.extend(["--review-local", "launch-brief", digest])
    review = "open launch-brief"
    print("Forge member", args.provider, args.model, "and Finder via host model routing", flush=True)
    with host([*command, "--find-reads", args.model, "--exa-search"], root) as send:
        require("Type open launch-brief", send())
        if args.optional:
            require("Team ready", send(review, "operator > "))
            require("/connect 1", send("/reads", "operator > "))
            send("/connect 1")
        else:
            require("Unique tool name", send(review))
            send("/find")
        require("send this public description to Exa", send(NEED))
        found = send("find")
        if "Finder stopped." in found:
            raise RuntimeError("Finder stopped before proposing a read. Check model and search availability.")
        require(r'Citation (?:and operation name appeared together|found\.)', found)
        require(r'^Operation "microsoft_docs_search"$', found)
        require(r'^Citation "https://(?:learn\.microsoft\.com/[^"]+|github\.com/(?i:microsoftdocs/mcp)(?:/[^"]*)?)"$', found)
        print("Finder suggested the reviewed operation with a Microsoft citation.", flush=True)
        if args.profile:
            require(r"^Type profile to review " + OPERATION + " on " + re.escape(ENDPOINT)
                    + r"\. Expected definition SHA-256 " + DEFINITION + "$", found)
            selection = send("profile")
            require(r'^Inspect "' + re.escape(ENDPOINT) + '" for ' + OPERATION + r'\.', selection)
            require("Type inspect", selection)
            print("Selected the reviewed profile without entering a URL or operation.", flush=True)
        else:
            send("public")
            send(ENDPOINT)
            require("Type inspect", send(OPERATION))
        require("^Definition SHA-256   " + DEFINITION + "$", send("inspect"))
        approval = send('{"query":"AzureFunctions"}')
        if args.optional:
            approve_addition(send, approval)
        else:
            require(r'^  public_arguments   \{"query":"AzureFunctions"\}$', approval)
            require(r'^  tool   "azure_docs"$', approval)
            require(f'^  public_definition_sha256   "{DEFINITION}"$', approval)
            require("Type the exact project slug", approval)
            send("launch-brief", "operator > ")
            print("Approved one pinned startup read for researcher:main.", flush=True)
        result = send(QUESTION, "operator > ")
        require(r'^Agent "researcher:main"  ".*https://learn\.microsoft\.com/', result)
        print("Member returned a Microsoft Learn link.", flush=True)
        if args.optional:
            require("Revoked grant", send("/revoke 1", "operator > "))
    receipts = verify_receipt(root, result)
    with host(command, root) as send:
        send()
        require("Team ready. Entrypoint researcher:main", send(review, "operator > "))
        print("Reopened the reviewed team without Finder or a new connector approval.")
        if args.optional:
            listing = send("/reads", "operator > ")
            require("Active direct grants   0", listing)
            require(DEFINITION, listing)
            require(r'^Agent "researcher:main"', send(QUESTION, "operator > "))
    if args.optional:
        verify_receipt(root, result, receipts)
        print("Grant remained revoked. The next turn recorded no additional successful read.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("--optional", action="store_true", help="Exercise /connect, grant, revoke and restart")
    parser.add_argument("--profile", action="store_true", help="Select the built-in Microsoft Learn profile")
    parser.add_argument("--provider", default="anthropic")
    parser.add_argument("--model", required=True)
    with TemporaryDirectory() as work:
        exercise(parser.parse_args(), Path(work).resolve())
