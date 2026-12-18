"""An installed Forge team's daily flow runs on Meta's scheduler after restart.

Set META_GATEWAY_BIN to the checkout's rpc_gateway on Linux x86-64. As in
test_meta_only_turn, the accepted Build and OpenAI provider are fixtures.
The installer, generated application, SDK, gateway, schedules and flow are real.
A scripted architect takes a local-only briefing through Guide acceptance.
The external services in test_game_studio_guide remain a separate design.
"""
import asyncio
from contextlib import closing
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import sqlite3
import subprocess
import threading

import pytest

from launchkit import deployment, deployment_application_bootstrap as bootstrap
from launchkit.meta_host_startup import ExactFile
from launchkit.runtime_candidates import PRODUCT_TARGETS
from launchkit.runtime_dependencies import platform_target
from launchkit.blueprint import starter_blueprint
from launchkit.server import GuideResponse
from test_meta_only_install import meta_installed, ordinary_build
from test_meta_only_turn import real_meta_product
from test_meta_toolkit_runtime_selection import put


# Only the initial setup turn is sent by the application. On restore the
# application observes the gateway's run without creating or starting anything.
_APPLICATION = """
def build(context):
    import asyncio
    from contextlib import closing
    import json
    import sqlite3

    class Studio:
        async def start(self):
            handle = context.runtime.mob_handle()
            database = context.root / ".mobkit/state/schedule.sqlite"
            with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
                saved = [json.loads(row[0]) for row in db.execute("SELECT schedule_json FROM schedule_schedules")]
                daily = [s for s in saved if s["target"].get("flow_id") == "briefing"]
                if not daily:
                    lead = context.runtime.agent(context.deployment["entrypoint"])
                    reply = await lead.send_and_wait("Schedule the daily studio briefing.", require_attribution=True)
                    print("Setup:", reply, flush=True)
                else:
                    schedule, = daily
                    async with asyncio.timeout(120):
                        while True:
                            runs = await handle.list_runs("briefing")
                            row = db.execute(
                                "SELECT phase FROM schedule_occurrences WHERE schedule_id=? AND occurrence_ordinal=0",
                                (schedule["schedule_id"],)).fetchone()
                            if row and row[0] in ("delivery_failed", "misfired", "skipped", "superseded"):
                                receipts = db.execute("SELECT receipt_json FROM schedule_receipts").fetchall()
                                raise AssertionError((row, runs, receipts))
                            if runs and runs[0].status in ("completed", "failed", "canceled"):
                                run, = runs
                                assert run.status == "completed", run.failure_ledger
                                if row == ("completed",):
                                    print("STUDIO_RUN " + json.dumps({
                                        "id": run.run_id, "params": run.activation_params,
                                        "steps": [vars(step) for step in run.step_ledger],
                                    }), flush=True)
                                    break
                            await asyncio.sleep(0.2)
            context.stop_event.set()

    return Studio()
"""


