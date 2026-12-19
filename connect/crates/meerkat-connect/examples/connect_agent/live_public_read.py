"""Research and use one real public documentation connector from an empty catalog."""
import argparse
import json
import os
from pathlib import Path
import re
import tempfile

from agent_terminal import CONNECT, terminal

# These operator decisions are never taken from the model or search results.
ENDPOINT = "https://learn.microsoft.com/api/mcp"
REGISTRY_NAME = "com.microsoft/microsoft-learn-mcp"
OPERATION = "microsoft_docs_search"
# Inspected input schema, provider description and audience. Review any change
# independently in the interactive terminal before updating this exercise.
DEFINITION = "3a459423980a2de9e2ab05f526450ac53d56a3516cc0747f37f4bc9a16af325a"
TASK = (
    "Please use the official Microsoft Learn MCP server to search the documentation "
    "for AzureFunctions and summarize one relevant article with its URL. I want to "
    "try the documentation search operation, not a page fetch or a code sample. "
    "Use a public service that needs no account. Research the connector, propose it "
    "with an official source and include the exact read I would approve. Wait for "
    "my review before using it."
)


def require(pattern, output):
    match = re.search(pattern, output, re.M)
    if not match:
        raise AssertionError(f"Missing host evidence for {pattern!r}")
    return match


def unresolved(send, first, prompt):
    """Both attempts lack a user-selected query. Never authorize an invented one."""
    correction = b"Type retry for one correction or edit for manual scope > "
    manual = b"Resource ID > "
    if not first.endswith("Type draft to share the schema or edit for manual scope > "):
        raise AssertionError("Expected a citation without a draft")
    for command, expected in (("draft", correction), ("retry", manual)):
        output = send(command, (prompt, correction, manual))
        if not output.endswith(expected.decode()):
            raise AssertionError("Expected at most one correction and no invented query")
        reason = require(r"^Draft rejected[.] [^\r\n]+", output)
        print(reason[0], flush=True)
        if re.search(r"^(Candidate |Open access request[.]|Connector )", output, re.M):
            raise AssertionError("Unexpected effects from an incomplete draft")
    send("")
    if re.search(r"^(Candidate |Open access request[.])", send("/list"), re.M):
        raise AssertionError("An unresolved request changed the catalog")
    print("No query supplied. One correction, no candidate and no grant.")


def recommended_listing(output, name, endpoint):
    # Never select a listing just because the independently pinned server
    # appeared in the results. The agent must have singled it out.
    pattern = (
        r'^Registry lead ([1-9][0-9]*)   ("' + re.escape(name) +
        r'" version "[^"\r\n]+" at "' + re.escape(endpoint) +
        r'")\. Use /explore \1 to review\.\r?$')
    lead = require(pattern, output)
    if len(re.findall(pattern, output, re.M)) != 1:
        raise AssertionError("Ambiguous expected registry listing")
    if len(re.findall(r"^Agent recommends registry lead ", output, re.M)) != 1:
        raise AssertionError("Expected exactly one registry recommendation")
    note = require(r'^Agent recommends registry lead ' + lead[1] +
                   r'   (for "[^\r\n]+" · Unverified rationale "[^\r\n]+")\r?$', output)
    return lead, note[1]


def guided_selection(menu, listing, note):
    # Setup numbers belong to this menu alone. Match the entire operator
    # listing, including its version, before using the host's current number.
    matches = re.findall(r"^Setup ([1-9][0-9]*)   Public registry · " +
                         re.escape(listing) + r"\r?$", menu, re.M)
    if len(matches) != 1:
        raise AssertionError("Expected exactly one matching registry setup choice")
    require(r"^Setup " + matches[0] + "   Public registry · " + re.escape(listing) +
            r"\r?\n    Agent recommends this server " + re.escape(note) + r"\r?$", menu)
    return matches[0]


