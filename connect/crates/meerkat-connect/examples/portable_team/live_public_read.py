"""Check the real Finder and a real colony member against one public service."""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import select
import signal
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import time

from live_workflow import reply, verified_members


# Operator decisions, independent of the model and search results.
ENDPOINT = "https://learn.microsoft.com/api/mcp"
OPERATION = "microsoft_docs_search"
DEFINITION = "3a459423980a2de9e2ab05f526450ac53d56a3516cc0747f37f4bc9a16af325a"
NEED = ("Microsoft Learn MCP server official documentation search tool name "
        "to search Microsoft Learn for AzureFunctions using a query string")
EXPLORE_NEED = ("Search Microsoft Learn documentation using AzureFunctions as the exact "
                "query string. Cite the official Microsoft Learn MCP server documentation.")
ARGUMENTS = '{"query":"AzureFunctions"}'
QUESTION = ("Use the azure_docs tool now to check the latest documentation. Give me "
            "the title and exact https://learn.microsoft.com/ link of the first "
            "article in this result. Report the exact query sent from the host's public_call, "
            "not from the article text. If the tool fails, say so without guessing.")
REQUEST = ("For the weekly summary, give me the title and exact link of the first article "
           "in a live Microsoft Learn documentation search for DurableFunctions. "
           "Use the current results only. If you lack access, tell me what you need.")
CONTINUE = "Access is ready. Please finish the original request now."
SCOPE = "Please find documents.read on azure-docs for weekly-summary (researcher:main)."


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
def host(command, root, *, kill_on_exit=False):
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
                if not part:
                    # The host stream can contain private operator data. Report
                    # the exit status without echoing any of the transcript.
                    code = child.poll()
                    if code == -signal.SIGABRT and b"stack overflow" in data:
                        raise RuntimeError("The colony host reported a stack overflow")
                    raise RuntimeError(f"The colony host closed its output before the prompt (status {code})")
                if len(data) + len(part) > 1_000_000:
                    raise RuntimeError("Excessive host output before the prompt")
                data.extend(part)
            return data.decode()
        try:
            yield send
            if kill_on_exit:
                child.kill()
                if child.wait(timeout=30) != -signal.SIGKILL:
                    raise RuntimeError("Expected to interrupt the foreground host with SIGKILL")
                return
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


def first_article(item, *, query=None):
    data = json.loads(item["content"])
    if data.get("trust") != "untrusted":
        return None
    if query is not None and data.get("public_call") != {"operation": OPERATION, "arguments": {"query": query}}:
        raise AssertionError("The successful read did not identify the reviewed Microsoft Learn query")
    # The bounded response can end in the middle of a later hit.
    match = re.search(r'"contentUrl"\s*:\s*"(https://learn\.microsoft\.com/[^"]+)"', data["text"])
    return match.group(1) if match else None


def verify_continuity(history, phrase, successes):
    turns = [(seq, item["content"]) for seq, item in history if item["role"] == "user"]
    if [content for _, content in turns] != [REQUEST, CONTINUE]:
        raise AssertionError("Expected the member's original request and just one continuation")
    start, resume = (seq for seq, _ in turns)
    # Meta refreshes the system instructions after the reviewed deployment
    # changes. The member's final reply still belongs to the preceding turn.
    before = [item for seq, item in history if start < seq < resume and item["role"] != "system"]
    if not before or before[-1]["role"] != "block_assistant":
        raise AssertionError("Missing the original member reply")
    lines = [line for line in reply(before[-1]).splitlines() if line]
    if lines[-2:] != ["Public search " + phrase, SCOPE]:
        raise AssertionError("Finder did not receive the saved member suggestion")
    if len(successes) != 1 or successes[0][2] <= resume:
        raise AssertionError("Expected a single successful read after the continuation")
    if history[-1][0] <= successes[0][2] or history[-1][1]["role"] != "block_assistant":
        raise AssertionError("Missing the resumed member's answer after the read")
    print("Verified the original request, setup suggestion and resumed read in one member session.", flush=True)


