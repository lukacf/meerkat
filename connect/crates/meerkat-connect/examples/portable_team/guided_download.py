"""Run a scripted Forge interview in Chromium, using a real isolated Guide store.

Run with the Forge installer Python after building its web assets. Set
CHROME_EXECUTABLE to a local Chromium binary if Playwright needs one.
"""
import asyncio
from copy import deepcopy
import json
import os
from pathlib import Path
import shutil
import socket
import sys
import tempfile
from unittest.mock import patch

from forge_acceptance import FORGE, HERE, launch_download, operator_environment


PLAN = FORGE / "examples/capability-requirements/team-of-two/briefing.json"
TEAM = HERE.parents[1] / "tests/fixtures/portable/briefing.json"


async def scripted_message(prompt, blueprint, *, guide_context, command=None):
    """Stand in for the model only. Return proposals through normal Guide validation."""
    current = guide_context["current_user_message"]
    source = current["id"]
    brief = deepcopy(guide_context["brief"])
    plan = json.loads(PLAN.read_bytes())
    stage = guide_context["current_question"]["id"]

    def fact(text):
        return {"status": "confirmed", "summary": text, "source_message_ids": [source]}

    if stage == "purpose":
        assert "launch briefing" in current["text"]
        plan.pop("requirements")
        plan.pop("flows")
        brief["facts"].update(
            outcome=fact("Draft a launch briefing with conflicting dates and unanswered questions."),
            ownership=fact("A researcher collects updates and an editor checks dates."),
            audience=fact("The launch coordinator."), interfaces=fact("A private chat reply."),
            inputs={"status": "unresolved", "summary": "Which sources should each member read?"})
        brief["requirements"] = [{"id": "briefing", "outcome": current["text"],
                                  "disposition": "prerequisite", "source_message_ids": [source]}]
        message = "The researcher can prepare a handoff for the editor."
        question = {"id": "sources", "stage": "connections", "multiple": False,
                    "title": "Which sources should the two members read?",
                    "description": "Name the channel, the calendar and who may publish."}
    else:
        assert stage == "sources" and "research:main" == blueprint["topology"]["entrypoint"]
        assert all(name in current["text"] for name in ("launch-channel", "release-calendar", "read-only"))
        brief["facts"].update(inputs=fact(current["text"]), authority=fact("Read only. I publish the draft."),
                              workflow=fact("On request, give the research summary to the editor for date checks."),
                              destination=fact("My Mac."), knowledge=fact("No shared knowledge service."))
        brief["service_requirements"] = [
            {"id": key, "requirement_id": "briefing", "service": service, "capability": "read",
             "operation": operation, "resource": resource, "source_message_ids": [source]}
            for key, service, operation, resource in [
                ("updates", "Team chat", "Read the latest updates", "launch-channel"),
                ("dates", "Release calendar", "Check release dates", "release-calendar")]]
        question = None
        message = "Review the two-step briefing and its two required reads. Both still need destination checks."
    result = {"proposal": plan, "guide": {"brief": brief, "message": message, "question": question,
                                         "design_changed": True, "publication_mode": "advance"}}
    if command is not None:
        await asyncio.to_thread(command.result, result)
    return result