def explore_server(send, prompt, missing, first, registry, guided=False, web=False):
    premature_access = r"^(Candidate |Open access request|Grant request |Review SHA-256 |Offer published\.)"

    def research_only(output):
        if re.search(premature_access, output, re.M) or re.search(r"^Unverified suggestion ", output, re.M):
            raise AssertionError("Unexpected proposal, offer or access during research")
        return output

    research_only(first)
    command = "/explore"
    action = "Setup" if guided else "Exploration"
    confirmation = "inspect learn"
    if registry:
        require(r"^Registry search started\.\r?$", first)
        lead, note = recommended_listing(first, REGISTRY_NAME, ENDPOINT)
        command += " " + lead[1]
        confirmation += " at learn.microsoft.com"
        print("Matched the agent recommendation to the Microsoft Learn listing and endpoint.", flush=True)

    elif web:
        pattern = (r'^Untrusted web suggestion · "[^"\r\n]+" for "[^\r\n]+" at "' + re.escape(ENDPOINT)
                   + r'" · Citation "https://(?:learn\.microsoft\.com/[^"]+|github\.com/(?i:microsoftdocs/mcp)(?:/[^"]*)?)"'
                   + r' · Rationale "[^\r\n]+"\r?$')
        if len(re.findall(r"^Untrusted web suggestion ", first, re.M)) != 1:
            raise AssertionError("Expected one public web suggestion")
        lead = require(pattern, first)
        confirmation += " at learn.microsoft.com"
        print("Matched the web suggestion against the independently expected endpoint.", flush=True)

    def setup_number():
        menu = research_only(send("/setup", b"Setup number or cancel > "))
        if web:
            rows = re.findall(r"^Setup ([1-9][0-9]*)   " + re.escape(lead[0].rstrip("\r")) + r"\r?$", menu, re.M)
            if len(rows) != 1:
                raise AssertionError("Expected a single unchanged Microsoft Learn web suggestion")
            return rows[0]
        return guided_selection(menu, lead[2], note)

    def begin():
        review = research_only(send(setup_number() if guided else command, b"Server name > "))
        if registry:
            require(r"^Unverified registry listing   " + re.escape(lead[2]) + r"\r?$", review)
            response = "learn"
        elif web:
            require("^" + re.escape(lead[0].rstrip("\r")) + r"\r?$", review)
            response = "learn"
        else:
            research_only(send("learn", b"Verified public HTTPS MCP endpoint > "))
            response = ENDPOINT
        setup = research_only(send(response, f"Type {confirmation} > ".encode()))
        require(r'^Inspect "' + re.escape(ENDPOINT) + '" for available operations', setup)

    def cancelled(output, *, menu=False):
        expected = r'^Setup cancelled\.\r?$' if menu else rf'^{action} stopped\. "Cancelled"\r?$'
        require(expected, research_only(output))
        if menu and re.search(r"^(Unverified registry listing |Inspect |Untrusted operation names |Agent reply )",
                              output, re.M):
            raise AssertionError("Menu cancellation started inspection or a model turn")
        catalog = research_only(send("/list"))
        if registry or web:
            require("^" + re.escape(lead[0].rstrip("\r")) + r"\r?$", catalog)
        if registry and recommended_listing(catalog, REGISTRY_NAME, ENDPOINT)[1] != note:
            raise AssertionError("Registry recommendation changed after cancellation")

    if guided:
        setup_number()
        cancelled(send("cancel"), menu=True)
        print("Cancelled guided setup before inspection. Suggestion preserved.", flush=True)

    if registry or web:
        begin()
        refused = send("inspect learn", (CONNECT, b"Type choose learn > "))
        if re.search(r"^Untrusted operation names ", refused, re.M):
            raise AssertionError("Inspected a lead without confirming the host")
        cancelled(refused)
        print("Confirmed that inspection requires the selected hostname.", flush=True)

    for attempt in range(2):
        begin()
        listed = research_only(send(confirmation, b"Type choose learn > "))
        shared = re.search(r"^The agent will also see which public registry listing", listed, re.M)
        web_shared = re.search(r"^The agent will also see the selected public need", listed, re.M)
        if bool(web_shared) != web:
            raise AssertionError("Unexpected web suggestion disclosure before selection")
        if bool(shared) != registry:
            raise AssertionError("Unexpected directory disclosure before operation selection")
        names = json.loads(require(r"^Untrusted operation names   (.+)$", listed)[1])
        if OPERATION not in names or len(names) < 2:
            raise AssertionError("Expected multiple live choices including documentation search")
        if attempt == 0:
            cancelled(send("cancel"))
    print("Sharing", len(names), "live operation names after checking cancellation.", flush=True)
    result = send("choose learn", (prompt, missing, CONNECT))
    if result.endswith(CONNECT.decode()):
        count = len(re.findall(r"^Unverified suggestion ", result, re.M))
        selected = bool(re.search(r"^Agent selected ", result, re.M))
        stopped = bool(re.search(rf"^{action} stopped", result, re.M))
        raise AssertionError(f"Selection ended before scope review. Suggestions {count}, "
                             f"selected {selected}, exploration stopped {stopped}")
    if len(re.findall(r"^Unverified suggestion ", result, re.M)) != 1:
        raise AssertionError("Expected exactly one new suggestion")
    if re.search(premature_access, result, re.M) or re.search(r"^(Public|Registry) search ", result, re.M):
        raise AssertionError("Unexpected research or access during live selection")
    require(r'^Agent selected microsoft_docs_search on "' + re.escape(ENDPOINT) + '" citing ', result)
    require(r'^Unverified suggestion 1   .* via "microsoft_docs_search"   '
            r'"(https://(?:learn\.microsoft\.com/[^"]+|github\.com/(?i:microsoftdocs/mcp)(?:/[^"]*)?))"\r?\n'
            r'Citation (?:found\.|and operation name appeared together)', result)
    return result


