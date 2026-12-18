"""Schedule a reviewed two-member studio with the host's models, reopen and reject the save."""
import argparse
from datetime import datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
import re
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

    def handover(send):
        report = send("/handover", "operator > ")
        for member in rows:
            require("^Member " + re.escape(member["identity"]) + "   Reviewed profile "
                    + re.escape(member["profile"]) + "$", report)
        require("^Schedule " + re.escape(schedule) + " ", report)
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
    with host(command, root) as send:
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
        prompt = send(f"/publish 1 {run} {build}")
        require("Original workflow proposal", prompt)
        require("Type publish [a-f0-9]{64} to deliver", prompt)
        review = json.JSONDecoder().raw_decode(prompt[prompt.index("{"):])[0]
        require("Rejected. No file delivered.", send("", "operator > "))

    if any((state / "releases").rglob("*.html")):
        raise ValueError("Rejected proposal created a file")
    database, = state.rglob("runtime.sqlite")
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
    response = reviewed_output(messages, original)
    context = review["workflow"]
    body = original.removesuffix("\n").removesuffix(suffix)
    if (context["run_id"] != run or context["flow_id"] != flow or context["step"] != build
            or context["responses"] != [{"step": test, "member": tester["identity"], "output": response}]
            or review["team_sha256"] != args.digest
            or review["request"] != {key: request[key] for key in ("member", "resource", "purpose")}
            or review["content_sha256"] != hashlib.sha256(body.encode()).hexdigest()):
        raise ValueError("Review did not match the original build and tester response")
    print("Verified scheduled handoff, restart, exact review, rejection and schedule removal.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("team", type=Path)
    parser.add_argument("digest", help="SHA-256 of the independently reviewed studio team")
    parser.add_argument("new_directory", type=Path, help="New private directory for the run and transcripts")
    parser.add_argument("--config", type=Path, required=True)
    exercise(parser.parse_args())
