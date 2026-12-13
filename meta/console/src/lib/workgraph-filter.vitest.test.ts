import { describe, expect, it } from "vitest";

import type { WorkGraphWireEdge, WorkGraphWireItem } from "../types";
import { buildWorkGraphGraph, buildWorkGraphModel } from "./workgraph-layout";
import {
  WORKGRAPH_DEFAULT_FILTER,
  WORKGRAPH_NOBODY,
  applyWorkGraphFilter,
  createWorkGraphFilter,
  workGraphFilterIsDefault,
  workGraphOutlineRows,
  workGraphScopeText,
} from "./workgraph-filter";
import type { WorkGraphFilter } from "./workgraph-filter";

// The work ledger's default (finished items hidden) and its filters, as pure
// functions over the model both views draw from.

const NOW = Date.parse("2026-11-20T12:00:00Z");

function item(id: string, minute: number, overrides: Partial<WorkGraphWireItem> = {}): WorkGraphWireItem {
  const at = new Date(Date.parse("2026-11-18T09:00:00Z") + minute * 60_000).toISOString();
  return { id, title: id, status: "open", revision: 1, created_at: at, updated_at: at, ...overrides };
}

const owner = (id: string, name: string) => ({ key: { kind: "agent", id }, display_name: name });
const parent = (child: string, of: string): WorkGraphWireEdge => ({ kind: "parent", from_id: child, to_id: of });
const blocks = (from: string, to: string): WorkGraphWireEdge => ({ kind: "blocks", from_id: from, to_id: to });

// An old finished goal, an active goal with a mix under it, and loose items.
const ITEMS: WorkGraphWireItem[] = [
  item("archive", 0, { title: "Archive the old site", status: "completed" }),
  item("export", 1, { title: "Export the pages", status: "completed" }),
  item("delete", 2, { title: "Delete the bucket", status: "completed" }),
  item("ship", 10, { title: "Ship the release", status: "in_progress", owner: owner("planner", "Planner") }),
  item("build", 11, { title: "Build the binaries", status: "in_progress", owner: owner("builder", "Builder"), labels: ["release"] }),
  item("notes", 12, { title: "Write the notes", status: "completed", labels: ["docs"] }),
  item("sign", 13, { title: "Sign the binaries", status: "blocked", labels: ["release"], description: "Needs the hardware key." }),
  item("tag", 14, { title: "Tag the commit", labels: ["release"] }),
  item("old-fix", 15, { title: "Backport the fix", status: "cancelled" }),
  item("triage", 20, { title: "Triage the inbox", owner: owner("planner", "Planner"), labels: ["bug"] }),
  item("typo", 21, { title: "Fix the typo", status: "completed" }),
  item("broken", 22, { title: "Rebuild the index", status: "failed" }),
];
const EDGES: WorkGraphWireEdge[] = [
  parent("export", "archive"),
  parent("delete", "archive"),
  parent("build", "ship"),
  parent("notes", "ship"),
  parent("sign", "ship"),
  parent("tag", "ship"),
  parent("old-fix", "ship"),
  blocks("build", "sign"),
];
const READY = ["tag", "triage"];

const model = () => buildWorkGraphModel({ items: ITEMS, edges: EDGES, attention: [], readyItemIds: READY, now: NOW });
const filter = (overrides: Partial<WorkGraphFilter> = {}): WorkGraphFilter => ({ ...WORKGRAPH_DEFAULT_FILTER, ...overrides });
const sorted = (ids: Iterable<string>) => [...ids].sort();