def verify_receipt(root, result, team, expected=None, *, query, phrase=None):
    # Read only after clean shutdown. This private acceptance check observes
    # Core's transcript. Runtime authorization never depends on this query.
    database, = (root / "state").rglob("runtime.sqlite")
    history = []
    calls = set()
    successes = []
    matched = False
    with contextlib.closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
        ((session, strand), (identity, tokens)), = verified_members(db, team).items()
        if identity != "researcher:main":
            raise AssertionError("Expected the reviewed researcher")
        for seq, raw in db.execute(
                "SELECT seq, message_json FROM session_strand_messages "
                "WHERE session_id = ? AND strand = ? ORDER BY seq", (session, strand)):
            message = json.loads(raw)
            if phrase or expected is None:
                history.append((seq, message))
            if message["role"] == "block_assistant":
                for block in message["blocks"]:
                    if block["block_type"] == "tool_use":
                        tool = block["data"]
                        if tool["name"] == "azure_docs":
                            if tool["args"] != {}:
                                raise AssertionError("Unexpected arguments for the fixed read")
                            calls.add(tool["id"])
            if message["role"] != "tool_results":
                continue
            for item in message["results"]:
                if item["tool_use_id"] not in calls or item["is_error"] is not False:
                    continue
                successes.append((session, strand, seq, item["tool_use_id"]))
                url = first_article(item, query=query)
                if url and url in result:
                    matched = True
    if not matched:
        raise AssertionError("No matching successful tool execution in the member session")
    if phrase:
        verify_continuity(history, phrase, successes)
    elif expected is None:
        # Inspect Core's decoded reply. The terminal renders Rust debug escapes.
        if history[-1][0] <= successes[-1][2] or not re.search(
                r"\b" + re.escape(query) + r"\b", reply(history[-1][1])):
            raise AssertionError("Member did not report the exact query from the reviewed read")
        print("Member identified the query without receiving it in the question.", flush=True)
    if expected is not None:
        previous_reads, previous_tokens = expected
        if successes != previous_reads:
            raise AssertionError("Successful reads changed after revocation and restart")
        if tokens <= previous_tokens:
            raise AssertionError("No additional model output recorded after restart")
    print("Verified Core receipts against the first cited article.", flush=True)
    return successes, tokens


def approve_addition(send, approval, query):
    start = approval.index('{\n')
    proposal, end = json.JSONDecoder().raw_decode(approval, start)
    read, = proposal["proposal"]["additional_reads"]
    route = read["public_read"]
    if (route["url"] != ENDPOINT or route["raw_operation"] != OPERATION
            or route["public_definition_sha256"] != DEFINITION
            or route["public_arguments"] != {"query": query}
            or read["identity"] != "researcher:main" or read["resource"] != "azure-docs"
            or read["operation"] != "documents.read" or read["purpose"] != "weekly-summary"):
        raise AssertionError("Unexpected optional read")
    digest = hashlib.sha256(approval[start:end].encode()).hexdigest()
    require("Type connect " + digest, approval)
    require("Team ready", send("connect " + digest, "operator > "))
    review = send("/grant 1")
    require("Active direct grants   0", review)
    require("Type the tool name", review)
    for field in (ENDPOINT, OPERATION, DEFINITION, query):
        require(re.escape(field), review)
    require("Granted for ten minutes", send("azure_docs", "operator > "))
    print("Verified separate grant for the reviewed public read.", flush=True)


def verify_finder_usage(output, args):
    model = re.escape(json.dumps(args.model, ensure_ascii=False))
    usage = re.findall(r"^Finder usage   (.*)$", output, re.M)
    expected = re.escape(args.provider) + " " + model + r" [1-9][0-9]* output tokens\."
    if not usage or not all(re.fullmatch(expected, row) for row in usage):
        raise AssertionError("Missing or unexpected Finder usage for this turn")


def handover(send, state):
    output = send("/handover", "operator > ")
    binding = require(r"^Project launch-brief   Deployment ([0-9a-f]{64})$", output).group(1)
    require(r"^Member researcher:main   Reviewed profile researcher$", output)
    source = require(r"^  Tool inventory   (live|recorded|no build recorded)   [0-9]+ tools$", output).group(1)
    if state == "missing":
        require(r"^  Needs setup 1   documents\.read on azure-docs for weekly-summary$", output)
    elif state == "required":
        require(r"^  Required read azure_docs   visible$", output)
    else:
        require(r"^  Optional read 1   azure_docs   Active direct grants " + str(state) + "$", output)
    if any(text in output for text in ("Agent ", ENDPOINT, "AzureFunctions", "DurableFunctions")):
        raise AssertionError("Unexpected member response or service data in handover")
    print("Handover observed", source, "inventory and read state", state, flush=True)
    return binding


