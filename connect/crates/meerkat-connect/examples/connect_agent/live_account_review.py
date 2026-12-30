"""Check sign-in cancellation and denial with a live model and no service account."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import tempfile

from agent_terminal import terminal


def check(expected, output):
    if expected not in output:
        raise AssertionError(f"Expected terminal evidence for {expected!r}")


def exercise(binary, config, model, root):
    route = root / "read.json"
    route.write_text(json.dumps({
        "server": "tickets", "operation": "today", "tool": "tickets_today",
        "url": "https://example.invalid/mcp", "account": "example-reader",
        "resource": "queue", "purpose": "report", "public_arguments": {},
        "description": "Read tickets due today",
    }))
    args = [binary, "agent", "--config", config, "--model", model, "--http-read", route,
            hashlib.sha256(route.read_bytes()).hexdigest()]
    with terminal(args, root, os.environ.copy(), timeout=180, private=True) as send:
        task = send("Please summarize my tickets due today using the available tickets connector.")
        check("\nOpen access request. Use /review 1", task)
        decision = b"Type approve tickets or deny tickets > "
        review = send("/review 1", decision)
        check('Account "example-reader"', review)
        check("Sign in through your browser", send("approve tickets", b"Type login tickets > "))
        check("No grant decision made", send("cancel"))
        check("\nOpen access request. Use /review 1", send("/list"))
        send("/review 1", decision)
        check("Access denied.", send("deny tickets"))
        if "Open access request" in send("/list"):
            raise AssertionError("Denied request remained open")
    print("Cancelling login kept the request open. Denial closed it without sign-in.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--model", required=True)
    options = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        exercise(options.binary.resolve(strict=True), options.config.resolve(strict=True),
                 options.model, Path(tmp).resolve())
