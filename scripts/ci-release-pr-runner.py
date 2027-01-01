"""Evaluate a paired release PR in the hosted classifier, using the base's policy."""
import json
import os
from pathlib import Path
import re
import subprocess


BUILDER = "meerkat-builder[bot]"
BUILDER_ID = 364880095
REPOSITORY = "lukacf/meerkat"
REPOSITORY_ID = 1139800076
POOL = ["self-hosted", "meerkat-gcp"]
RELEASE = re.compile(r"prep/paired-((?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*))-rc([1-9][0-9]*)")


def builder(user):
    return user["login"] == BUILDER and user["id"] == BUILDER_ID and user["type"] == "Bot"


def internal(repo):
    return repo["full_name"] == REPOSITORY and repo["id"] == REPOSITORY_ID and repo["fork"] is False


def git(*args):
    return subprocess.check_output(["git", "--no-replace-objects", *args], text=True, timeout=10)


def eligible(event, env):
    """Only a new Builder event on the exact merge checkout may use the pool."""
    if (env["GITHUB_EVENT_NAME"] != "pull_request" or env["GITHUB_RUN_ATTEMPT"] != "1"
            or env["GITHUB_ACTOR"] != BUILDER or env["GITHUB_TRIGGERING_ACTOR"] != BUILDER
            or env["GITHUB_ACTOR_ID"] != str(BUILDER_ID) or env["GITHUB_REPOSITORY"] != REPOSITORY
            or env["GITHUB_REPOSITORY_ID"] != str(REPOSITORY_ID)
            or json.loads(env["PUSH_RUNNER"]) != POOL):
        return False
    pr = event["pull_request"]
    base, head = pr["base"], pr["head"]
    if (event["action"] not in ("opened", "synchronize") or pr["state"] != "open"
            or pr["draft"] is not False or not builder(event["sender"]) or not builder(pr["user"])
            or not all(internal(repo) for repo in (event["repository"], head["repo"], base["repo"]))
            or base["ref"] != "main" or env["GITHUB_REF"] != f"refs/pull/{pr['number']}/merge"):
        return False
    branch = RELEASE.fullmatch(head["ref"])
    if not branch or git("show", "-s", "--format=%H %P", "HEAD").split() != [
            env["GITHUB_SHA"], base["sha"], head["sha"]]:
        return False
    # Reject changes to workflow code or this policy. Read committed blobs,
    # never files or executable helpers supplied by the candidate checkout.
    if git("diff", "--name-only", "--no-renames", "HEAD^1", "HEAD", "--",
           ".github", "scripts/ci-release-pr-runner.py"):
        return False
    version, candidate = branch.groups()
    marker = f"{version}-rc.{candidate}\n"
    return (git("show", "HEAD:ci/release-candidate") == marker
            and git("show", "HEAD^1:ci/release-candidate") != marker
            and json.loads(git("show", "HEAD:artifacts/schemas/version.json"))["contract_version"] == version
            and json.loads(git("show", "HEAD^1:artifacts/schemas/version.json"))["contract_version"] != version)


if __name__ == "__main__":
    try:
        allowed = eligible(json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes()), os.environ)
    except (KeyError, OSError, TypeError, ValueError, subprocess.SubprocessError):
        allowed = False
    if not allowed:
        raise SystemExit(1)
