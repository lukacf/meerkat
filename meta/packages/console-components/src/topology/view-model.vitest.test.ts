import assert from "node:assert/strict";
import { describe, test } from "vitest";

import { buildGraph, type TopoAgent } from "./data";
import { topologyNowLine } from "./topology-drawer";
import type { ConsoleAgent, ConsoleTopologyLink, ConsoleTopologyNode } from "./types";
import {
  buildTopologyView,
  prepareTopologyView,
  topologyVizEdges,
  fallbackTopologyStatus,
  topologyConnectionCount,
  topologyConnectionWords,
  topologySummaryFacts,
  topologyTrafficWindow,
  type TopologyViewOptions,
} from "./view-model";

const key = (identity: string, authority = "ops") => `mk1|${authority}|${identity}`;
const node = (identity: string, extra: Partial<ConsoleTopologyNode> = {}, authority = "ops"): ConsoleTopologyNode => ({
  identity: key(identity, authority),
  ref: { id: key(identity, authority), authority, identity },
  role: "specialist",
  labels: {},
  wired_to: [],
  ...extra,
});
const link = (a: string, b: string, flags: Partial<ConsoleTopologyLink>): ConsoleTopologyLink => ({
  from: key(a),
  to: key(b),
  actual: false,
  ...flags,
});
const agent = (identity: string, extra: Partial<ConsoleAgent> = {}): ConsoleAgent => ({
  identity,
  agent_id: identity,
  member_id: identity,
  label: identity[0]!.toUpperCase() + identity.slice(1),
  kind: "mob_agent",
  state: "active",
  ...extra,
});

const SECTIONS: Record<string, string> = {
  dispatch: "Coordinators",
  triage: "Coordinators",
  billing: "Domains",
  delivery: "Domains",
  support: "Domains",
  gate: "Internal",
};

function options(extra: Partial<TopologyViewOptions> = {}): TopologyViewOptions {
  return {
    statusOf: (entry: TopoAgent) => fallbackTopologyStatus(entry, false),
    sectionOf: (entry: TopoAgent) => SECTIONS[entry.id] || "Other",
    sectionOrder: ["Personal", "Coordinators", "Domains", "Internal", "Other"],
    ...extra,
  };
}

function team() {
  return buildGraph(
    [
      node("dispatch", { role: "coordinator" }),
      node("triage", { role: "coordinator" }),
      node("billing"),
      node("delivery"),
      node("support"),
      node("gate"),
      node("ticket-4411", { labels: { spawned_by: "support" } }),
      node("ledger", { presentation: { crossScope: true } }, "finance"),
    ],
    [
      agent("triage", { response_phase: "generating" }),
      agent("delivery", { progress: { health: "degraded", run_state: "idle", in_flight_work: 0, last_progress_at_ms: 0, last_progress_event: "unchanged" } }),
      agent("gate", { state: "broken" }),
    ],
    {
      links: [
        link("dispatch", "triage", { actual: true, declared: true, desired: true }),
        link("dispatch", "billing", { actual: true, declared: true, desired: true }),
        link("triage", "support", { actual: true, declared: true, desired: true }),
        link("billing", "gate", { declared: true, desired: true }),
        link("delivery", "gate", { declared: true, suppressed: true }),
        { from: key("billing"), to: key("ledger", "finance"), actual: false, desired: true, operatorAdded: true, cross: true },
      ],
      routes: [
        { key: "billing-events", channel: "email", recipient: "billing", deliveries: { sent: 3, failed: 1 } },
        ...["dispatch", "triage", "billing", "delivery", "support", "gate"].map((identity) => ({
          key: `mob.member.${identity}`,
          channel: "notification",
          recipient: identity,
          managed: true,
        })),
      ],
      traffic: [{ from: "triage", to: "support", count: 12, lastAtMs: 1_000 }],
      stores: [{ id: "team", label: "Team memory", records: 40 }],
    },
  );
}