describe("the work ledger's default", () => {
  it("shows open, in progress and blocked items and hides completed, cancelled and failed ones, counted by status", () => {
    const view = applyWorkGraphFilter(model(), WORKGRAPH_DEFAULT_FILTER);
    expect(sorted(view.matched)).toEqual(["build", "ship", "sign", "tag", "triage"]);
    expect(sorted(view.shown)).toEqual(["build", "ship", "sign", "tag", "triage"]);
    expect(sorted(view.context)).toEqual([]);
    expect(view.hidden).toEqual({ completed: 5, cancelled: 1, failed: 1, total: 7, byStatus: true });
    expect(view.finished).toBe(7);
    expect(view.inScope).toBe(5);
    expect(workGraphFilterIsDefault(WORKGRAPH_DEFAULT_FILTER)).toBe(true);
  });

  it("treats a status word it does not know as unfinished", () => {
    const withUnknown = buildWorkGraphModel({ items: [item("odd", 0, { status: "paused_by_host" })], edges: [], now: NOW });
    const view = applyWorkGraphFilter(withUnknown, WORKGRAPH_DEFAULT_FILTER);
    expect(sorted(view.matched)).toEqual(["odd"]);
    expect(view.hidden.total).toBe(0);
  });

  it("shows everything once finished items are asked for, and hides nothing then", () => {
    const view = applyWorkGraphFilter(model(), filter({ showFinished: true }));
    expect(view.matched.size).toBe(12);
    expect(view.hidden).toEqual({ completed: 0, cancelled: 0, failed: 0, total: 0, byStatus: true });
    expect(view.finished).toBe(7);
    expect(view.inScope).toBe(12);
    expect(workGraphFilterIsDefault(filter({ showFinished: true }))).toBe(false);
  });

  it("keeps the finished ancestors of an unfinished item as context, so the tree stays a tree", () => {
    const items = [
      item("done-goal", 0, { status: "completed" }),
      item("leftover", 1),
      item("done-child", 2, { status: "completed" }),
    ];
    const edges = [parent("leftover", "done-goal"), parent("done-child", "done-goal")];
    const view = applyWorkGraphFilter(buildWorkGraphModel({ items, edges, now: NOW }), WORKGRAPH_DEFAULT_FILTER);
    expect(sorted(view.matched)).toEqual(["leftover"]);
    expect(sorted(view.shown)).toEqual(["done-goal", "leftover"]);
    expect(sorted(view.context)).toEqual(["done-goal"]);
    // The context row is still a hidden finished item as far as the count goes.
    expect(view.hidden.total).toBe(2);
  });

  it("indexes overlapping open goals once, all the way through a deep hierarchy", () => {
    const items = Array.from({ length: 4100 }, (_, i) => item(String(i), i, {
      status: i === 0 || i === 2010 ? "open" : "completed",
    }));
    const edges = items.slice(1, -1).map((row, i) => parent(row.id!, String(i)));
    const graph = buildWorkGraphModel({ items, edges, now: NOW });
    const result = applyWorkGraphFilter(graph, filter({ openedGoals: ["missing", "0", "2000", "10"] }));
    expect(result.matched.size).toBe(items.length - 1);
    expect(result.matched.has("4098")).toBe(true);
    expect(result.shown.has("4099")).toBe(false);
    expect(result.hidden.total).toBe(1);
  });

  it("keeps identical graph and outline sets while the text, facet counts and hidden totals change", () => {
    const graph = model();
    const apply = createWorkGraphFilter(graph);
    const blocked = filter({ statuses: ["blocked"], text: "bin" });
    const first = apply(blocked);
    const next = { ...blocked, text: "binaries hardware" };
    const counts = { total: 100, failed: 1 };
    const second = apply(next, { unheld: counts });
    expect(second.shown).toBe(first.shown);
    expect(second.context).toBe(first.context);
    expect(second.statuses).not.toEqual(first.statuses);
    expect(second.hidden.total).toBe(100);
    expect(second).toEqual(applyWorkGraphFilter(graph, next, { unheld: counts }));
    const kept = apply(next, { keep: ["build"] });
    expect(kept.shown).not.toBe(first.shown);
    expect(kept.context.has("build")).toBe(true);
    const changed = createWorkGraphFilter(buildWorkGraphModel({
      items: ITEMS.map(row => row.id === "sign" ? { ...row, description: "Replaced" } : row), edges: EDGES,
    }));
    expect(changed(next).matched.size).toBe(0);
  });

  it("opens one goal's finished items while the rest stay hidden", () => {
    const view = applyWorkGraphFilter(model(), filter({ openedGoals: ["ship"] }));
    expect(sorted(view.matched)).toEqual(["build", "notes", "old-fix", "ship", "sign", "tag", "triage"]);
    expect(view.hidden).toEqual({ completed: 4, cancelled: 0, failed: 1, total: 5, byStatus: true });
  });

  it("keeps an item it is told to keep (the selected one) in view, with its ancestors, as context", () => {
    const view = applyWorkGraphFilter(model(), WORKGRAPH_DEFAULT_FILTER, { keep: ["export"] });
    expect(view.shown.has("export")).toBe(true);
    expect(view.shown.has("archive")).toBe(true);
    expect(sorted(view.context)).toEqual(["archive", "export"]);
    expect(view.matched.has("export")).toBe(false);
  });
});

