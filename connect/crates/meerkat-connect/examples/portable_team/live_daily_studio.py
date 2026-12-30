"""Schedule a real two-member studio, then reject the save or test interrupted review."""
import argparse
from contextlib import closing
from datetime import datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
import re
import sqlite3
import time
import tomllib

from live_public_read import host, require
from live_workflow import read_workflow, reply, reviewed_output


def wait_for_run(send, schedule, flow, due):
    deadline = time.monotonic() + 1350
    while time.monotonic() < deadline:
        listing = send("/schedules", "operator > ")
        if f'Schedule {schedule} "{flow}"   {due:%H:%M} "UTC"' not in listing:
            raise RuntimeError("Could not verify the scheduled workflow")
        if datetime.now(timezone.utc) < due and ("Checking delivery" in listing or "Latest occurrence" in listing):
            raise RuntimeError("Unexpected early occurrence")
        if "DeliveryFailed" in listing:
            raise RuntimeError("Delivery failed. Inspect the private workflow before retrying")
        completed = re.search(r"^Run (\S+) completed for (.+)\. Use /status ", listing, re.M)
        if completed:
            if completed.group(2) != f"{due:%Y-%m-%d %H:%M:%S} UTC":
                raise RuntimeError("Run belonged to a different minute")
            return completed.group(1)
        time.sleep(3)
    raise TimeoutError("No completed daily run")


def usage(database):
    # Observe all strands while the host is stopped, including input and cached tokens.
    with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
        return [(session, strand, json.loads(head)["usage"]) for session, strand, head in db.execute(
            "SELECT session_id, strand, head_json FROM session_heads ORDER BY session_id, strand")]


def original_build(database, team, due, request):
    sessions, calls = read_workflow(database, team)
    if calls:
        raise ValueError("Unexpected member tool calls")
    for messages in sessions.values():
        turn, = (message for message in messages if message["role"] == "user")
        if datetime.fromisoformat(turn["created_at"]) < due:
            raise ValueError("A member received work before the scheduled minute")
    suffix = "\nPlease review build.publish on {resource} for {purpose} ({member}).".format(**request)
    source, = (key for key, messages in sessions.items() if reply(messages[-1]).removesuffix("\n").endswith(suffix))
    if source != request["member"]:
        raise ValueError("Build proposal came from the wrong member")
    original = reply(sessions.pop(source)[-1])
    messages, = sessions.values()
    return original.removesuffix("\n").removesuffix(suffix).encode(), reviewed_output(messages, original)


def publication(prompt):
    require(r"^Original workflow proposal\.", prompt)
    start = prompt.index("{\n")
    review, end = json.JSONDecoder().raw_decode(prompt, start)
    challenge = hashlib.sha256(prompt[start:end].encode()).hexdigest()
    require(r"^Type publish " + challenge + r" to deliver, or press Enter to reject > \Z", prompt[end:])
    return review, "publish " + challenge


