"""Commission one Forge assignment, check its effect and reopen it on the same Meta store."""

import argparse
import asyncio
from datetime import date, datetime, timedelta, timezone
import json
import os
from pathlib import Path
import secrets
import sys

from meerkat_meta import Meta
from meerkat_meta.identity_first_models import DurableAgentSpec, ManagedPeerEdge

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from launchkit.blueprint import Blueprint
from launchkit.compiler import _fixed_roster, mob_toml

PRODUCER = "producer:main"
ANALYST = "analyst:main"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def sample():
    # Keep the winning game and proof out of both prompts. The larger audience
    # has more replays but a lower rate.
    games = [{"name": "Kite", "players": 100, "replays": 45},
             {"name": "Vale", "players": 40, "replays": 24}]
    if secrets.randbelow(2):
        games[0]["name"], games[1]["name"] = games[1]["name"], games[0]["name"]
    return {"date": datetime.now(timezone.utc).date().isoformat(),
            "report_id": secrets.token_hex(8), "games": games}


def expected(report):
    a, b = report["games"]
    delta = a["replays"] * b["players"] - b["replays"] * a["players"]
    winner = a["name"] if delta > 0 else b["name"] if delta < 0 else "TIE"
    title = "Collect another replay sample" if delta == 0 else f"Design a bonus level for {winner}"
    return f"{report['date']} {report['report_id']} {winner}", title


class Studio:
    def __init__(self, spec, report):
        self.spec = spec
        self.report = report
        self.reads = []
        self.definition = mob_toml(spec, public_runtime=True)

    async def roster(self, context):
        return [DurableAgentSpec.from_dict(row) for row in _fixed_roster(self.spec)]

    async def compute_edges(self, target_identities, context):
        active = set(target_identities)
        return [ManagedPeerEdge(a=edge.a, b=edge.b) for edge in self.spec.resolved_edges()
                if edge.a in active and edge.b in active]

    async def customize_build(self, context, spec, draft):
        if (context.identity, spec.identity, spec.profile) != (ANALYST, ANALYST, "analyst"):
            return

        async def read(args):
            self.reads.append(datetime.now(timezone.utc))
            return self.report

        draft.register_tool("studio_report", read, description="Read today's two private playtest totals.",
                            input_schema={"type": "object", "properties": {}, "additionalProperties": False})

    async def open(self, args):
        return await (Meta.builder().gateway(str(args.gateway)).meerkat_config(str(args.config))
                      .mob_inline(self.definition).persistent_state(str(args.state / "native"))
                      .roster(self).topology_provider(self).agent_customizer(self)
                      .workgraph(True).init_deadline(90).build())


async def members(runtime):
    mob = runtime.mob_handle()
    seats = {}
    for name in (PRODUCER, ANALYST):
        await mob.identity_warm(name)
        status = await runtime.agent(name).status()
        require(status.session_id and status.member_id, f"Missing binding for {name}")
        surface = await mob.identity_resolved_tools_detail(name)
        require(surface.tools_source == "live" and surface.identity == name
                and surface.session_id == status.session_id, f"Missing live inventory for {name}")
        tools = set(surface.tools)
        require(not tools.intersection({"shell", "meerkat_schedule_create"}), "Unexpected tool access")
        needed = {"send_message", "workgraph_order_get"}
        if name == PRODUCER:
            needed.update({"workgraph_order_offer", "workgraph_create", "workgraph_ready",
                           "workgraph_claim", "workgraph_add_evidence", "workgraph_close"})
        else:
            needed.update({"studio_report", "workgraph_order_accept", "workgraph_add_evidence",
                           "workgraph_order_close"})
        require(not needed - tools, f"{name} missing tools {sorted(needed - tools)}")
        require(("studio_report" in tools) == (name == ANALYST), "Wrong report audience")
        seats[name] = (status.member_id, status.session_id, status.generation)
    return seats


async def admit(producer, message, key, session, path):
    while True:
        delivery = await producer.send(message, idempotency_key=key)
        with path.open("a") as stream:
            stream.write(json.dumps(delivery.to_dict()) + "\n")
        if delivery.status.state != "pending":
            require(delivery.status.state == "admitted" and delivery.status.session_id == session,
                    f"Producer admission failed for {key} ({delivery.status.state})")
            return delivery
        await asyncio.sleep(1)


def event_for(events, work, kind, actor):
    rows = [event for event in events["events"] if event.get("item_id") == work and event["kind"] == kind]
    require(len(rows) == 1 and rows[0].get("actor") == actor, f"Missing or unexpected writer for {kind}")
    return rows[0]