describe("the work ledger's filters", () => {
  it("keeps busy holders and labels first, then sorts unpadded numbers in reading order", () => {
    const items = Array.from({ length: 520 }, (_, index) => {
      const number = 520 - index;
      return item(`job-${number}`, index, {
        owner: owner(`worker-${number}`, `Worker ${number}`), labels: [`Batch ${number}`],
      });
    });
    items.push({ ...items[0], id: "extra" });
    const model = buildWorkGraphModel({ items, edges: [], now: NOW });
    const view = applyWorkGraphFilter(model, WORKGRAPH_DEFAULT_FILTER);
    const expected = [520, ...Array.from({ length: 519 }, (_, index) => index + 1)];
    expect(view.holders.map(option => option.label)).toEqual(expected.map(n => `Worker ${n}`));
    expect(view.labels.map(option => option.label)).toEqual(expected.map(n => `Batch ${n}`));
  });

  it("narrows by status: in progress, blocked, ready, and the finished statuses once they are shown", () => {
    const of = (overrides: Partial<WorkGraphFilter>) => sorted(applyWorkGraphFilter(model(), filter(overrides)).matched);
    expect(of({ statuses: ["in_progress"] })).toEqual(["build", "ship"]);
    expect(of({ statuses: ["blocked"] })).toEqual(["sign"]);
    expect(of({ statuses: ["ready"] })).toEqual(["tag", "triage"]);
    expect(of({ statuses: ["in_progress", "blocked"] })).toEqual(["build", "ship", "sign"]);
    expect(of({ showFinished: true, statuses: ["completed"] })).toEqual(["archive", "delete", "export", "notes", "typo"]);
    expect(of({ showFinished: true, statuses: ["cancelled", "failed"] })).toEqual(["broken", "old-fix"]);
    // A finished status chosen while finished items are hidden selects nothing.
    expect(of({ statuses: ["completed"] })).toEqual([]);
  });

  it("keeps the goal of a matching item as context", () => {
    const view = applyWorkGraphFilter(model(), filter({ statuses: ["blocked"] }));
    expect(sorted(view.shown)).toEqual(["ship", "sign"]);
    expect(sorted(view.context)).toEqual(["ship"]);
    expect(view.inScope).toBe(5);
  });

  it("narrows by holder, by name first, with nobody as a holder of its own", () => {
    const base = model();
    const planner = applyWorkGraphFilter(base, filter({ holders: ["agent:planner"] }));
    expect(sorted(planner.matched)).toEqual(["ship", "triage"]);
    const nobody = applyWorkGraphFilter(base, filter({ holders: [WORKGRAPH_NOBODY] }));
    expect(sorted(nobody.matched)).toEqual(["sign", "tag"]);
    const both = applyWorkGraphFilter(base, filter({ holders: ["agent:builder", WORKGRAPH_NOBODY] }));
    expect(sorted(both.matched)).toEqual(["build", "sign", "tag"]);
    // The menu: names, most items first, the raw key only as the id.
    expect(applyWorkGraphFilter(base, WORKGRAPH_DEFAULT_FILTER).holders).toEqual([
      { id: "agent:planner", label: "Planner", count: 2 },
      { id: WORKGRAPH_NOBODY, label: "Unassigned", count: 2 },
      { id: "agent:builder", label: "Builder", count: 1 },
    ]);
  });

  it("narrows by label, any of the chosen ones", () => {
    const base = model();
    expect(sorted(applyWorkGraphFilter(base, filter({ labels: ["release"] })).matched)).toEqual(["build", "sign", "tag"]);
    expect(sorted(applyWorkGraphFilter(base, filter({ labels: ["release", "bug"] })).matched)).toEqual(["build", "sign", "tag", "triage"]);
    expect(applyWorkGraphFilter(base, WORKGRAPH_DEFAULT_FILTER).labels).toEqual([
      { id: "release", label: "release", count: 3 },
      { id: "bug", label: "bug", count: 1 },
    ]);
    // Labels of hidden finished items are not offered until they are shown.
    expect(applyWorkGraphFilter(base, filter({ showFinished: true })).labels.map((entry) => entry.id)).toEqual(["release", "bug", "docs"]);
  });

  it("narrows by text over the title, the description, the labels, the holder's name and the id", () => {
    const of = (text: string) => sorted(applyWorkGraphFilter(model(), filter({ text })).matched);
    expect(of("binaries")).toEqual(["build", "sign"]);
    expect(of("  HARDWARE key ")).toEqual(["sign"]);
    expect(of("release")).toEqual(["build", "ship", "sign", "tag"]);
    expect(of("planner")).toEqual(["ship", "triage"]);
    expect(of("triage")).toEqual(["triage"]);
    expect(of("no such thing")).toEqual([]);
  });

  it("combines the filters: every one must hold", () => {
    const view = applyWorkGraphFilter(model(), filter({ statuses: ["in_progress", "ready"], labels: ["release"], text: "the" }));
    expect(sorted(view.matched)).toEqual(["build", "tag"]);
    expect(workGraphFilterIsDefault(filter({ text: "  " }))).toBe(true);
    expect(workGraphFilterIsDefault(filter({ text: "x" }))).toBe(false);
    expect(workGraphFilterIsDefault(filter({ labels: ["release"] }))).toBe(false);
  });

  it("counts each status chip under the other filters, never under itself", () => {
    const base = model();
    const chips = (overrides: Partial<WorkGraphFilter>) =>
      Object.fromEntries(applyWorkGraphFilter(base, filter(overrides)).statuses.map((chip) => [chip.id, chip.count]));
    expect(chips({})).toEqual({ in_progress: 2, blocked: 1, ready: 2 });
    // Pressing a chip does not change the other chips' counts.
    expect(chips({ statuses: ["blocked"] })).toEqual({ in_progress: 2, blocked: 1, ready: 2 });
    expect(chips({ labels: ["release"] })).toEqual({ in_progress: 1, blocked: 1, ready: 1 });
    expect(chips({ showFinished: true })).toEqual({ in_progress: 2, blocked: 1, ready: 2, completed: 5, cancelled: 1, failed: 1 });
  });

  it("only ever narrows what the model holds: an item that is not in the ledger as read cannot be shown", () => {
    const view = applyWorkGraphFilter(model(), filter({ showFinished: true, text: "" }), { keep: ["not-in-the-ledger"] });
    expect(view.shown.has("not-in-the-ledger")).toBe(false);
    for (const id of view.shown) expect(ITEMS.some((entry) => entry.id === id)).toBe(true);
  });
});

