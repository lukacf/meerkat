"""Check an interview through a local Forge server with its configured provider."""
import argparse
import json
import time
from uuid import UUID

import httpx


PROMPT = (
    "I'd like a small local studio making one original casual web game a day. "
    "Have a producer and a tester. Track private plays, compare versions and improve "
    "popular games. I will review builds before release. Help me set it up interactively."
)


BRIEFING = (
    "I want a small team that helps a developer learn Azure Functions. When I ask, a researcher "
    "should look up current official Microsoft Learn articles and a reviewer should check the "
    "brief for unsupported claims. I'd like to run them on this Linux computer. Help me set "
    "this up, including the missing documentation search tool."
)


def data(response):
    return response.raise_for_status().json()


def begin(client, prompt):
    state = data(client.post("/api/guide/start", json={}))
    identity = UUID(state["id"])
    print("New interview", identity, flush=True)
    path = f"/api/guide/{identity}"
    data(client.post(path + "/respond", json={"version": state["version"], "text": prompt}))
    deadline = time.monotonic() + 300
    while time.monotonic() < deadline:
        current = data(client.get(path))
        operation = current.get("operation") or {}
        if operation.get("status") == "failed":
            raise RuntimeError("The Guide turn failed. Inspect the saved interview in Forge.")
        if current["version"] > state["version"] and operation.get("status") == "completed":
            return identity
        time.sleep(2)
    raise TimeoutError("Check the saved interview. The native turn may still be running.")


def verify_publication(client, path, state):
    """Require evidence from the saved answer, even after an earlier valid proposal."""
    if (state.get("operation") or {}).get("status") in {"running", "failed"}:
        raise RuntimeError("The latest Guide turn has not completed successfully.")
    answer_id = state["answers"][-1]["message_id"]
    after = None
    completed = set()
    publications = {}
    while True:
        page = data(client.get(path + "/timeline", params={"after": after} if after else {}))
        interactions = {row["interaction_id"] for row in page["bindings"]
                        if row["user_message_id"] == answer_id and row.get("assistant_message_id")}
        for frame in page["frames"]:
            if (frame["kind"] not in {"tool_execution_completed", "tool_result_received"}
                    or frame["identity"] != "architect:main" or frame["interaction_id"] not in interactions
                    or not frame.get("run_id")):
                continue
            payload = frame["payload"]
            if payload.get("is_error") is not False or not payload.get("tool_call_id"):
                continue
            key = (frame["interaction_id"], frame["run_id"], payload["name"], payload["tool_call_id"])
            if frame["kind"] == "tool_execution_completed":
                completed.add(key)
            if payload["name"] in {"publish_guide_edit", "publish_guide_step"} and payload.get("result"):
                result = json.loads(payload["result"])
                publications[key] = isinstance(result, dict) and result.get("valid") is True
        if page["exhausted"]:
            break
        if not page["next_cursor"] or page["next_cursor"] == after:
            raise RuntimeError("The Guide timeline stopped advancing.")
        after = page["next_cursor"]
    inspected = {key[:2] for key in completed if key[2] == "inspect_blueprint"}
    print("Rejected Guide edits in this turn:", sum(not valid for valid in publications.values()))
    if not any(valid and key in completed and key[:2] in inspected for key, valid in publications.items()):
        raise RuntimeError("Missing native inspection and validated publication in the latest Guide turn")


def verify(client, identity):
    path = f"/api/guide/{identity}"
    state = data(client.get(path))
    proposal = state.get("proposal") or state.get("blueprint")
    if not proposal or not state["answers"] or not proposal["agent_classes"]:
        raise RuntimeError("No saved team proposal with a user answer")
    verify_publication(client, path, state)
    preview = data(client.post("/api/blueprint/validate", json=proposal))
    print("Saved version", state["version"], "with", len(proposal["agent_classes"]), "agent classes.")
    print("Local colony export available:", bool(preview.get("local_team_terminal")))
    if preview.get("local_team_unavailable"):
        print("Export limitation:", repr(preview["local_team_unavailable"]))
    print("No plan accepted, team started or release scheduled by this check.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--model", required=True, help="Expected configured Guide model")
    parser.add_argument("--inspect", type=UUID, help="Check an existing interview without sending a turn")
    parser.add_argument("--briefing", action="store_true", help="Start a Microsoft Learn briefing interview")
    args = parser.parse_args()
    if args.briefing and args.inspect:
        parser.error("Choose a new briefing or inspect an existing interview.")
    origin = f"http://127.0.0.1:{args.port}"
    with httpx.Client(base_url=origin, headers={"Origin": origin}, trust_env=False, timeout=330) as client:
        route = data(client.get("/api/architect/status"))
        if route.get("model") != args.model or not route.get("provider"):
            raise SystemExit("Choose the expected provider and model in Forge first.")
        print("Configured Guide route:", route["provider"], args.model, flush=True)
        if not args.inspect:
            if route["status"] != "ready":
                raise SystemExit("Start the Forge Guide and wait until it is ready.")
            if not data(client.get("/api/workbench")).get("local_team_terminal"):
                raise SystemExit("Start a local Forge with --colony for this exercise.")
        verify(client, args.inspect or begin(client, BRIEFING if args.briefing else PROMPT))


if __name__ == "__main__":
    main()