async def inspect(runtime, studio, seats, delivery):
    mob = runtime.mob_handle()
    receipt = await runtime.agent(PRODUCER).send_status(delivery.status.session_id, delivery.status.input_id)
    outcome = receipt.state and receipt.state.terminal_outcome
    require(outcome in (None, "completed"), f"First turn ended with {outcome}")
    page = await mob.workgraph_orders_list(limit=3, extra={"all": True})
    require(not page.next_cursor and len(page.orders) <= 1, "Expected a single assignment")
    if not page.orders:
        return "waiting for offer"
    order, = page.orders
    require(order.kind == "assign", "Unexpected handoff kind")
    for party, name in ((order.offerer, PRODUCER), (order.acceptor, ANALYST)):
        key = {"kind": "agent", "id": f"mob/{studio.spec.project.slug}/agent/{seats[name][0]}"}
        require(party["key"] == key and party["seat"]["member_generation"] == seats[name][2],
                "Assignment party mismatch")
    require(order.offerer["seat"]["mob_incarnation"] == order.acceptor["seat"]["mob_incarnation"],
            "Assignment spans different mobs")
    if order.state in {"offered", "accepted"}:
        return order.state
    require(order.state == "closed" and order.closure["outcome"] == "completed", "Assignment failed")
    require([d["input"] for d in order.decisions] == ["offer", "accept", "close"], "Unexpected order history")
    item = await mob.workgraph_get(order.subject["item"]["item_id"])
    finding, title = expected(studio.report)
    require(len(studio.reads) == 1 and item.status == "completed" and order.closure.get("result") == finding,
            "Missing unique report read, completed work or correct finding")
    cited = {e["evidence_id"] for e in order.closure["evidence"] if e["kind"] == "item"}
    proof = [e["id"] for e in item.evidence_refs if e.get("summary") == finding and e["id"] in cited]
    require(len(proof) == 1, "Closure needs the finding on the same item")
    snapshot = await mob.workgraph_snapshot(include_terminal=True, limit=3)
    require(len(snapshot.items) in (1, 2) and item.id in {i.id for i in snapshot.items},
            "Unexpected work inventory")
    if len(snapshot.items) == 1:
        return "waiting for the producer to set the next priority"
    task, = [i for i in snapshot.items if i.id != item.id]
    require(task.title == title and task.priority == "high" and task.id in snapshot.ready_item_ids
            and task.claim is None and order.id in (task.description or "") and finding in task.description,
            "Next task is missing priority, evidence, or readiness")
    for identity in seats:
        progress = (await mob.member_status(identity)).progress
        if not progress or progress.run_state != "idle" or progress.in_flight_work or not outcome:
            return "waiting for both members to settle"
    # The SDK event projection currently omits the actor. Check the original
    # native event records to distinguish a producer's task from a stray write.
    events = await runtime._rpc("meta/workgraph/events", {"limit": 100})
    require(events.get("truncated") is False, "Incomplete event history")
    evidence = event_for(events, item.id, "evidence_added", order.acceptor["key"])
    closed = event_for(events, item.id, "closed", order.acceptor["key"])
    created = event_for(events, task.id, "created", order.offerer["key"])
    require(datetime.fromisoformat(order.decisions[1]["at"]) <= studio.reads[0]
            <= datetime.fromisoformat(evidence["at"]), "Report read outside accepted review")
    require(evidence["seq"] < closed["seq"] < created["seq"], "Next task preceded review closure")
    return {"assignment": order.id, "review": item.id, "evidence": proof[0],
            "next": task.id, "title": task.title, "priority": task.priority,
            "created_seq": created["seq"], "revisions": [order.version, item.revision, task.revision]}