describe("the work ledger's scope line", () => {
  const text = (overrides: Partial<WorkGraphFilter>) => {
    const value = filter(overrides);
    return workGraphScopeText(applyWorkGraphFilter(model(), value), value);
  };

  it("says how many open items there are and how many finished ones are hidden, by status", () => {
    expect(text({})).toBe("5 open items · 7 finished items hidden (5 completed, 1 cancelled, 1 failed)");
  });

  it("says how many of them a filter leaves", () => {
    expect(text({ statuses: ["blocked"] })).toBe("Showing 1 of 5 open items · 7 finished items hidden (5 completed, 1 cancelled, 1 failed)");
    expect(text({ showFinished: true })).toBe("12 items, finished ones included");
    expect(text({ showFinished: true, labels: ["release"] })).toBe("Showing 3 of 12 items, finished ones included");
  });

  it("formats both sides of a large filtered total alike", () => {
    const value = filter({ statuses: ["in_progress"] });
    const data = buildWorkGraphModel({
      items: Array.from({ length: 1_003 }, (_, i) =>
        item(String(i), i, { status: i < 1_002 ? "in_progress" : "blocked" })),
      edges: [], now: NOW,
    });
    expect(workGraphScopeText(applyWorkGraphFilter(data, value), value)).toBe("Showing 1,002 of 1,003 open items");
  });

  it("leaves out what does not apply", () => {
    const open = buildWorkGraphModel({ items: [item("only", 0)], edges: [], now: NOW });
    expect(workGraphScopeText(applyWorkGraphFilter(open, WORKGRAPH_DEFAULT_FILTER), WORKGRAPH_DEFAULT_FILTER)).toBe("1 open item");
  });
});

describe("the outline's order", () => {
  const rows = (overrides: Partial<WorkGraphFilter> = {}) => {
    const base = model();
    return workGraphOutlineRows(base, applyWorkGraphFilter(base, filter(overrides))).map((row) => `${"  ".repeat(row.depth)}${row.id}${row.context ? "*" : ""}`);
  };

  it("puts the goal in progress first, its items by status then age, and loose items after", () => {
    expect(rows()).toEqual(["ship", "  build", "  sign", "  tag", "triage"]);
  });

  it("puts finished goals after the active ones and finished items after the unfinished ones", () => {
    expect(rows({ showFinished: true })).toEqual([
      "ship", "  build", "  sign", "  tag", "  notes", "  old-fix",
      "archive", "  export", "  delete",
      "triage", "broken", "typo",
    ]);
  });

  it("marks context rows", () => {
    expect(rows({ statuses: ["blocked"] })).toEqual(["ship*", "  sign"]);
  });
});