describe("topology view model", () => {
  test("lanes follow the section order between channels and the shared and other-team lanes", () => {
    const view = buildTopologyView(team(), options());
    assert.deepEqual(view.lanes.map((lane) => lane.id), ["channels", "Coordinators", "Domains", "Internal", "shared", "other-teams"]);
    const byId = new Map(view.nodes.map((entry) => [entry.id, entry]));
    assert.equal(byId.get("dispatch")?.kind, "coordinator");
    // The section that only repeats the role is said once.
    assert.equal(byId.get("dispatch")?.sublabel, "Coordinator");
    assert.equal(byId.get("billing")?.sublabel, "Specialist · Domains");
    assert.equal(byId.get("billing")?.kind, "agent");
    // A helper sits in its parent's lane, hung off it.
    assert.equal(byId.get("ticket-4411")?.kind, "helper");
    assert.equal(byId.get("ticket-4411")?.lane, "Domains");
    assert.equal(byId.get("ticket-4411")?.anchor, "support");
    assert.equal(byId.get("ledger@finance")?.kind, "external");
    assert.equal(byId.get("ledger@finance")?.lane, "other-teams");
    assert.equal(byId.get("channel:email")?.kind, "source");
    assert.equal(byId.get("channel:notification")?.sublabel, "every member");
    assert.equal(byId.get("channel:notification")?.label, "notification · every member");
    assert.equal(byId.get("channel:email")?.label, "email");
    assert.equal(byId.get("store:team")?.kind, "store");
    assert.equal(byId.get("store:team")?.lane, "shared");
  });

  test("repeated roles keep their own section, authority and connection count", () => {
    const view = buildTopologyView(team(), options());
    const nodes = new Map(view.nodes.map(entry => [entry.id, entry]));
    assert.equal(nodes.get("gate")?.sublabel, "Specialist · Internal");
    assert.equal(nodes.get("billing")?.sublabel, "Specialist · Domains");
    assert.ok(nodes.get("gate")?.title?.endsWith("2 connections"));
    assert.ok(nodes.get("delivery")?.title?.endsWith("1 connection"));
    assert.equal(nodes.get("ledger@finance")?.sublabel, "Specialist · finance");
    assert.ok(nodes.get("ledger@finance")?.title?.includes("Specialist in finance"));
    assert.ok(nodes.get("ticket-4411")?.title?.includes("Specialist · Domains"));
    assert.equal(nodes.get("ticket-4411")?.sublabel, "Helper of Support");
  });

  test("a lead role is a coordinator only when its profile wires; the Coordinators section always is", () => {
    const graph = buildGraph(
      [node("router", { role: "lead" }), node("billing", { role: "lead" }), node("support")],
      [],
      { links: [] },
    );
    const kinds = (wiringRoles?: ReadonlySet<string> | null) => {
      const view = buildTopologyView(graph, options({
        sectionOf: (entry) => (entry.id === "router" ? "Coordinators" : "Domains"),
        wiringRoles,
      }));
      return Object.fromEntries(view.nodes.map((entry) => [entry.id, entry.kind]));
    };
    // The runtime says lead does not wire (the plain reference team).
    assert.deepEqual(kinds(new Set()), { router: "coordinator", billing: "agent", support: "agent" });
    assert.deepEqual(kinds(new Set(["lead"])), { router: "coordinator", billing: "coordinator", support: "agent" });
    // Unknown: the role words alone.
    assert.deepEqual(kinds(null), { router: "coordinator", billing: "coordinator", support: "agent" });
  });

  test("live, health and the status words come from the status rule", () => {
    const view = buildTopologyView(team(), options());
    const byId = new Map(view.nodes.map((entry) => [entry.id, entry]));
    assert.equal(byId.get("triage")?.live, true);
    assert.equal(byId.get("triage")?.tone, "live");
    assert.equal(byId.get("triage")?.statusLabel, "Working");
    assert.equal(byId.get("delivery")?.badge, "warn");
    assert.equal(byId.get("delivery")?.statusLabel, "Degraded");
    assert.equal(byId.get("gate")?.badge, "crit");
    assert.equal(byId.get("gate")?.statusLabel, "Broken");
    assert.equal(byId.get("billing")?.statusLabel, "Idle");
  });

  test("a repair hold overrides a stale phase on the map, in the drawer and in the problem list", () => {
    const held = ["delivery", "billing"];
    const graph = buildGraph(
      [...held, "dispatch"].map(id => node(id)),
      [...held.map(id => agent(id, { state: "needs_repair", response_phase: "generating" })), agent("dispatch", { state: "retiring" })],
      { links: [] },
    );
    const view = buildTopologyView(graph, options({ statusOf: entry => fallbackTopologyStatus(entry, true) }));
    assert.equal(view.counts.working, 0);
    assert.equal(view.nodes.find(n => n.id === "delivery")?.statusLabel, "Needs repair");
    assert.equal(view.nodes.find(n => n.id === "dispatch")?.statusLabel, "Retiring");
    const now = (id: string) => topologyNowLine(graph.byId.get(id)!, view.statusById.get(id), { name: "stale", startedAtMs: 1 }, 5000);
    assert.deepEqual(now("delivery"), { text: "Its saved session needs repair", live: false });
    assert.deepEqual(now("dispatch"), { text: "Retiring", live: false });
    assert.deepEqual(view.problems.map(p => p.text).sort(), ["Billing needs repair", "Delivery needs repair"]);
    assert.equal(topologySummaryFacts(view).at(-1)?.text, "2 need repair");
  });

  test("degraded agents keep their warning while their phase reports progress", () => {
    const graph = team();
    const view = buildTopologyView(graph, options());
    const entry = graph.byId.get("delivery")!;
    const degraded = view.statusById.get(entry.id)!;
    assert.equal(topologyNowLine(entry, degraded, null, 5000).text, "Degraded");
    const active = buildTopologyView(graph, options({ statusOf: item => item === entry
      ? { ...degraded, working: true } : fallbackTopologyStatus(item, false) }));
    const node = active.nodes.find(row => row.id === entry.id)!;
    assert.equal(node.statusLabel, "Degraded");
    assert.equal(node.live, true);
    assert.equal(topologyNowLine(entry, active.statusById.get(entry.id), null, 5000).live, true);
  });

  test("counts failed deliveries across channels separately from affected routes", () => {
    const graph = buildGraph([node("billing"), node("delivery")], [], {
      routes: [
        { key: "billing", channel: "email", recipient: "billing", deliveries: { sent: 5, failed: 4 } },
        { key: "mail", channel: "email", recipient: "delivery", deliveries: { sent: 8, failed: 9 } },
        { key: "alerts", channel: "alerts", recipient: "billing", deliveries: { sent: 0, failed: 1 } },
      ],
    });
    const view = buildTopologyView(graph, options());
    assert.equal(view.problems.length, 3);
    assert.deepEqual(topologySummaryFacts(view).map(f => f.text), ["2 agents", "14 deliveries failed"]);
  });

  test("summary views defer the drawing and keep it across view switches", () => {
    const graph = team();
    let calls = 0;
    const opts = options();
    const model = prepareTopologyView(graph, {
      ...opts,
      sectionOf: (agent) => { calls++; return opts.sectionOf(agent); },
    });
    const summary = model(false);
    assert.equal(calls, 0);
    const full = model(true);
    assert.ok(calls > 0);
    assert.deepEqual(full, buildTopologyView(graph, opts));
    assert.deepEqual(summary, { ...full, nodes: [], lanes: [], edges: [], listEdges: [] });
    assert.equal(model(false), summary);
    assert.equal(model(true), full);
  });

  test("the list keeps all visible routes in order while focus and reveal filter the map", () => {
    const graph = team();
    const all = buildTopologyView(graph, options({ reveal: new Set(["channel:notification"]) }));
    assert.equal(all.listEdges, all.edges);
    const view = buildTopologyView(graph, options());
    assert.deepEqual(view.listEdges, all.edges);
    for (const edge of view.edges) assert.ok(view.listEdges.includes(edge));
    const focused = buildTopologyView(graph, options({ focus: new Set() }));
    assert.deepEqual(focused.edges, []);
    assert.deepEqual(focused.listEdges, all.edges);
    const hidden = buildTopologyView(graph, options({ showChannels: false, showHelpers: false }));
    assert.equal(hidden.listEdges, hidden.edges);
    assert.ok(hidden.listEdges.every(edge => edge.relation !== "route" && edge.relation !== "lineage"));
  });

  test("hover and focus reuse the list's edges in the same order as a full view", () => {
    const graph = team();
    for (const flags of [{}, { showChannels: false }, { showHelpers: false }]) {
      const model = buildTopologyView(graph, options(flags));
      for (const ids of [[], ["gate"], ["channel:notification"], ["triage", "gate"], ["unknown"]]) {
        const reveal = new Set(ids);
        for (const focused of [false, true]) {
          const expected = buildTopologyView(graph, options({ ...flags, reveal, focus: focused ? reveal : null }));
          const actual = topologyVizEdges(model, reveal, focused);
          assert.deepEqual(actual, expected.edges);
          for (const edge of actual) assert.ok(model.listEdges.includes(edge));
          if (!focused && (!ids.length || ids[0] === "unknown")) assert.equal(actual, model.edges);
        }
      }
    }
  });

  test("every relation kind is drawn, a roster channel's fan only on demand", () => {
    const relations = (view: ReturnType<typeof buildTopologyView>) =>
      view.edges.map((edge) => `${edge.relation}:${edge.from}>${edge.to}:${edge.state}`);
    const view = buildTopologyView(team(), options());
    assert.deepEqual(relations(view), [
      "route:channel:email>billing:failed",
      "lineage:support>ticket-4411:normal",
      "wired:billing>dispatch:normal",
      "wired:billing>gate:declared",
      "wired:delivery>gate:declared",
      "wired:dispatch>triage:normal",
      "wired:support>triage:normal",
      "cross:billing>ledger@finance:normal",
      "traffic:triage>support:normal",
    ]);
    const traffic = view.edges.find((edge) => edge.relation === "traffic");
    assert.equal(traffic?.label, "12/h");
    assert.equal(traffic?.weight, 12);
    assert.equal(traffic?.directed, true);
    assert.equal(traffic?.title, "Triage to Support · 12 messages in the last hour · wired");
    // With the clock: when the newest of them was sent.
    const timed = buildTopologyView(team(), options({ now: 1_000 + 2 * 60_000 }));
    assert.equal(
      timed.edges.find((edge) => edge.relation === "traffic")?.title,
      "Triage to Support · 12 messages in the last hour · last 2m ago · wired",
    );
    assert.equal(view.edges.find((edge) => edge.id === "wired:delivery:gate")?.attributes?.["data-suppressed"], "true");
    // Hovering a member draws its own roster route; hovering the channel draws them all.
    const member = buildTopologyView(team(), options({ reveal: new Set(["gate"]) }));
    assert.ok(relations(member).includes("route:channel:notification>gate:normal"));
    assert.equal(relations(member).filter((entry) => entry.startsWith("route:channel:notification")).length, 1);
    const channel = buildTopologyView(team(), options({ reveal: new Set(["channel:notification"]) }));
    assert.equal(relations(channel).filter((entry) => entry.startsWith("route:channel:notification")).length, 6);
  });

  test("hidden helpers and channels take their edges with them; Focus keeps only a node's edges", () => {
    const view = buildTopologyView(team(), options({ showHelpers: false, showChannels: false }));
    assert.equal(view.nodes.some((entry) => entry.id === "ticket-4411" || entry.kind === "source"), false);
    assert.equal(view.edges.some((edge) => edge.relation === "lineage" || edge.relation === "route"), false);
    assert.equal(view.lanes.some((lane) => lane.id === "channels"), false);
    const focused = buildTopologyView(team(), options({ focus: new Set(["triage"]) }));
    assert.deepEqual(focused.edges.map((edge) => edge.id), [
      "wired:dispatch:triage",
      "wired:support:triage",
      "traffic:triage:support",
    ]);
  });

  test("figures, problems and the summary read the team", () => {
    const view = buildTopologyView(team(), options());
    assert.deepEqual(view.counts, {
      agents: 7,
      longLived: 6,
      helpers: 1,
      working: 1,
      workingHelpers: 0,
      otherTeams: 1,
      wired: 3,
      cross: 1,
      declared: 2,
      routes: 1,
      rosterRoutes: 6,
      lineage: 1,
      trafficPairs: 1,
    });
    // A roster channel's routes reach every member: not counted as connections.
    assert.equal(topologyConnectionCount(view.counts), 6);
    // What the figure counts; the declared pairs are problems, not connections.
    assert.equal(topologyConnectionWords(view.counts), "3 wired · 1 route · 1 helper · 1 other team");
    assert.deepEqual(view.problems.map((problem) => [problem.tone, problem.text]), [
      ["crit", "Gate is broken"],
      ["crit", "1 delivery to Billing failed"],
      ["warn", "Delivery is degraded"],
      ["warn", "Billing and Gate are not wired"],
    ]);
    assert.deepEqual(topologySummaryFacts(view).map((fact) => [fact.text, fact.tone]), [
      ["7 agents", undefined],
      ["1 working now", "live"],
      ["1 broken", "crit"],
      ["1 delivery failed", "crit"],
    ]);
    assert.equal(view.hasRelations, true);
  });

  test("a team with no relation at all says none", () => {
    const graph = buildGraph([node("a"), node("b")], [], { links: [] });
    const view = buildTopologyView(graph, options());
    assert.equal(view.hasRelations, false);
    assert.equal(topologyConnectionWords(view.counts), "none");
    assert.equal(topologyConnectionCount(view.counts), 0);
    assert.deepEqual(view.lanes.map((lane) => lane.id), ["Other"]);
    // The runtime's own route to every member connects no one.
    const roster = buildGraph([node("a"), node("b")], [], {
      links: [],
      routes: ["a", "b"].map((identity) => ({ key: `mob.member.${identity}`, channel: "notification", recipient: identity, managed: true })),
    });
    const rosterView = buildTopologyView(roster, options());
    assert.equal(rosterView.hasRelations, false);
    assert.equal(topologyConnectionWords(rosterView.counts), "none");
  });
});

describe("topology traffic window", () => {
  test("sums the window by pair and bin, with the window before it", () => {
    const now = 10 * 60 * 60_000;
    const hour = 60 * 60_000;
    const result = topologyTrafficWindow(
      [
        { from: "a", to: "b", atMs: now - 5_000 },
        { from: "a", to: "b", atMs: now - 30 * 60_000, count: 3 },
        { from: "b", to: "a", atMs: now - 59 * 60_000 },
        // The hour before.
        { from: "a", to: "b", atMs: now - hour - 60_000, count: 2 },
        // Older than both windows.
        { from: "a", to: "b", atMs: now - 3 * hour },
        { from: "a", to: "a", atMs: now - 1_000 },
      ],
      now,
      hour,
    );
    assert.equal(result.total, 5);
    assert.equal(result.previousTotal, 2);
    assert.deepEqual(result.traffic, [
      { from: "a", to: "b", count: 4, lastAtMs: now - 5_000 },
      { from: "b", to: "a", count: 1, lastAtMs: now - 59 * 60_000 },
    ]);
    assert.equal(result.bins.length, 12);
    assert.deepEqual(result.bins, [1, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 1]);
  });
});
