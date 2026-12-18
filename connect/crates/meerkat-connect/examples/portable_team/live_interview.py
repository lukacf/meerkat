"""Check an interview through a local Forge server with its configured provider."""
import argparse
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


def verify(client, identity):
    path = f"/api/guide/{identity}"
    state = data(client.get(path))
    proposal = state.get("proposal") or state.get("blueprint")
    if not proposal or not state["answers"] or not proposal["agent_classes"]:
        raise RuntimeError("No saved team proposal with a user answer")
    timeline = data(client.get(path + "/timeline"))
    frames = timeline["frames"]
    tools = {frame["payload"]["name"] for frame in frames
             if frame["kind"] == "tool_execution_completed"
             and frame["identity"] == "architect:main" and frame["payload"].get("is_error") is False}
    if "inspect_blueprint" not in tools or not tools.intersection({"publish_guide_edit", "publish_guide_step"}):
        raise RuntimeError("Missing native inspection or publication evidence in this interview")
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