async def next_cycle(runtime, studio, result, seats, path):
    """Advance the scenario date, leaving all native clocks and leases alone."""
    day = date.fromisoformat(studio.report["date"]) + timedelta(days=1)
    producer = runtime.agent(PRODUCER)
    owner = {"kind": "agent", "id": f"mob/{studio.spec.project.slug}/agent/{seats[PRODUCER][0]}"}
    request = await admit(
        producer,
        f"For the {day} design cycle, pull your one ready high priority task from WorkGraph. "
        f"Claim that existing item with owner.key {json.dumps(owner)}. Design the requested bonus level. "
        "Add one finding to that item with a single-sentence design as the evidence summary. "
        f"Start the summary with '{day} GAME: ' replacing GAME with the winning title. "
        "Include a concrete game mechanic and a win condition. Close the item completed with "
        "that evidence. Do not start another review, create new work or publish anything.",
        f"studio-design-{day}", seats[PRODUCER][1], path,
    )
    status = request.status
    while True:
        receipt = await producer.send_status(status.session_id, status.input_id)
        outcome = receipt.state and receipt.state.terminal_outcome
        if outcome:
            require(outcome == "completed", f"Next turn ended with {outcome}")
            break
        await asyncio.sleep(1)

    mob = runtime.mob_handle()
    task = await mob.workgraph_get(result["next"])
    require(task.status == "completed" and task.title == result["title"] and len(task.evidence_refs) == 1,
            "The selected task was not delivered with a single design")
    design = task.evidence_refs[0]["summary"]
    winner = expected(studio.report)[0].split()[-1]
    prefix = f"{day} {winner}: "
    require(design.startswith(prefix) and design[len(prefix):].strip(), "Design is missing or for the wrong game")
    events = await runtime._rpc("meta/workgraph/events", {"limit": 100})
    require(events.get("truncated") is False, "Incomplete event history")
    claim = event_for(events, task.id, "claimed", owner)
    evidence = event_for(events, task.id, "evidence_added", owner)
    closed = event_for(events, task.id, "closed", owner)
    require(claim["payload"]["item"]["claim"]["owner"]["key"] == owner, "Claimed for a different owner")
    require(result["created_seq"] < claim["seq"] < evidence["seq"] < closed["seq"],
            "Unexpected design task history")
    page = await mob.workgraph_orders_list(limit=3, extra={"all": True})
    require(not page.next_cursor and [o.id for o in page.orders] == [result["assignment"]]
            and page.orders[0].state == "closed" and page.orders[0].version == result["revisions"][0],
            "Unexpected reassignment or change to the original decision")
    snapshot = await mob.workgraph_snapshot(include_terminal=True, limit=3)
    require((await mob.workgraph_get(result["review"])).revision == result["revisions"][1],
            "The completed review changed")
    require(len(studio.reads) == 1 and {i.id: i.status for i in snapshot.items} ==
            {result["review"]: "completed", result["next"]: "completed"},
            "Expected two completed items without another report read")
    return {"date": str(day), "task": task.id, "revision": task.revision,
            "input": status.input_id, "evidence": task.evidence_refs[0]["id"], "design": design}


async def run(args):
    spec = Blueprint.model_validate_json((HERE / "studio.json").read_bytes())
    studio = Studio(spec, sample())
    args.state.mkdir(mode=0o700)
    os.environ["XDG_STATE_HOME"] = str(args.state / "xdg")
    (args.state / "report.json").write_text(json.dumps(studio.report) + "\n")
    (args.state / "mob.toml").write_text(studio.definition)
    runtime = await studio.open(args)
    try:
        seats = await members(runtime)
        last = None
        async with asyncio.timeout(args.timeout):
            delivery = await admit(
                runtime.agent(PRODUCER),
                "Get today's playtest report analyzed by analyst:main and prioritize tomorrow's work. "
                "Use one native assignment order for the analysis, notify the peer, then end this turn. "
                "On closure, follow your standing instructions to record the priority.",
                "studio-review", seats[PRODUCER][1], args.state / "delivery.jsonl")
            while True:
                result = await inspect(runtime, studio, seats, delivery)
                if isinstance(result, dict):
                    break
                if result != last:
                    print(result, flush=True)
                    last = result
                await asyncio.sleep(1)
    finally:
        await runtime.shutdown()
    print("Reopening the original store", flush=True)
    runtime = await studio.open(args)
    try:
        require(await members(runtime) == seats, "Member binding changed on restart")
        require(await inspect(runtime, studio, seats, delivery) == result, "Restart did not preserve the result")
        if args.next_cycle:
            print("Starting the next design cycle from the ready queue", flush=True)
            async with asyncio.timeout(args.timeout):
                result["delivery"] = await next_cycle(runtime, studio, result, seats, args.state / "design.jsonl")
        (args.state / "verified.json").write_text(json.dumps(result, indent=2) + "\n")
        print(json.dumps({key: value for key, value in result.items() if key != "delivery"}))
    finally:
        await runtime.shutdown()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gateway", type=Path, required=True)
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("--state", type=Path, required=True, help="New private directory")
    parser.add_argument("--next-cycle", action="store_true",
                        help="Send one additional producer request after restart to perform the queued task")
    parser.add_argument("--timeout", type=int, default=420)
    args = parser.parse_args()
    os.umask(0o077)
    args.gateway = args.gateway.resolve(strict=True)
    args.config = args.config.resolve(strict=True)
    args.state = args.state.absolute()
    asyncio.run(run(args))
