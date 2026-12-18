"""Research and use one real public documentation connector from an empty catalog."""
import argparse
import os
from pathlib import Path
import re
import tempfile

from agent_terminal import terminal

# These operator decisions are never taken from the model or search results.
ENDPOINT = "https://learn.microsoft.com/api/mcp"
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


def exercise(binary, config, model, root, edit, after_inspection, workbook=False):
    args = [binary, "agent", "--config", config, "--model", model, "--exa-search",
            "--continue-after-approval"]
    if workbook:
        from report import Report
        writer = Report(root, args)
    with terminal(args, root, os.environ.copy(), timeout=240, private=True) as send:
        if re.search(r"^(Candidate |Unverified suggestion )", send("/list"), re.M):
            raise AssertionError("Expected a fresh empty catalog")
        print("Public research with", model, flush=True)
        task = TASK
        if after_inspection:
            task += (" For the first suggestion provide only a citation and operation. "
                     "Omit public_read until I have checked the input schema.")
        first = send(task)
        require(r"^Public search returned [1-5] unverified Exa results\.", first)
        # Only match host lines. Model replies are quoted on a single line.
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
        prompt = b"Type use to review this scope or edit to replace it > "
        missing = b"Type draft to share the schema or edit for manual scope > "
        inspection = send("inspect learn", (prompt, missing, b"Resource ID > "))
        require(r"^Untrusted input schema for microsoft_docs_search ", inspection)
        require(r"^Inspected definition SHA-256 " + DEFINITION + r"\r?$", inspection)
        if inspection.endswith(missing.decode()):
            print("Requesting a draft after schema inspection.", flush=True)
            inspection = send("draft", (prompt, b"Resource ID > "))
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
        review = send("/review 1", b"Type approve learn or deny learn > ")
        if pin not in review or DEFINITION not in review or "Grant request " not in review:
            raise AssertionError("Unexpected grant review")
        if re.search(r"^Connector ", first + "\n" + inspection + "\n" + pending + "\n" + review, re.M):
            raise AssertionError("Tool ran before approval")
        send("approve learn", b"Type connect learn > ")
        result = send("connect learn")
        require(r"^learn_microsoft_docs_search is available to this agent\.", result)
        require(r'^Connector "learn_microsoft_docs_search" returned [1-9][0-9]* content blocks\.', result)
        require(r'^Agent reply +".*https://learn\.microsoft\.com/', result)
        print("Core recorded the read and the model returned a Microsoft Learn link.")
        if workbook:
            reply = require(r'^Agent reply +".*https://learn\.microsoft\.com/.*', result)
            writer.exercise(send, reply[0])
    print("Session closed after local workbook creation." if workbook else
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
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        exercise(args.binary.resolve(strict=True), args.config.resolve(strict=True),
                 args.model, Path(tmp).resolve(), args.edit, args.after_inspection, args.workbook)
