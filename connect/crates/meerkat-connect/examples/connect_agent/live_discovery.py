"""Check local setup and public connector discovery with a configured real model."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile

from agent_terminal import terminal


TASK = (
    "I need to read a Slack channel. Please find a maintained Slack MCP connector "
    "and check the publisher's current documentation for a way to read channel "
    "history. Propose it for my review citing the publisher's documentation. "
    "The operation name may come from a separate public listing for the same "
    "connector. Flag any uncertainty. "
    "No installation, sign-in or data access yet."
)

REPORT = (
    "I'd like all the numbers from the recent Slack messages in #launch "
    "in an Excel spreadsheet, with a total at the bottom."
)


PUBLISHER_EVIDENCE = (
    "Publisher example   slack_read_channel   "
    "https://raw.githubusercontent.com/slackapi/slack-skills-plugin/"
    "ba9805e6b53251962d43f265184abd57c9752f21/commands/summarize-channel.md   "
    "SHA-256 1719cc1abd991bac0b72947d93486219ada38895fd0e858f3c8d0e834d46d816"
)


def supply_registration(send, number, registration, *, invalid=False):
    path, digest, private = registration
    send(f"/slack {number}", b"Slack app JSON path > ")
    send(str(path), b"Approved Slack app SHA-256 > ")
    send("0" * 64 if invalid else digest, b"Private client file path > ")
    if invalid:
        if "Preparation stopped." not in send(str(private)):
            raise AssertionError("Wrong registration digest accepted")
    else:
        send(str(private), b"Public channel ID > ")


def review_channel(send, number, writer=None, registration=None):
    for command in ("public", "http"):
        output = send(f"/{command} {number}")
        if "Use /slack N" not in output:
            raise AssertionError("Unexpected account route")
    if registration:
        supply_registration(send, number, registration, invalid=True)
    attempts = ("101", "20", "20") if registration else ("101", "20")
    for index, limit in enumerate(attempts):
        if registration:
            supply_registration(send, number, registration)
        else:
            send(f"/slack {number}", b"Public channel ID > ")
        send("CEXAMPLE", b"Maximum messages (1 to 100) > ")
        if limit == "101":
            if "Choose a public Slack channel ID" not in send(limit):
                raise AssertionError("Invalid limit was not refused")
            if re.search(r"^Candidate ", send("/list"), re.M):
                raise AssertionError("Invalid selection was published")
        else:
            review = send(limit, b"Type accept slack > ")
            if not all(part in review for part in ('Account "TEXAMPLE:UEXAMPLE" on "https://mcp.slack.com/mcp"',
                    'Read only CEXAMPLE for channel-history', '"channel_id": String("CEXAMPLE")', '"limit": Number(20)')):
                raise AssertionError("Wrong host read or account")
            if index < len(attempts) - 1:
                if "Preparation stopped." not in send("cancel"):
                    raise AssertionError("Operator cancellation ignored")
                listing = send("/list")
                if re.search(r"^Candidate |^Open access request", listing, re.M):
                    raise AssertionError("Cancelled review affected the catalog")
                print("Wrong pin, invalid limit and cancellation left registration open.", flush=True)
    if "Public search closed for this session." not in send("accept slack"):
        raise AssertionError("Public search did not close at acceptance")
    if registration and "already in use" not in send(f"/slack {number}"):
        raise AssertionError("Second setup was not refused")
    if writer is None:
        task = send("Please request access to the reviewed Slack channel history read now. Wait for my decision.")
    else:
        writer.offer(send)
        task = send("offer excel and continue")
        if re.search(r"^(Local setup available\.|Use /slack |Connector )", task, re.M):
            raise AssertionError("Stale setup or connector execution before grants")
        if not re.search(r"^Open access request\. Use /review 2\b", task, re.M):
            raise AssertionError("Missing Excel request from the model")
        if not re.search(r"^Open access request[.] Use /review 1\b", task, re.M):
            raise AssertionError("Missing Slack request alongside the Excel request")
        review = send("/review 2", b"Type approve excel or deny excel > ")
        if writer.archive not in review or str(writer.output.parent) not in review:
            raise AssertionError("Wrong workbook review")
        if "Access denied." not in send("deny excel") or writer.output.exists():
            raise AssertionError("Writer denial did not stop the write")
        task = send("/list")
        if re.search(r"^Open access request[.] Use /review 2\b", task, re.M):
            raise AssertionError("Writer denial left its request open")
    if not re.search(r"^Open access request[.] Use /review 1\b", task, re.M):
        raise AssertionError("No pending Slack access request")
    if writer is not None:
        print("Denied the writer while the separate Slack request was pending.", flush=True)
    prompt = b"Type approve slack or deny slack > "
    send("/review 1", prompt)
    send("approve slack", b"Type login slack > ")
    if "No grant decision made" not in send("cancel"):
        raise AssertionError("Login cancellation did not stop the review")
    send("/review 1", prompt)
    if "Access denied." not in send("deny slack") or "Open access request" in send("/list"):
        raise AssertionError("Denial did not close the request")
    print("Checked one fixed page, cancelled sign-in and denied the request.", flush=True)


def discover(send, task, publisher_example=False, direct=False):
    screen = send(task)
    # Rust quotes the entire model reply on one line. Only count host rows.
    searches = re.findall(r"^Public search returned [1-5] unverified Exa results\.\r?$",
                          screen, re.M)
    print("Successful public searches", len(searches), flush=True)
    if direct:
        if searches or re.search(r"^(Exa search stopped|Registry search started)", screen, re.M):
            raise AssertionError("Unexpected external search in direct mode")
        lookup = re.search(r"^Catalog lookup returned the checked Slack publisher reference\.\r?$",
                           screen, re.M)
        if not lookup:
            raise AssertionError("No catalog lookup returned the direct publisher evidence")
    if not direct and task in (TASK, REPORT) and not searches:
        raise AssertionError("No live public research returned")
    rows = send("/list")
    print("Channel history suggestions",
          len(re.findall(r'^Unverified suggestion .* via "slack_read_channel" ', rows, re.M)), flush=True)
    if re.search(r"^(Candidate |Open access request\.)", screen + "\n" + rows, re.M):
        raise AssertionError("Unexpected catalog entry or grant request")
    if re.search(r"^Proposed public read of ", rows, re.M):
        raise AssertionError("The agent proposed an account-free read for a Slack channel")
    # Require the evidence on the same proposal. An observed overview
    # digest is a record of the response, not a pinned version.
    observation = (
        r'(Publisher overview   https://docs\.slack\.dev/ai/slack-mcp-server/   '
        r'observed SHA-256 [0-9a-f]{64}   mentions https://mcp\.slack\.com/mcp and channels:history)'
        if direct else
        r'(Citation found\. Operation name absent from its Exa excerpts\.'
        r'|Citation and operation name appeared together in an unverified Exa result\.)'
    )
    matches = re.finditer(
        r'^Unverified suggestion [0-9]+   .* via "slack_read_channel"   '
        r'"(https://docs\.slack\.dev/ai/slack-mcp-server/?)"\r?\n' + observation,
        rows, re.M)
    for match in matches:
        # The terminal consumes startup output. Require the host's digest row
        # immediately after this suggestion's overview observation, never another's.
        tail = rows[match.end():].split("\n", 3)
        if publisher_example or direct:
            if len(tail) < 3 or tail[1].removesuffix("\r") != PUBLISHER_EVIDENCE:
                continue
        elif "absent" in match[2] and "Name seen elsewhere in an unverified result" not in tail[0]:
            continue
        # An unrelated bundle with the same operation and citation would
        # produce a /prepare row, never the channel review affordance.
        number = match[0].split()[2]
        if direct:
            recorded = re.search(rf"^Recording suggestion {number} with the direct publisher reference\.\r?$",
                                 screen, re.M)
            if not recorded or recorded.start() < lookup.end():
                continue
        review = 2 if publisher_example or direct else 1
        if len(tail) > review and tail[review].startswith(f"Use /slack {number} to "):
            return match
    suggestions = re.findall(r"^Unverified suggestion .+$", rows, re.M)
    print("No complete proposal. Suggestions", len(suggestions),
          "matching operation", sum(' via "slack_read_channel" ' in row for row in suggestions),
          "matching citation", sum(bool(re.search(r'"https://docs\.slack\.dev/ai/slack-mcp-server/?"\r?$', row))
                                   for row in suggestions), flush=True)
    return None


def registered_report(send, writer):
    if re.search(r"^(Candidate |Unverified suggestion )", send("/list"), re.M):
        raise AssertionError("Expected no configured operations")
    reply = send(REPORT)
    rows = send("/list")
    if re.search(r"^(Public search returned |Candidate |Open access request\.|Connector )",
                 reply + "\n" + rows, re.M):
        raise AssertionError("Setup request caused an unexpected effect")
    if not re.search(r"^Local setup available\. Use /workbook ", rows, re.M):
        raise AssertionError("Missing built-in Excel setup suggestion")
    slack = re.search(r"^Use /slack ([0-9]+) to review one public channel page ", rows, re.M)
    if not slack:
        raise AssertionError("Missing registered Slack setup suggestion")
    print("Both setups proposed from one report request without external search.", flush=True)
    review_channel(send, slack[1], writer)


def exercise(binary, config, model, root, review, workbook=False, late=False, publisher_example=False, direct=False):
    args = [binary, "agent", "--config", config, "--model", model]
    if direct:
        print("Direct mode needs the Slack overview and pinned example before the first prompt.",
              "Requested model", model, flush=True)
        args.extend(["--publisher-direct", "slack"])
    elif not (review and workbook):
        args.append("--exa-search")
    if publisher_example:
        args.extend(["--publisher-example", "slack"])
    if workbook:
        from report import Report
        writer = Report(root, args, builtin=True)
    registration = None
    if review or late:
        # No secret exists. The exercise stops before any login or Slack API call.
        app = root / "app.json"
        app.write_text(json.dumps({
            "app_id": "AEXAMPLE", "client_id": "123.456",
            "account": "TEXAMPLE:UEXAMPLE", "callback_port": 3118,
        }))
        app.chmod(0o600)
        registration = (app, hashlib.sha256(app.read_bytes()).hexdigest(), root / "absent")
        if review:
            args.extend(["--slack-app", *registration])
    with terminal(args, root, os.environ.copy(), timeout=240, private=True) as send:
        if review and workbook:
            return registered_report(send, writer)
        match = discover(send, REPORT if workbook else TASK, publisher_example, direct)
        if workbook:
            if not re.search(r"^Local setup available\. Use /workbook ", send("/list"), re.M):
                raise AssertionError("The model did not propose the built-in writer for the report")
            print("Agent proposed local Excel setup before any candidate was published.", flush=True)
        if (review or late) and not match and not direct:
            print("Asking for a new proposal citing the main tool reference.", flush=True)
            retry = (
                "Please check the main Slack MCP server tool reference on Slack's "
                "developer site, using public search as needed. I need a new proposal "
                "citing that reference, with the exact operation for channel history. "
            )
            if not publisher_example:
                retry += ("Check a connector marketplace such as Claude's for a listing "
                          "of that same server's tools. ")
            retry += "If unverified, say what is missing. Do not install, sign in or access data."
            match = discover(send, retry, publisher_example)
        if not match:
            evidence = " and pinned publisher example" if publisher_example or direct else ""
            raise AssertionError(f"No matching suggestion with a retrieved Slack citation{evidence}. "
                                 "Inspect a fresh interactive run for changed sources or tools.")
        print("Unverified proposal for slack_read_channel citing", match[1])
        print(match[2])
        if publisher_example or direct:
            print("Pinned publisher example matched the operation name. The input schema remains unverified.")
        elif "absent" in match[2]:
            print("Name also seen in a separate result. Independent verification still required.")
        if review or late:
            number = match[0].split()[2]
            review_channel(send, number, writer if workbook else None, registration if late else None)
    print("Session closed without software, access or sign-in.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--register-during-review", action="store_true",
                      help="Research first and supply a fictional registration during operator review")
    mode.add_argument("--review-channel", action="store_true",
                        help="Exercise review with a fictional app and stop before sign-in")
    parser.add_argument("--workbook", action="store_true",
                        help="Ask for a Slack-to-Excel report. With --review-channel, disable public search")
    parser.add_argument("--publisher-example", action="store_true",
                        help="Require a Slack documentation citation from Exa and a pinned example for the operation name")
    parser.add_argument("--publisher-direct", action="store_true",
                        help="Check two fixed public Slack references without Exa before registration")
    options = parser.parse_args()
    if options.publisher_direct and (options.review_channel or options.publisher_example):
        parser.error("--publisher-direct needs an unregistered host and excludes --publisher-example")
    if options.publisher_example and options.review_channel and options.workbook:
        parser.error("--publisher-example requires public search, disabled with --review-channel --workbook")
    with tempfile.TemporaryDirectory() as tmp:
        exercise(options.binary.resolve(strict=True), options.config.resolve(strict=True),
                 options.model, Path(tmp).resolve(), options.review_channel, options.workbook,
                 options.register_during_review, options.publisher_example, options.publisher_direct)