describe("the graph draws what the filters show", () => {
  const graphOf = (overrides: Partial<WorkGraphFilter> = {}, options: Parameters<typeof buildWorkGraphGraph>[1] = {}) => {
    const base = model();
    const view = applyWorkGraphFilter(base, filter(overrides));
    return buildWorkGraphGraph(base, { now: NOW, visible: view.shown, context: view.context, ...options });
  };

  it("draws no finished item and no finished goal by default", () => {
    const graph = graphOf();
    expect(sorted(graph.nodes.map((node) => node.id))).toEqual(["build", "ship", "sign", "tag", "triage"]);
    expect(graph.frames.map((frame) => frame.id)).toEqual(["ship", "other-work"]);
    expect(graph.notDrawn).toBe(0);
  });

  it("draws finished items when they are shown, with finished goals folded to their header", () => {
    const graph = graphOf({ showFinished: true });
    expect(graph.nodes.some((node) => node.id === "notes")).toBe(true);
    const archive = graph.frames.find((frame) => frame.id === "archive")!;
    expect(archive.collapsed).toBe(true);
    // An opened goal is drawn open.
    const opened = graphOf({ showFinished: true }, { openedGoals: new Set(["archive"]) });
    expect(opened.frames.find((frame) => frame.id === "archive")!.collapsed).toBe(false);
  });

  it("draws a context card quietly", () => {
    const graph = graphOf({ statuses: ["blocked"] });
    const ship = graph.nodes.find((node) => node.id === "ship")!;
    const sign = graph.nodes.find((node) => node.id === "sign")!;
    expect(ship.dim).toBe(true);
    expect(sign.dim).toBeFalsy();
  });

  it("does not draw a link whose two ends sit in different frames until one end is selected, and counts it on both cards", () => {
    const items = [
      item("g1", 0), item("a", 1), item("b", 2),
      item("g2", 3), item("c", 4),
    ];
    const edges = [parent("a", "g1"), parent("b", "g1"), parent("c", "g2"), blocks("a", "b"), blocks("b", "c")];
    const base = buildWorkGraphModel({ items, edges, now: NOW });
    const view = applyWorkGraphFilter(base, WORKGRAPH_DEFAULT_FILTER);
    const quiet = buildWorkGraphGraph(base, { now: NOW, visible: view.shown });
    expect(quiet.edges.map((edge) => edge.id)).toEqual(["blocks:a:b"]);
    expect(quiet.crossFrameHidden).toBe(1);
    const linksOf = (graph: typeof quiet, id: string) => (graph.nodes.find((node) => node.id === id)!.data as { crossLinks?: number }).crossLinks ?? 0;
    expect(linksOf(quiet, "b")).toBe(1);
    expect(linksOf(quiet, "c")).toBe(1);
    expect(linksOf(quiet, "a")).toBe(0);
    const selected = buildWorkGraphGraph(base, { now: NOW, visible: view.shown, selectedId: "c" });
    expect(selected.edges.map((edge) => edge.id).sort()).toEqual(["blocks:a:b", "blocks:b:c"]);
    expect(selected.crossFrameHidden).toBe(0);
    const all = buildWorkGraphGraph(base, { now: NOW, visible: view.shown, crossFrameLinks: "all" });
    expect(all.edges.length).toBe(2);
  });

  it("focuses on one item: everything that blocks it and everything it blocks, across goals, without frames", () => {
    const items = [
      item("g1", 0), item("a", 1), item("b", 2, { status: "completed" }), item("side", 3),
      item("g2", 4), item("c", 5), item("d", 6),
    ];
    const edges = [
      parent("a", "g1"), parent("b", "g1"), parent("side", "g1"), parent("c", "g2"), parent("d", "g2"),
      blocks("a", "c"), blocks("b", "c"), blocks("c", "d"),
    ];
    const base = buildWorkGraphModel({ items, edges, now: NOW });
    const view = applyWorkGraphFilter(base, WORKGRAPH_DEFAULT_FILTER);
    const focus = buildWorkGraphGraph(base, { now: NOW, visible: view.shown, focusId: "c" });
    // The finished blocker is part of the story although finished items are hidden.
    expect(sorted(focus.nodes.map((node) => node.id))).toEqual(["a", "b", "c", "d"]);
    expect(focus.frames).toEqual([]);
    expect(focus.nodes.every((node) => node.kind === "item" && node.frame === undefined)).toBe(true);
    expect(focus.edges.map((edge) => edge.id).sort()).toEqual(["blocks:a:c", "blocks:b:c", "blocks:c:d"]);
    expect(focus.focus).toEqual({ id: "c", title: "c", blockers: 2, dependents: 1 });
    // Without frames a card says which goal it sits under.
    expect(focus.nodes.find((node) => node.id === "a")!.sublabel?.includes("Under g1")).toBe(true);
    // An item that is not in the ledger as read focuses on nothing.
    expect(buildWorkGraphGraph(base, { now: NOW, visible: view.shown, focusId: "gone" }).focus).toBe(null);
  });

  it("draws the most pressing items first when there are more than it draws, and says how many it left out", () => {
    const many: WorkGraphWireItem[] = [];
    for (let index = 0; index < 40; index += 1) many.push(item(`open-${index}`, index));
    for (let index = 0; index < 5; index += 1) many.push(item(`running-${index}`, 100 + index, { status: "in_progress" }));
    for (let index = 0; index < 5; index += 1) many.push(item(`stuck-${index}`, 200 + index, { status: "blocked" }));
    const base = buildWorkGraphModel({ items: many, edges: [], readyItemIds: ["open-39"], now: NOW });
    const view = applyWorkGraphFilter(base, WORKGRAPH_DEFAULT_FILTER);
    const graph = buildWorkGraphGraph(base, { now: NOW, visible: view.shown, cap: 12 });
    const drawn = graph.nodes.map((node) => node.id);
    expect(drawn.length).toBe(12);
    for (let index = 0; index < 5; index += 1) {
      expect(drawn.includes(`running-${index}`)).toBe(true);
      expect(drawn.includes(`stuck-${index}`)).toBe(true);
    }
    // Then the item that can start now, then the oldest open one.
    expect(drawn.includes("open-39")).toBe(true);
    expect(drawn.includes("open-0")).toBe(true);
    expect(graph.notDrawn).toBe(38);
  });

  it("keeps a selected item that lies past the cap, where it lies, and draws the others as without it", () => {
    const many: WorkGraphWireItem[] = Array.from({ length: 12 }, (_, index) => item(`p${index}`, index));
    const base = buildWorkGraphModel({ items: many, edges: [], readyItemIds: [], now: NOW });
    const view = applyWorkGraphFilter(base, WORKGRAPH_DEFAULT_FILTER);
    const drawn = (selectedId: string | null) =>
      buildWorkGraphGraph(base, { now: NOW, visible: view.shown, cap: 5, selectedId });
    const none = drawn(null);
    const last = drawn("p11");
    const ids = (graph: typeof none) => graph.nodes.map((node) => node.id);
    expect(ids(none)).toEqual(["p0", "p1", "p2", "p3", "p4"]);
    // The selected item is one card more than the cap and comes after the
    // others: the cards drawn without a selection are drawn with one, in the
    // same order, so that selecting a card moves none.
    expect(ids(last)).toEqual(["p0", "p1", "p2", "p3", "p4", "p11"]);
    expect([none.notDrawn, last.notDrawn]).toEqual([7, 6]);
  });

  it("never folds the items under no goal, also when every one of them is finished", () => {
    // The same ledger with its one open item under no goal completed: every
    // item under no goal is finished then.
    const items = ITEMS.map((entry) => (entry.id === "triage" ? { ...entry, status: "completed" } : entry));
    const base = buildWorkGraphModel({ items, edges: EDGES, attention: [], readyItemIds: ["tag"], now: NOW });
    const view = applyWorkGraphFilter(base, filter({ showFinished: true }));
    const graph = buildWorkGraphGraph(base, { now: NOW, visible: view.shown, context: view.context });
    // Their frame is drawn open (the view draws no card of a folded frame).
    expect(graph.frames.find((frame) => frame.id === "other-work")!.collapsed).toBeFalsy();
    // A goal whose every item is finished is still folded until it is opened.
    expect(graph.frames.find((frame) => frame.id === "archive")!.collapsed).toBe(true);
  });
});