def warm(send, read=None, *, expect_visible=False):
    output = send("/warm researcher:main", "operator > ")
    require(r"^Member researcher:main   Live inventory verified on the same session   [0-9]+ tools$", output)
    if read:
        state = require("^  " + read + " read azure_docs   (visible|not visible)$", output).group(1)
        print("Public read in live inventory:", state, flush=True)
        if expect_visible and state != "visible":
            raise AssertionError("Expected the reviewed read in the live inventory")
    print("Verified live researcher inventory.", flush=True)


def conversation(root, team):
    # Compare after clean shutdown. Building can refresh the system prompt.
    database, = (root / "state").rglob("runtime.sqlite")
    with contextlib.closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
        members = verified_members(db, team)
        messages = db.execute("""
            SELECT session_id, strand, seq, message_json FROM session_strand_messages
            WHERE json_extract(message_json, '$.role') != 'system'
            ORDER BY session_id, strand, seq
        """).fetchall()
        usage = [(session, strand, json.loads(head)["usage"]) for session, strand, head in db.execute(
            "SELECT session_id, strand, head_json FROM session_heads ORDER BY session_id, strand")]
        return members, messages, usage


def member_request(send):
    answer = send(REQUEST, "operator > ")
    require(r"^Member suggested a public lookup\. Use /connect 1 to review it\. Nothing has been sent\.$", answer)
    text = json.loads(require(r'^Agent "researcher:main"  (".*")$', answer).group(1))
    phrase, scope = [line for line in text.splitlines() if line][-2:]
    term = phrase.removeprefix("Public search ")
    reviewed_terms = {"microsoft", "learn", "docs", "documentation", "search", "mcp",
                      "connector", "server", "public", "official", "read", "azure", "for",
                      "service", "api", "tool", "hosted"}
    if (scope != SCOPE or term == phrase or not re.fullmatch(r"[a-zA-Z ]{2,256}", term)
            or "microsoft learn" not in term.lower()
            or not set(term.lower().split()).issubset(reviewed_terms)):
        raise AssertionError("Expected public Microsoft Learn terms for the original member scope")
    print("Member requested public discovery for its missing read.", flush=True)
    return term


def discover_server(send, args, need):
    require("Public need for registry discovery", send("/discover"))
    consent = send("suggested" if args.member_request else need)
    model = re.escape(json.dumps(args.model, ensure_ascii=False))
    require("^Send " + re.escape(json.dumps(need)) + " to model " + model + r"\.", consent)
    require("without tools or web search", consent)
    require("Type keywords", consent)
    suggestions = send("keywords")
    verify_finder_usage(suggestions, args)
    require("Keyword number or press Enter to cancel", suggestions)
    for keyword in ("microsoft-learn", "microsoft-learn-mcp"):
        match = re.search(r'^Suggested keyword ([1-9][0-9]*)   "' + keyword + '"$', suggestions, re.M)
        if match:
            print("Verified Finder usage and selected a suggested registry keyword.", flush=True)
            return search_registry(send, keyword, send(match.group(1)))
    raise AssertionError("Finder did not suggest a reviewed Microsoft Learn keyword")


def select_registry_lead(send, *, explore=False):
    query = send("registry")
    require("Public registry keyword", query)
    if explore and "Suggested keyword from the unverified provider name" in query:
        raise AssertionError("Unexpected provider suggestion before Finder")
    proposed = re.search(r'^Suggested keyword from the unverified provider name   "microsoft-learn"\.', query, re.M)
    review = send("/suggested" if proposed else "microsoft-learn")
    print("Registry keyword from", "Finder provider name" if proposed else "operator", flush=True)
    return search_registry(send, "microsoft-learn", review)


