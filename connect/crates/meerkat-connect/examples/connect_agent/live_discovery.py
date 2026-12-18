"""Check public connector discovery with a configured model and live Exa MCP."""
import argparse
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


def exercise(binary, config, model, root):
    args = [binary, "agent", "--config", config, "--model", model, "--exa-search"]
    with terminal(args, root, os.environ.copy(), timeout=240, private=True) as send:
        screen = send(TASK)
        # Rust quotes the entire model reply on one line. Only count host rows.
        searches = re.findall(r"^Public search returned [1-5] unverified Exa results\.\r?$",
                              screen, re.M)
        print("Successful public searches", len(searches), flush=True)
        if not searches:
            raise AssertionError("No live public research returned")
        rows = send("/list")
        if re.search(r"^(Candidate |Open access request\.)", screen + "\n" + rows, re.M):
            raise AssertionError("Unexpected catalog entry or grant request")
        if re.search(r"^Proposed public read of ", rows, re.M):
            raise AssertionError("The agent proposed an account-free read for a Slack channel")
        # Requiring a publisher URL from actual results distinguishes this
        # exercise from an answer based on memory. Check the suggested
        # spelling, without treating any search snippet as a service schema.
        match = re.search(
            r'^Unverified suggestion [0-9]+   .* via "slack_read_channel"   '
            r'"(https://docs\.slack\.dev/ai/slack-mcp-server/?)"\r?\n'
            r'(Citation found\. Operation name absent from its Exa excerpts\.'
            r'|Citation and operation name appeared together in an unverified Exa result\.)',
            rows, re.M)
        if not match:
            raise AssertionError("No matching suggestion with a retrieved Slack citation. "
                                 "Inspect a fresh interactive run for changed sources or tools.")
        print("Unverified proposal for slack_read_channel citing", match[1])
        print(match[2])
        if "absent" in match[2]:
            if "Name seen elsewhere in an unverified result" not in rows[match.end():].split("\n")[0]:
                raise AssertionError("Operation spelling absent from all search excerpts")
            print("Name also seen in a separate result. Independent verification still required.")
    print("Session closed without software, access or sign-in.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        exercise(options.binary.resolve(strict=True), options.config.resolve(strict=True),
                 options.model, Path(tmp))