async def exercise(root, node, studio, operator=None, *, daily_start="", native_model=None):
    import uvicorn
    sys.path.insert(0, str(FORGE))
    from launchkit import planner

    if native_model is None:
        planner.planner_capability = lambda: {"available": True, "provider": "openai",
                                             "providers": ["openai"], "reason": "Scripted offline interview"}
    from launchkit import server
    from launchkit.blueprint import Blueprint
    from launchkit.guide_store import GuideStore

    assert server.STUDIO_ROOT == root / "forge"
    if studio:
        sys.path.insert(0, str(FORGE / "tests"))
        from test_game_studio_guide import StudioGuide, question

        architect = StudioGuide()

        async def studio_message(prompt, blueprint, *, guide_context, command=None):
            if guide_context["current_question"]["id"] == "handoff":
                current = guide_context["current_user_message"]
                assert "local" in current["text"]
                brief = deepcopy(guide_context["brief"])
                for key, text in (("ownership", "Producer and playtester."),
                                  ("destination", "Local host for private review."),
                                  ("audience", "The studio owner."),
                                  ("interfaces", "Local terminal."),
                                  ("knowledge", "No shared knowledge service.")):
                    brief["facts"][key] = {"summary": text, "status": "confirmed",
                                           "source_message_ids": [current["id"]]}
                result = {"proposal": blueprint, "guide": {
                    "brief": brief, "message": "Review the local team. Scheduling and public uploads remain open.",
                    "question": None, "design_changed": False, "publication_mode": "refinement"}}
            else:
                result = await architect.message(prompt, blueprint, guide_context=guide_context)
                if result["guide"]["question"] is None:
                    result["guide"].update(publication_mode="advance", question=question(
                        "connections", "handoff", "How should I hand off the team?",
                        "Confirm roles, audience, destination and knowledge services."))
            if command is not None:
                await asyncio.to_thread(command.result, result)
            return result

    respond = studio_message if studio else scripted_message
    if native_model is None:
        server.architect.message = respond
    else:
        native_model.respond = respond
    if operator:
        from launchkit.local_team import Terminal, operate

        terminal = server.app.state.local_team_terminal = Terminal()
        worker = asyncio.create_task(operate(terminal, server.STUDIO_ROOT, operator, root / "loopback.toml"))
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        origin = f"http://127.0.0.1:{listener.getsockname()[1]}"
        host = uvicorn.Server(uvicorn.Config(server.app, log_level="warning"))
        running = asyncio.create_task(host.serve(sockets=[listener]))
        try:
            async with asyncio.timeout(30):
                while not host.started:
                    if running.done():
                        raise RuntimeError("Forge did not start") from running.exception()
                    await asyncio.sleep(0.05)
            scenario = "studio" if studio else "briefing"
            if operator:
                scenario = "local-studio" if studio else "local"
            browser = await asyncio.create_subprocess_exec(
                node, HERE / "guided_download.mjs", origin, root, scenario, daily_start)
            try:
                assert await asyncio.wait_for(browser.wait(), 90) == 0, "Guided download failed"
            finally:
                if browser.returncode is None:
                    browser.kill()
                    await browser.wait()
            if operator:
                async with asyncio.timeout(90):
                    while terminal.pending is not None:
                        if worker.done():
                            worker.result()
                        await asyncio.sleep(0.1)
        finally:
            if operator:
                worker.cancel()
                await asyncio.gather(worker, return_exceptions=True)
            host.should_exit = True
            await running

    store = GuideStore(root / "forge")
    [entry] = store.list()
    saved = store.get(entry["id"])
    if studio:
        from launchkit.portable_team import export_team

        facts = saved["brief"]["facts"]
        assert "I approve every release" in facts["authority"]["summary"]
        assert facts["authority"]["status"] == "confirmed"
        assert "Stockholm" in facts["workflow"]["summary"]
        data = export_team(saved["proposal"] or saved["blueprint"])
        assert data == (TEAM.parent / "studio.json").read_bytes()
        if operator:
            assert not (root / "daily-arcade.team.json").exists() and not (root / "review.txt").exists()
            [snapshot] = (root / "forge/local-teams").glob("*.team.json")
            assert snapshot.read_bytes() == data and snapshot.stat().st_mode & 0o077 == 0
            return
        assert data == (root / "daily-arcade.team.json").read_bytes()
        print("The browser saved the reviewed studio with its publication request and required read.")
        return
    assert saved["status"] == "ready" and saved["proposal"] is None
    assert saved["blueprint"] == Blueprint.model_validate_json(PLAN.read_bytes()).model_dump(mode="json")
    assert [item["resource"] for item in saved["brief"]["service_requirements"]] == ["launch-channel", "release-calendar"]
    if operator:
        assert not (root / "launch-desk.team.json").exists() and not (root / "review.txt").exists()
        [snapshot] = (root / "forge/local-teams").glob("*.team.json")
        assert snapshot.read_bytes() == TEAM.read_bytes() and snapshot.stat().st_mode & 0o077 == 0
        return
    assert (root / "launch-desk.team.json").read_bytes() == TEAM.read_bytes()
    print("Guide saved the accepted plan. The browser download matches the reviewed Connect fixture.")


def interview(root, *, studio=False):
    node = shutil.which("node")
    if not node:
        raise SystemExit("Node is required")
    env = dict(HOME=str(root), META_FORGE_HOME=str(root / "forge"), PATH=os.defpath)
    if os.getenv("CHROME_EXECUTABLE"):
        env["CHROME_EXECUTABLE"] = os.environ["CHROME_EXECUTABLE"]
    with patch.dict(os.environ, env, clear=True):
        asyncio.run(exercise(root, node, studio))
    return root / ("daily-arcade.team.json" if studio else "launch-desk.team.json")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so the acceptance checks execute.")
    if len(sys.argv) > 2:
        raise SystemExit("Usage: guided_download.py [PATH_TO_MEERKAT_COLONY]")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        interview(root)
        if len(sys.argv) == 2:
            launch_download(Path(sys.argv[1]).resolve(), root, operator_environment(root), guided=True)