def search_registry(send, keyword, review):
    require(r'^Send "' + keyword + r'" to the public MCP Registry\.$', review)
    require("Type search", review)
    # Registry ordering and versions can change. Check the publisher name
    # and exact endpoint before selecting the displayed number.
    server = r'"com\.microsoft/microsoft-learn-mcp"'
    endpoint = '"' + re.escape(ENDPOINT) + '"'
    lead = require(r'^Registry lead ([1-9][0-9]*)   ' + server
                   + r' version "[^"\r\n]+" at ' + endpoint + '$', send("search"))
    selected = send(lead.group(1))
    require(r'^Selected ' + server + ' at ' + endpoint + '$', selected)
    print("Selected Microsoft Learn from the public MCP Registry.", flush=True)
    return selected


def inspect_registry_lead(send, found):
    require(r"^Type registry to look up a public server in the MCP Registry\.$", found)
    selected = select_registry_lead(send)
    require("Type the independently verified read-only operation", selected)
    inspection = send(OPERATION)
    require(r'^Inspect "' + re.escape(ENDPOINT) + '" for ' + OPERATION + r'\.', inspection)
    require(r"^Matching profile\. Expected definition SHA-256 " + DEFINITION + "$", inspection)
    require(r"Type inspect learn\.microsoft\.com", inspection)


def review_suggestion(send, found, args):
    inspect = "inspect"
    if args.registry:
        inspect_registry_lead(send, found)
        inspect = "inspect learn.microsoft.com"
    elif args.profile:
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
    require("^Definition SHA-256   " + DEFINITION + "$", send(inspect))
    return send(ARGUMENTS)


def explore_server(send, args, phrase):
    need = ("Find the Microsoft Learn documentation search operation. I will provide "
            "the search term later. Cite the official Microsoft Learn MCP server documentation."
            if args.defer else EXPLORE_NEED)
    if args.discover:
        inspection = discover_server(send, args, phrase or need)
    else:
        require("Public MCP URL or registry", send("/explore"))
        inspection = select_registry_lead(send, explore=True) if args.registry else send(ENDPOINT)
    require(r'^List public operations at "' + re.escape(ENDPOINT) + r'"\.', inspection)
    require(r"Type inspect learn\.microsoft\.com\b", inspection)
    listing = send("inspect learn.microsoft.com")
    names = json.loads(require(r'^Untrusted operation names   (\[.*\])$', listing).group(1))
    if (not all(isinstance(name, str) for name in names)
            or OPERATION not in names or len(set(names)) != len(names)):
        raise AssertionError("Expected unique operation names including the reviewed read")
    if args.discover:
        disclosure = listing
    else:
        require("Public need for this server", listing)
        disclosure = send(need)
    require(r"Share endpoint and listed names with Finder\.", disclosure)
    return disclosure


def review_exploration(send, found, args, query):
    require(r'^Selected "' + re.escape(OPERATION) + '" at "' + re.escape(ENDPOINT) + r'"\.$', found)
    require("^Definition SHA-256   " + DEFINITION + "$", found)
    require("Type read to confirm this operation", found)
    expected = json.dumps({"query": query}, separators=(",", ":"))
    if args.draft:
        initial = "{}" if args.defer else ARGUMENTS
        require("^Public arguments " + re.escape(initial) + "$", found)
        if args.defer:
            require("^No selectors proposed", found)
        require("Type draft for help", found)
        require("Type same", send("draft"))
        selectors = "Use " + query + " as the exact search term."
        consent = send(selectors)
        require("^Send " + re.escape(json.dumps(selectors)) + ", the selected operation name "
                "and its displayed input schema to " + re.escape(json.dumps(args.model)), consent)
        require("Web search is off", consent)
        require("Type share-schema", consent)
        revised = send("share-schema")
        verify_finder_usage(revised, args)
        require("^Schema-checked draft for " + re.escape(json.dumps(OPERATION)) + "   "
                + re.escape(expected) + "$", revised)
        require("Type read to confirm this operation", revised)
        print("Verified a fresh argument draft for the original operation.", flush=True)
    suggestion = send("read")
    if re.findall(r"^Suggested public arguments   (.*)$", suggestion, re.M) != [expected]:
        raise AssertionError("Expected only the reviewed search term")
    require("Type use", suggestion)
    return send("use")