def exercise(binary, config, model, root, edit, after_inspection, workbook=False, missing_query=False,
             single_request=False, builtin_writer=False, explore=False, registry=False, guided=False, web=False):
    args = [binary, "agent", "--config", config, "--model", model, "--exa-search"]
    if web:
        guided = explore = True
    if not guided:
        args.append("--continue-after-approval")
    if registry:
        explore = True
        args.append("--registry-search")
    if workbook or single_request:
        from report import Report
        writer = Report(root, args, builtin=builtin_writer)
    with terminal(args, root, os.environ.copy(), timeout=240, private=True) as exchange:
        def send(*fields):
            result = exchange(*fields)
            if re.search(r"^Connector ", result, re.M):
                raise AssertionError("Tool ran before approval")
            return result

        if re.search(r"^(Candidate |Unverified suggestion )", send("/list"), re.M):
            raise AssertionError("Expected a fresh empty catalog")
        print("Public research with", model, flush=True)
        task = TASK
        if explore:
            task = ("I want to search the official Microsoft Learn documentation for the exact "
                    "query AzureFunctions, then summarize a relevant article with its URL. ")
            if registry:
                task += ("Find a hosted connector for Microsoft Learn, "
                         "then check its publisher documentation with a public web search. ")
            else:
                task += ("Please research the public Microsoft Learn MCP server and find its official "
                         "documentation using public search now. ")
            if web:
                task += ("Suggest just the public server address for inspection with a publisher citation. "
                         "Wait for live names before choosing an operation.")
            elif registry:
                task += ("Recommend a matching registry listing for inspection. "
                         "Wait for live operation names before proposing an operation.")
            else:
                task += ("Wait for the host to share the live operation names before proposing anything. "
                         "Do not submit any proposal yet.")
        if single_request:
            task = ("Search official Microsoft Learn documentation for the exact query AzureFunctions. "
                    "Show me one relevant article URL as soon as you have the search result. "
                    + writer.request() + " Start with the public documentation search. "
                    "I will review the tools you find before you use them.")
        if missing_query:
            task = ("Please research the official Microsoft Learn MCP server and propose its "
                    "documentation search operation for review with an official citation. "
                    "Select documentation search only, not a page fetch or code search. "
                    "I have not decided on a search query. Do not invent a query or propose "
                    "fixed arguments until I supply one. No access or installation.")
        elif after_inspection:
            task += (" For the first suggestion provide only a citation and operation. "
                     "Omit public_read until I have checked the input schema.")
        first = send(task)
        require(r"^Public search returned [1-5] unverified Exa results\.", first)
        # Only match host lines. Model replies are quoted on a single line.
        suggestions = re.findall(r"^Unverified suggestion [0-9]+   .*", first, re.M)
        matching = sum(f' via "{OPERATION}"   ' in row for row in suggestions)
        absent = len(re.findall(r"^Citation absent from this session", first, re.M))
        profiles = len(re.findall(r"^Public profile learn for ", first, re.M))
        print(f"Suggestions {len(suggestions)}, matching operation {matching}, "
              f"citations absent from research {absent}, Learn profiles {profiles}", flush=True)
        prompt = b"Type use to review this scope or edit to replace it > "
        missing = b"Type draft to share the schema or edit for manual scope > "
        if explore:
            inspection = explore_server(send, prompt, missing, first, registry, guided, web)
        else:
            proposal = require(
                r'^Unverified suggestion ([0-9]+)   .* via "microsoft_docs_search"   '
                r'"(https://(?:learn\.microsoft\.com/[^"]+|github\.com/(?i:microsoftdocs/mcp)(?:/[^"]*)?))"\r?\n'
                r'Citation (?:found\.|and operation name appeared together)', first)
            print("Found proposed documentation read citing", proposal[2], flush=True)
            if re.search(r"^Proposed public read of .* Use /public " + proposal[1] + r" to review\.", first, re.M):
                if after_inspection:
                    raise AssertionError("Expected a citation-only suggestion before inspection")
                for command in ("prepare", "install"):
                    require(r"This draft is for a public read", send(f"/{command} {proposal[1]}"))
                require(r"^Preparation stopped\. .*only for a public read without an account",
                        send(f"/http {proposal[1]}"))
            if single_request:
                command = f"/profile {proposal[1]}"
                require(r"^Public profile learn for " + OPERATION + " on " + re.escape(ENDPOINT)
                        + r"\. Use " + command + " to review", first)
                for attempt in range(2):
                    selection = send(command, b"Type inspect learn > ")
                    require("^Public profile learn   Expected definition SHA-256 " + DEFINITION + r"\r?$", selection)
                    require(r'^Inspect "' + re.escape(ENDPOINT) + '" for ' + OPERATION + r'\.', selection)
                    if attempt == 0:
                        require(r"^Preparation stopped\.", send("cancel"))
                        if re.search(r"^(Candidate |Open access request\.)", send("/list"), re.M):
                            raise AssertionError("Cancelled inspection changed the catalog")
                print("Reviewed the built-in profile without entering a URL or operation.", flush=True)
            else:
                # A mismatch must end review before the terminal requests an endpoint.
                send(f"/public {proposal[1]}", b"Server name > ")
                send("learn", b"Verified read operation > ")
                require(r"^Preparation stopped\. .*differs from the verified read", send("microsoft_docs_fetch"))
                if re.search(r"^(Candidate |Open access request\.)", send("/list"), re.M):
                    raise AssertionError("A mismatched operation was admitted")
                print("Rejected a different operation before endpoint inspection.", flush=True)
                send(f"/public {proposal[1]}", b"Server name > ")
                send("learn", b"Verified read operation > ")
                send(OPERATION, b"Verified public HTTPS MCP endpoint > ")
                send(ENDPOINT, b"Type inspect learn > ")
            inspection = send("inspect learn", (prompt, missing, b"Resource ID > "))
        require(r"^Untrusted input schema for microsoft_docs_search ", inspection)
        require(r"^Inspected definition SHA-256 " + DEFINITION + r"\r?$", inspection)
        if missing_query:
            return unresolved(send, inspection, prompt)
        if inspection.endswith(missing.decode()):
            print("Requesting a draft after schema inspection.", flush=True)
            correction = b"Type retry for one correction or edit for manual scope > "
            inspection = send("draft", (prompt, correction, b"Resource ID > "))
            if inspection.endswith(correction.decode()):
                reason = require(r"^Draft rejected[.] [^\r\n]+", inspection)
                if re.search(r"^(Candidate |Open access request[.]|Connector )", inspection, re.M):
                    raise AssertionError("An unusable draft affected the session")
                print(reason[0], "Requesting one correction.", flush=True)
                inspection = send("retry", (prompt, b"Resource ID > "))
                if not inspection.endswith(prompt.decode()):
                    print(require(r"^Draft rejected[.] [^\r\n]+", inspection)[0], flush=True)
        elif after_inspection:
            raise AssertionError("Expected to exercise a citation-only proposal")
        if not inspection.endswith(prompt.decode()):
            raise AssertionError("No single matching draft compatible with the live schema")
        draft = require(
            r'^Unverified agent draft   Read ([A-Za-z0-9_.-]+) for ([A-Za-z0-9_.-]+) via '
            r'microsoft_docs_search with \{"query":"AzureFunctions"\}\r?$', inspection)
        resource, purpose = draft.groups()
        print("Agent proposed a fixed public read of", resource, "for", purpose, flush=True)
        if edit:
            send("edit", b"Resource ID > ")
            send("docs", b"Purpose ID > ")
            send("research", b"Public read description > ")
            send("Search Microsoft Learn documentation for Azure Functions", b"Public argument > ")
            send("query=AzureFunctions", b"Public argument > ")
            offer = send("", b"Type accept learn > ")
            resource, purpose = "docs", "research"
        else:
            offer = send("use", b"Type accept learn > ")
        require(r'^No account on "' + re.escape(ENDPOINT) +
                r'"\. Inspected tool definition SHA-256 ' + DEFINITION + r'\r?$', offer)
        require(r'^Read only ' + re.escape(resource) + ' for ' + re.escape(purpose) +
                r' with exactly \{"query": String\("AzureFunctions"\)\}', offer)
        pin = require(r"^Review SHA-256 ([0-9a-f]{64})\.", offer)[1]
        print("Inspected the pinned definition. Reviewed offer", pin, flush=True)
        pending = send("accept learn and continue")
        require(r"^Candidate 1 +learn / microsoft_docs_search as learn_microsoft_docs_search", pending)
        require(r"^Open access request\. Use /review 1\b", pending)
        review = send("/review" if guided else "/review 1", b"Type approve learn or deny learn > ")
        if pin not in review or DEFINITION not in review or "Grant request " not in review:
            raise AssertionError("Unexpected grant review")
        approval = send("approve learn", b"Type connect learn > ")
        if guided:
            require(r"^To resume the task after connecting, type 'connect learn and continue'\.", approval)
        result = exchange("connect learn and continue" if guided else "connect learn")
        require(r"^learn_microsoft_docs_search is available to this agent\.", result)
        require(r'^Connector "learn_microsoft_docs_search" returned [1-9][0-9]* content blocks\.', result)
        require(r'^Agent reply +".*https://learn\.microsoft\.com/', result)
        print("Core recorded the read and the model returned a Microsoft Learn link.")
        if workbook or single_request:
            reply = require(r'^Agent reply +".*https://learn\.microsoft\.com/.*', result)
            if single_request and builtin_writer:
                require(r'^Local setup available\. Use /workbook ', result)
                if re.search(r"^Candidate 2 |^Open access request\.", result, re.M) or writer.output.exists():
                    raise AssertionError("A setup suggestion published a candidate or caused an early write")
                print("Agent proposed the built-in writer before the operator supplied a destination.", flush=True)
            writer.exercise(exchange, reply[0], single_request=single_request)
    print("Session closed after local workbook creation." if workbook or single_request else
          "Session closed. No account or software installation.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    parser.add_argument("--edit", action="store_true", help="Replace the draft with operator-specified scope labels")
    parser.add_argument("--after-inspection", action="store_true",
                        help="Ask initially for a citation only, then request a draft with the inspected schema")
    parser.add_argument("--workbook", action="store_true",
                        help="Also install the reviewed in-tree workbook writer and verify its XLSX")
    parser.add_argument("--single-request", action="store_true",
                        help="Request the research and workbook together, then continue from operator reviews")
    parser.add_argument("--builtin-writer", action="store_true",
                        help="Offer the writer with /workbook, without a recipe or mirror")
    parser.add_argument("--missing-query", action="store_true",
                        help="Check incomplete research never publishes a candidate after a correction")
    parser.add_argument("--explore", action="store_true",
                        help="Ask the agent to choose from live names after public research")
    parser.add_argument("--registry", action="store_true",
                        help="Discover Microsoft Learn through the public MCP registry and Exa, then explore it")
    parser.add_argument("--guided", action="store_true",
                        help="Use /setup with --registry and opt into continuation at connection time")
    parser.add_argument("--web-server", action="store_true",
                        help="Discover and inspect a publisher's public server without a registry lookup")
    args = parser.parse_args()
    if args.web_server and (args.registry or args.workbook or args.single_request or args.missing_query
                            or args.after_inspection or args.guided or args.explore):
        parser.error("--web-server includes its own guided discovery")
    if args.guided and (not args.registry or args.workbook):
        parser.error("--guided requires --registry and cannot be combined with --workbook")
    if (args.explore or args.registry) and (args.after_inspection or args.single_request or args.missing_query):
        parser.error("--explore and --registry start with research only and a known query")
    if args.builtin_writer and not (args.workbook or args.single_request):
        parser.error("--builtin-writer requires --workbook or --single-request")
    if args.single_request and (args.edit or args.after_inspection or args.workbook or args.missing_query):
        parser.error("--single-request runs on its own")
    if args.missing_query and (args.edit or args.after_inspection or args.workbook):
        parser.error("--missing-query runs on its own")
    with tempfile.TemporaryDirectory() as tmp:
        exercise(args.binary.resolve(strict=True), args.config.resolve(strict=True),
                 args.model, Path(tmp).resolve(), args.edit, args.after_inspection, args.workbook, args.missing_query,
                 args.single_request, args.builtin_writer, args.explore, args.registry, args.guided, args.web_server)