def exercise(args):
    document = args.team.read_bytes()
    if hashlib.sha256(document).hexdigest() != args.digest:
        raise ValueError("Check the reviewed team digest")
    team = json.loads(document)
    requirements = team["requirements"]
    request, = requirements["may_request"]
    if (requirements["needs"] or request["operation"] != "build.publish"
            or request["effect"] != "write" or request["review"] != "operator"):
        raise ValueError("Expected a private studio with no startup reads")
    definition = tomllib.loads(team["definition_toml"])
    project = requirements["project"]
    flow, = definition["flows"]
    rows = team["roster"]
    producer, = (row for row in rows if row["identity"] == request["member"])
    tester, = (row for row in rows if row["identity"] != request["member"])
    steps = definition["flows"][flow]["steps"]
    build, = (name for name, step in steps.items() if step["role"] == producer["profile"])
    test, = (name for name, step in steps.items() if step["role"] == tester["profile"])
    if len(steps) != 2 or steps[test]["depends_on"] != [build]:
        raise ValueError("Expected a single producer-to-tester workflow")
    for row in rows:
        profile = definition["profiles"][row["profile"]]
        print("Configured", row["identity"], profile["provider"], profile["model"], flush=True)

    root = args.new_directory.resolve()
    root.mkdir(mode=0o700)
    path = root / "team.json"
    path.write_bytes(document)
    state = root / args.digest
    command = [args.binary.resolve(strict=True), "open", path, "--state-dir", state,
               "--meerkat-config", args.config.resolve(strict=True), "--review-local", project, args.digest]

    def open_team(send):
        require("Type open " + re.escape(project), send())
        require("Team ready", send("open " + project, "operator > "))

    def handover(send, *, scheduled=True):
        report = send("/handover", "operator > ")
        for member in rows:
            require("^Member " + re.escape(member["identity"]) + "   Reviewed profile "
                    + re.escape(member["profile"]) + "$", report)
        if scheduled:
            require("^Schedule " + re.escape(schedule) + " ", report)
        else:
            require(r"^No daily workflows\.$", send("/schedules", "operator > "))
        binding = require("^Project " + re.escape(project)
                          + r"   Deployment ([0-9a-f]{64})$", report).group(1)
        return report, binding

    def remove_schedule(send):
        require("Type remove " + re.escape(schedule), send("/unschedule " + schedule))
        require("Removed", send("remove " + schedule, "operator > "))
        require(r"^No daily workflows\.$", send("/schedules", "operator > "))
        print("Verified empty calendar.", flush=True)

    with host(command, root) as send:
        open_team(send)
        due = (datetime.now(timezone.utc) + timedelta(seconds=90)).replace(second=0, microsecond=0)
        prompt = send(f"/daily {due:%H:%M} UTC {flow}")
        confirm = require(r"Type (daily [a-f0-9]{64}) to schedule", prompt).group(1)
        schedule = require(r"Schedule (\S+) saved", send(confirm, "operator > ")).group(1)
        print("Scheduled", schedule, flow, f"{due:%H:%M} UTC", flush=True)
        print("If cleanup is unconfirmed, inspect this schedule before reusing the state.", flush=True)
        try:
            before, binding = handover(send)
            require(f"^Next {due:%Y-%m-%d %H:%M:%S} UTC$", before)
            print("Verified both members and the next wake before the first delivery.", flush=True)
            run = wait_for_run(send, schedule, flow, due)
        except Exception:
            remove_schedule(send)
            raise
        print("Completed", run, flush=True)
    selection = f"1 {run} {build}"
    with host(command, root, kill_on_exit=args.interrupt_review) as send:
        open_team(send)
        try:
            listing, restarted = handover(send)
        finally:
            # The completed run should still be reviewable after removing future work.
            remove_schedule(send)
        if restarted != binding:
            raise ValueError("Deployment changed across restart")
        require("^Run " + re.escape(run) + " completed for ", listing)
        print("Verified the same deployment and completed scheduled run after restart.", flush=True)
        hint = f"Review the original build with /publish 1 {run} {build}"
        require("^" + re.escape(hint) + "$", listing)
        require("^" + re.escape(hint) + "$", send("/status " + run, "operator > "))
        review, interrupted = publication(send("/publish " + selection))
        if not args.interrupt_review:
            require(r"^Rejected\. No file delivered\.$", send("", "operator > "))

    releases = state / "releases"
    if any(releases.rglob("*.html")):
        raise ValueError("Unapproved proposal created a file")
    database, = state.rglob("runtime.sqlite")
    body, response = original_build(database, team, due, request)
    digest = hashlib.sha256(body).hexdigest()
    target = releases / request["resource"] / f"{digest}.html"
    context = review["workflow"]
    if (context["run_id"] != run or context["flow_id"] != flow or context["step"] != build
            or context["responses"] != [{"step": test, "member": tester["identity"], "output": response}]
            or review["team_sha256"] != args.digest or review["project"] != project
            or review["operation"] != "build.publish" or review["local_file"] != str(target)
            or review["destination_sha256"] is not None or review["additions_sha256"] or "turn" in review
            or review["request"] != {key: request[key] for key in ("member", "resource", "purpose")}
            or review["content_sha256"] != digest):
        raise ValueError("Review did not match the original build and tester response")
    if not args.interrupt_review:
        print("Verified scheduled handoff, restart, exact review, rejection and schedule removal.")
        return

    baseline = usage(database)
    print("Interrupted the pending review. Verified no delivery and the original Core handoff.", flush=True)

    def reopen(send):
        open_team(send)
        if handover(send, scheduled=False)[1] != binding:
            raise ValueError("Deployment changed after interruption")
        require("^" + re.escape(hint) + "$", send("/status " + run, "operator > "))

    def delivery(send, expected):
        result = send("/delivery " + selection, "operator > ")
        reports = [row for row in result.splitlines() if row.startswith(("Local build ", "Delivery unverified"))]
        if reports != [f"Local build {digest}   {expected}"]:
            raise ValueError(f"Expected one local build report showing {expected}")

    def saved_file():
        if (target.resolve() != target or list(releases.rglob("*.html")) != [target]
                or target.read_bytes() != body):
            raise ValueError("Expected exactly one copy of the original build")
        info = target.stat()
        if info.st_mode & 0o077 or info.st_nlink != 1:
            raise ValueError("Expected a private build with one link")
        return info.st_dev, info.st_ino, info.st_mtime_ns

    challenges = {interrupted}
    review_ids = {review.pop("review_id")}

    def fresh_review(send):
        current, challenge = publication(send("/publish " + selection))
        review_id = current.pop("review_id")
        if current != review or review_id in review_ids or challenge in challenges:
            raise ValueError("Expected the original review with a fresh challenge")
        if target.resolve() != target or not target.is_relative_to(releases) or any(releases.rglob("*.html")):
            raise ValueError("Expected an absent private local file before approval")
        challenges.add(challenge)
        review_ids.add(review_id)
        return challenge

    with host(command, root) as send:
        reopen(send)
        delivery(send, "absent")
        fresh_review(send)
        require(r"^Rejected\. No file delivered\.$", send(interrupted, "operator > "))
        delivery(send, "absent")
        challenge = fresh_review(send)
        require(r"^Delivered locally to ", send(challenge, "operator > "))
        delivery(send, "exact match")
        saved = saved_file()

    with host(command, root) as send:
        reopen(send)
        delivery(send, "exact match")
    if saved_file() != saved:
        raise ValueError("Restart replaced or rewrote the approved local build")
    if usage(database) != baseline or original_build(database, team, due, request) != (body, response):
        raise ValueError("Member usage or workflow changed during review recovery")
    print("Verified stale challenge rejection, one private save, unchanged usage and empty calendar after restart.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("team", type=Path)
    parser.add_argument("digest", help="SHA-256 of the independently reviewed studio team")
    parser.add_argument("new_directory", type=Path, help="New private directory for the run and transcripts")
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("--interrupt-review", action="store_true",
                        help="Kill the foreground host at review, reopen and approve one private HTML file. "
                             "The default rejects the save. Neither mode runs the HTML.")
    exercise(parser.parse_args())