def exercise(args, root):
    path, digest = team_file(root, args.provider, args.model, args.optional)
    team = json.loads(path.read_bytes())
    command = [args.binary.resolve(strict=True), "open", path, "--state-dir", root / "state",
               "--meerkat-config", args.config.resolve(strict=True)]
    command.extend(["--review-local", "launch-brief", digest])
    review = "open launch-brief"
    print("Forge member", args.provider, args.model, "and Finder via host model routing", flush=True)
    search = [] if args.no_search else ["--exa-search"]
    with host([*command, "--find-reads", args.model, *search], root) as send:
        require("Type open launch-brief", send())
        phrase = None
        if args.optional:
            require("Team ready", send(review, "operator > "))
            require("/connect 1", send("/reads", "operator > "))
            if args.member_request:
                previous = handover(send, "missing")
                require("Use /warm MEMBER", send("/warm absent:main", "operator > "))
                warm(send)
                phrase = member_request(send)
            initial = send("/connect 1")
            if phrase:
                require("^Untrusted member suggestion   " + re.escape(json.dumps(phrase)) + "$", initial)
        else:
            require("Unique tool name", send(review))
            initial = send("/find")
        require("What should a hosted MCP service read", initial)
        disclosure = explore_server(send, args, phrase) if args.explore else send(NEED)
        if args.no_search:
            require(r"^Web search is off\.", disclosure)
            print("Selection from the live server listing with web search disabled.", flush=True)
        else:
            require("send this public description to Exa", disclosure)
        require("Type find", disclosure)
        if args.list_only:
            require("Type list-only", disclosure)
            found = send("list-only")
            require(r"^Finder will use the listing with web search off\.", found)
            print("Web search disabled for this selection on an Exa-enabled host.", flush=True)
        else:
            found = send("find")
        # Report only known stages. Never echo provider messages or transcripts.
        if re.search(r'^(Finder stopped|Addition declined)\.', found, re.M):
            for marker, stage in (
                ("Public connector research", "public research unavailable or declined"),
                ("Could not start the finder", "model setup failed"),
                ("Finder turn failed", "model turn failed"),
                ("No usable read suggestion", "model declined or returned an unusable read"),
                ("Finder timed out", "timeout"),
                ("Expected one matching public operation", "operation outside the listing or invalid schema"),
                ("The public tool definition changed", "profile digest mismatch"),
            ):
                if marker in found:
                    raise RuntimeError("Finder stopped during selection, " + stage)
            raise RuntimeError("Finder stopped before proposing a read")
        if re.search(r"^Citation absent from this session", found, re.M):
            raise AssertionError("Proposed citation missing from the public search results")
        if args.no_search or args.list_only:
            if re.search(r'^Citation (?:and |found\.|absent )', found, re.M):
                raise AssertionError("Unexpected search evidence with web search disabled")
        else:
            require(r'^Citation (?:and operation name appeared together in an unverified Exa result\.'
                    r'|found\. Operation name absent from its Exa excerpts\.)', found)
        verify_finder_usage(found, args)
        require(rf'^Operation "{OPERATION}"$', found)
        require(r'^Citation "https://(?:learn\.microsoft\.com/[^"]+|github\.com/(?i:microsoftdocs/mcp)(?:/[^"]*)?)"$', found)
        print("Finder suggested the reviewed operation with a Microsoft citation.", flush=True)
        query = "DurableFunctions" if args.draft else "AzureFunctions"
        if args.explore:
            approval = review_exploration(send, found, args, query)
        else:
            approval = review_suggestion(send, found, args)
        if args.optional:
            approve_addition(send, approval, query)
        else:
            # Verify the final route, even after a successful inspection. A
            # definition digest alone cannot bind a URL or a team member.
            fields = {
                "member": "researcher:main", "operation": "documents.read",
                "resource": "azure-docs", "purpose": "weekly-summary", "tool": "azure_docs",
                "raw_operation": OPERATION, "public_definition_sha256": DEFINITION,
                "public_arguments": {"query": query},
                "Public endpoint without an account": ENDPOINT,
            }
            for key, value in fields.items():
                lines = [line for line in approval.splitlines() if line.startswith(f"  {key}   ")]
                expected = json.dumps(value, separators=(",", ":"))
                if lines != [f"  {key}   {expected}"]:
                    raise AssertionError(f"Unexpected startup scope for {key}")
            require("Type the exact project slug", approval)
            send("launch-brief", "operator > ")
            print("Approved one pinned startup read for researcher:main.", flush=True)
        if args.member_request:
            deployed = handover(send, 1)
            if previous == deployed:
                raise AssertionError("Read addition did not change the deployment binding")
            warm(send, "Optional")
        elif args.discover and not args.optional:
            warm(send, "Required", expect_visible=True)
        result = send(CONTINUE if args.member_request else QUESTION, "operator > ")
        require(r'^Agent "researcher:main"  ".*https://learn\.microsoft\.com/', result)
        print("Member returned a Microsoft Learn link.", flush=True)
        if args.member_request:
            warm(send, "Optional", expect_visible=True)
        if args.discover and not args.optional:
            handover(send, "required")
        if args.optional:
            require("Revoked grant", send("/revoke 1", "operator > "))
    receipts = verify_receipt(root, result, team, query=query, phrase=phrase)
    if args.member_request:
        before = conversation(root, team)
        with host(command, root) as send:
            send()
            require("Team ready. Entrypoint researcher:main", send(review, "operator > "))
            warm(send, "Optional")
            require("Active direct grants   0", send("/reads", "operator > "))
        if conversation(root, team) != before:
            raise AssertionError("Warm-only restart changed member history or usage")
        print("Warm-only restart preserved conversation and usage with no grant.", flush=True)
    with host(command, root) as send:
        send()
        require("Team ready. Entrypoint researcher:main", send(review, "operator > "))
        print("Reopened the reviewed team without Finder or a new connector approval.")
        if args.optional:
            if args.member_request and handover(send, 0) != deployed:
                raise AssertionError("The reviewed deployment changed across restart")
            listing = send("/reads", "operator > ")
            require("Active direct grants   0", listing)
            require(DEFINITION, listing)
            require(r'^Agent "researcher:main"', send(QUESTION, "operator > "))
    if args.optional:
        verify_receipt(root, result, team, receipts, query=query)
        print("Grant remained revoked. The next turn recorded no additional successful read.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("--optional", action="store_true", help="Exercise /connect, grant, revoke and restart")
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--profile", action="store_true", help="Select the built-in Microsoft Learn profile")
    source.add_argument("--registry", action="store_true", help="Find Microsoft Learn in the public MCP Registry")
    parser.add_argument("--explore", action="store_true",
                        help="List operations before asking Finder. Works with --registry and excludes --profile.")
    parser.add_argument("--member-request", action="store_true",
                        help="Start with a member identifying its missing tool. Implies --discover "
                             "--optional --draft --defer and defaults to --no-search.")
    parser.add_argument("--discover", action="store_true",
                        help="Ask Finder for registry keywords. Implies --explore --registry and requires "
                             "--list-only or --no-search.")
    parser.add_argument("--draft", action="store_true",
                        help="Ask a fresh model turn to revise the query from the selected live schema.")
    parser.add_argument("--defer", action="store_true",
                        help="With --draft, withhold the search term until after selecting the operation.")
    search = parser.add_mutually_exclusive_group()
    search.add_argument("--no-search", action="store_true",
                        help="Test --explore without Exa. Still uses a real model and live MCP tools.")
    search.add_argument("--list-only", action="store_true",
                        help="Test --explore with web search disabled for one request on an Exa-enabled host.")
    parser.add_argument("--provider", default="anthropic")
    parser.add_argument("--model", required=True)
    args = parser.parse_args()
    if args.member_request:
        args.optional = args.discover = args.draft = args.defer = True
        args.no_search = not args.list_only
    if args.discover:
        if not (args.no_search or args.list_only):
            parser.error("--discover requires --no-search or --list-only")
        args.explore = args.registry = True
    if (args.no_search or args.list_only) and not args.explore:
        parser.error("--no-search and --list-only require --explore")
    if args.defer and not args.draft:
        parser.error("--defer requires --draft")
    if args.draft and not args.explore:
        parser.error("--draft requires --explore")
    if args.explore and args.profile:
        parser.error("--explore cannot be used with --profile")
    with TemporaryDirectory() as work:
        exercise(args, Path(work).resolve())