class BriefingInterview:
    """Script the two model replies. The user chooses timing and publication authority."""

    async def accept(self, guide):
        initial = await guide.create()
        state = await guide.respond(initial["id"], GuideResponse(version=initial["version"],
            text="On my Linux machine, have four agents review our local daily game briefing for me "
                 "in Console. Compare player retention with A/B results. Keep history locally. No outside services."))
        assert state["question"]["id"] == "release"
        assert not any(row["tools"]["schedule"] for row in state["proposal"]["agent_classes"])
        reviewed = await guide.respond(state["id"], GuideResponse(version=state["version"],
            text="Have the lead schedule the briefing every 24 hours starting after installation. "
                 "Recommend whether to release. I handle all publishing myself."))
        accepted = await guide.apply(reviewed["id"], reviewed["version"])
        assert accepted["status"] == "ready" and not accepted.get("service_preparation")
        assert accepted["brief"]["service_requirements"] == []
        return accepted

    async def message(self, prompt, blueprint, *, guide_context):
        current = guide_context["current_user_message"]
        brief = guide_context["brief"]
        first = guide_context["current_question"]["id"] == "purpose"
        question = None
        if first:
            proposal = starter_blueprint().model_dump(mode="json")
            proposal["target"] = "linux"
            proposal["project"]["name"] = "Daily game briefing"
            for row in proposal["agent_classes"]:
                row.update(provider="openai", model="gpt-6-astra")
                row["tools"]["schedule"] = False
            summaries = {"outcome": "A daily review of player retention and A/B results.",
                "audience": "The studio owner.", "interfaces": "Console.",
                "ownership": "Four agents review the game together.", "inputs": "Local briefing.",
                "knowledge": "Keep local history.", "destination": "The owner's Linux machine."}
            brief["requirements"] = [{"id": "briefing", "outcome": current["text"],
                "disposition": "supported", "source_message_ids": [current["id"]]}]
            brief["service_requirements"] = []
            question = {"stage": "autonomy", "id": "release", "title": "When should we run and who publishes?",
                "description": "The team can prepare a recommendation for you.", "multiple": False, "options": []}
        else:
            proposal = blueprint
            summaries = {"authority": "Recommend only. The owner publishes.",
                         "workflow": "The lead schedules a daily review after installation."}
            lead = next(row for row in proposal["agent_classes"] if row["id"] == "lead")
            lead["tools"]["schedule"] = True
        for topic, summary in summaries.items():
            brief["facts"][topic] = {"status": "confirmed", "summary": summary,
                                     "source_message_ids": [current["id"]]}
        prompts = {
            "investigate": "Analyze player retention for the daily game.",
            "challenge": "Check the A/B experiment for the daily game.",
            "review": "Review both game reports for release risks.",
            "synthesize": "Decide whether to publish today's game.",
        }
        for step in proposal["flows"][0]["steps"]:
            step["prompt"] = prompts[step["id"]]
        return {"proposal": proposal, "guide": {"brief": brief, "question": question,
                "design_changed": True, "message": "The team prepares a release recommendation.",
                "publication_mode": "advance" if first else "refinement"}}


@pytest.fixture
def meta_product(real_meta_product):
    real_meta_product.interview = BriefingInterview()
    real_meta_product.application_source = _APPLICATION
    return real_meta_product


def schedule_call():
    # Choose the first deadline during the setup turn, after installation.
    due = datetime.now(timezone.utc) + timedelta(seconds=35)
    args = {"name": "Daily studio briefing",
        "trigger": {"type": "interval", "start_at_utc": due.isoformat(), "every_seconds": 86400},
        "target": {"target_kind": "mob", "type": "flow", "mob_id": "atlas-operations",
                   "flow_id": "briefing", "params": {"game": "kite-race"}},
        "misfire_policy": {"type": "catch_up_within", "window_seconds": 300},
        "overlap_policy": "skip_if_running", "missing_target_policy": "mark_misfired"}
    return {"type": "function_call", "id": "fc_studio", "call_id": "call_studio",
            "name": "meerkat_schedule_create", "arguments": json.dumps(args), "status": "completed"}


@pytest.fixture
def model(tmp_path):
    if not os.environ.get("META_GATEWAY_BIN") or platform_target() != PRODUCT_TARGETS["linux-x86_64"]:
        pytest.skip("Set META_GATEWAY_BIN to a local Linux x86-64 Meta rpc_gateway.")
    requests = []

    class Provider(BaseHTTPRequestHandler):
        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            requests.append(body)
            prompt = json.dumps(body["input"])
            if len(requests) == 1:
                output = schedule_call()
            else:
                replies = [("Decide whether", "STUDIO-DECISION"),
                           ("Review both", "STUDIO-REVIEW"),
                           ("Analyze player", "RETENTION-REPORT"),
                           ("Check the A/B", "EXPERIMENT-REPORT")]
                text = next((reply for phrase, reply in replies if phrase in prompt), "Setup acknowledged.")
                output = {"type": "message", "content": [{"type": "output_text", "text": text}]}
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for kind, items in (("response.completed", [output]), ("response.done", [])):
                event = {"type": kind, "response": {"status": "completed", "output": items,
                    "usage": {"input_tokens": 10, "output_tokens": 1}}}
                self.wfile.write(f"data: {json.dumps(event)}\n\n".encode())

    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        config = put(tmp_path / "config.toml", f"""
[realm.global]
default_binding = "loopback"
[realm.global.backend.fixture]
provider = "openai"
backend_kind = "openai_api"
base_url = "http://127.0.0.1:{server.server_port}/v1"
[realm.global.auth.fixture]
provider = "openai"
auth_method = "api_key"
source = {{ kind = "env", env = "OPENAI_API_KEY" }}
[realm.global.binding.loopback]
backend_profile = "fixture"
auth_profile = "fixture"
""".encode())
        root = tmp_path / "xdg"
        root.mkdir(mode=0o700)
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            yield {"host_config": ExactFile(config.path, config.sha256).pin(),
                   "credential_config_root": str(root)}, requests
        finally:
            server.shutdown()
            worker.join()


async def test_installed_daily_flow_runs_across_restart(meta_installed, model, tmp_path):
    installation = meta_installed
    _, requests = model
    directory = installation.directory
    admission, _ = bootstrap.retain_bootstrap_admission(
        directory, deployment.read_receipt(directory), installation.original)
    await installation.service.shutdown()
    await installation.implementation.shutdown()
    root = installation.destination
    arguments = bootstrap.bootstrap_child_arguments(directory, admission)

    async def boot():
        child = await asyncio.to_thread(subprocess.run, [root / ".venv/bin/python", *arguments],
            env={"HOME": str(tmp_path), "PATH": os.defpath},
            cwd=root, timeout=180, capture_output=True, text=True)
        assert child.returncode == 0, child.stdout + child.stderr
        return child.stdout

    setup = await boot()
    assert any(tool.get("name") == "meerkat_schedule_create" for tool in requests[0]["tools"])
    database = root / ".mobkit/state/schedule.sqlite"
    with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
        saved = [json.loads(row[0]) for row in db.execute("SELECT schedule_json FROM schedule_schedules")]
        daily = [s for s in saved if s["target"].get("flow_id") == "briefing"]
        assert len(daily) == 1, (setup, [item for req in requests for item in req["input"]
                                        if item.get("type") == "function_call_output"])
        schedule = daily[0]
        assert schedule["trigger"]["every_seconds"] == 86400
        assert schedule["target"]["params"] == {"game": "kite-race"}
        assert db.execute("SELECT phase FROM schedule_occurrences WHERE schedule_id=? AND occurrence_ordinal=0",
                          (schedule["schedule_id"],)).fetchone() == ("pending",)

    restored = await boot()
    line, = [line for line in restored.splitlines() if line.startswith("STUDIO_RUN ")]
    run = json.loads(line.removeprefix("STUDIO_RUN "))
    assert run["id"] and run["params"] == schedule["target"]["params"]
    completed = [row for row in run["steps"] if row["status"] == "completed"]
    # The ledger records the flow coordinator as author. Each output is
    # keyed by its actual roster member ID (e.g. research:1 -> mk--research_c1).
    assert len(completed) == 4
    assert {row["step_id"]: row["output"] for row in completed} == {
        "investigate": {"mk--research_c1": "RETENTION-REPORT"},
        "challenge": {"mk--research_c2": "EXPERIMENT-REPORT"},
        "review": {"mk--review_cmain": "STUDIO-REVIEW"},
        "synthesize": {"mk--lead_cmain": "STUDIO-DECISION"},
    }
    prompts = [json.dumps(body["input"]) for body in requests]
    synthesis, = [prompt for prompt in prompts if "Decide whether" in prompt]
    assert all(report in synthesis for report in ("RETENTION-REPORT", "EXPERIMENT-REPORT", "STUDIO-REVIEW"))

    with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
        phase, raw = db.execute(
            "SELECT phase, occurrence_json FROM schedule_occurrences WHERE schedule_id=? AND occurrence_ordinal=0",
            (schedule["schedule_id"],)).fetchone()
        occurrence = json.loads(raw)
        assert phase == "completed" and occurrence["attempt_count"] == 1
        receipts = [json.loads(row[0]) for row in db.execute(
            "SELECT receipt_json FROM schedule_receipts WHERE occurrence_id=?", (occurrence["occurrence_id"],))]
        assert any(r["receipt_id"] == occurrence["last_receipt"]["receipt_id"] and r["stage"] == phase
                   for r in receipts)
