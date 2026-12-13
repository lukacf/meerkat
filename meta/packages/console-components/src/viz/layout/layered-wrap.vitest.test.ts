import { describe, expect, it } from "vitest";

import { computeGraphLayout } from "./compute";
import { itemCardSize } from "./geometry";
import type { VizEdge, VizFrame, VizNode, VizNodeBox } from "../graph/types";

// The layered layout as the work ledger draws it: cards with nothing
// between them wrap into a grid at the layout's width, dependency chains
// read left to right, and no card sits on another or under a link.

const card = (id: string, frame?: string, extra: Partial<VizNode> = {}): VizNode => ({ id, kind: "item", label: id, frame, ...extra });
const goal = (id: string, frame?: string): VizNode => ({ id, kind: "goal", label: id, frame });
const blocks = (from: string, to: string): VizEdge => ({ id: `blocks:${from}:${to}`, from, to, relation: "blocks" });
const related = (from: string, to: string): VizEdge => ({ id: `related:${from}:${to}`, from, to, relation: "related" });

interface Place { layer: number; order: number }

/// The layer (column, left to right) and the order in it (top to bottom) of
/// each of `ids`, read back from the placed boxes.
function placement(boxes: ReadonlyMap<string, VizNodeBox>, ids: readonly string[]): Map<string, Place> {
  const columns = [...new Set(ids.map((id) => Math.round(boxes.get(id)!.x)))].sort((a, b) => a - b);
  const result = new Map<string, Place>();
  for (const id of ids) {
    const box = boxes.get(id)!;
    const layer = columns.indexOf(Math.round(box.x));
    const above = ids.filter((other) => Math.round(boxes.get(other)!.x) === Math.round(box.x) && boxes.get(other)!.y < box.y).length;
    result.set(id, { layer, order: above });
  }
  return result;
}

/// Every pair of `ids` whose rectangles intersect.
function overlapping(boxes: ReadonlyMap<string, VizNodeBox>, ids: readonly string[]): string[] {
  const pairs: string[] = [];
  for (let i = 0; i < ids.length; i += 1) {
    for (let j = i + 1; j < ids.length; j += 1) {
      const a = boxes.get(ids[i])!;
      const b = boxes.get(ids[j])!;
      const apart = Math.abs(a.x - b.x) >= (a.w + b.w) / 2 || Math.abs(a.y - b.y) >= (a.h + b.h) / 2;
      if (!apart) pairs.push(`${ids[i]}|${ids[j]}`);
    }
  }
  return pairs;
}

const range = (count: number, prefix: string) => Array.from({ length: count }, (_, index) => `${prefix}${String(index).padStart(2, "0")}`);

describe("layered layout, wrapped", () => {
  it.each(["comfortable", "compact"] as const)("keeps %s rows legible when more columns fit at low zoom", (density) => {
    const ids = range(196, "loose-");
    const nodes = [goal("g"), ...ids.map((id) => card(id, "g"))];
    const scale = 0.25;
    const layout = computeGraphLayout({
      nodes, edges: [], layout: "layered", width: 1000 / scale, density, wrapLoose: true, looseScale: scale,
    });
    const boxes = ids.map(id => layout.nodes.get(id)!);
    const first = boxes.filter(box => box.y === boxes[0].y);
    const last = first[first.length - 1];
    expect(first.length).toBeGreaterThan(5);
    expect((last.x + last.w / 2 - layout.bounds.x) * scale).toBeGreaterThan(980);
    expect(first[0].w * scale).toBeGreaterThanOrEqual(128);
    expect(first[0].h * scale).toBeGreaterThanOrEqual(24);
    expect(layout.frames[0].header * scale).toBeGreaterThanOrEqual(22);
    expect(overlapping(layout.nodes, ["g", ...ids])).toEqual([]);
  });

  it("sizes linked pairs for the grid without stretching a chain past the pane", () => {
    const ids = range(200, "t");
    const nodes = ids.map(id => card(id));
    const input = { nodes, width: 1000 / 0.25, layout: "layered" as const, wrapLoose: true };
    for (const length of [2, 6, 9, 20]) {
      const edges = ids.slice(1, length).map((id, i) => blocks(ids[i], id));
      const { routes, wrappedCards, bounds, nodes: boxes } = computeGraphLayout({ ...input, edges, looseScale: 0.25 });
      expect(wrappedCards).toBe(200 - length);
      expect(routes.size).toBe(length - 1);
      expect(overlapping(boxes, ids)).toEqual([]);
      expect(bounds.w).toBeLessThanOrEqual(Math.max(input.width, computeGraphLayout({ ...input, edges }).bounds.w));
      for (const edge of edges) {
        const a = boxes.get(edge.from)!;
        const b = boxes.get(edge.to)!;
        expect(a.y).toBe(b.y);
        expect(a.x + a.w / 2).toBeLessThan(b.x - b.w / 2);
        expect(a.h * 0.25).toBeGreaterThanOrEqual(24);
        if (length <= 6) expect(a.w * 0.25).toBeGreaterThanOrEqual(128);
      }
    }
  });

  it("lets a short chain share a row with one neighboring task when zoomed out", () => {
    const nodes = [goal("g1"), card("a", "g1"), card("b", "g1"), card("c", "g1"),
      goal("g2"), card("d", "g2"), ...range(196, "loose-").map(id => card(id))];
    const layout = computeGraphLayout({
      layout: "layered", nodes, edges: [blocks("a", "b")], width: 1000 / 0.25,
      wrapLoose: true, wrapSmallFrames: true, looseScale: 0.25,
    });
    const [left, right] = layout.frames;
    expect(left.y).toBe(right.y);
    expect(left.x + left.w).toBeLessThan(right.x);
    expect(layout.wrappedCards).toBe(198);
    expect(overlapping(layout.nodes, nodes.map(node => node.id))).toEqual([]);
  });

  it("wraps cards that depend on nothing into a grid at the layout's width", () => {
    const ids = range(12, "loose-");
    const nodes = [goal("g"), ...ids.map((id) => card(id, "g"))];
    const layout = computeGraphLayout({ nodes, edges: [], layout: "layered", width: 1000, wrapLoose: true });
    const places = placement(layout.nodes, ids);
    const layers = new Set([...places.values()].map((place) => place.layer));
    const rows = new Set([...places.values()].map((place) => place.order));
    // 1000 wide, 16 of frame padding each side: four 216 px cards across.
    expect(layers.size).toBe(4);
    expect(rows.size).toBe(3);
    // Reading order: left to right, then down.
    expect(ids.map((id) => `${places.get(id)!.order}:${places.get(id)!.layer}`)).toEqual([
      "0:0", "0:1", "0:2", "0:3", "1:0", "1:1", "1:2", "1:3", "2:0", "2:1", "2:2", "2:3",
    ]);
    const frame = layout.frames.find((candidate) => candidate.id === "g")!;
    for (const id of ids) {
      const box = layout.nodes.get(id)!;
      expect(box.x - box.w / 2 >= frame.x).toBe(true);
      expect(box.x + box.w / 2 <= frame.x + frame.w).toBe(true);
      expect(box.y + box.h / 2 <= frame.y + frame.h).toBe(true);
    }
    expect(overlapping(layout.nodes, ids)).toEqual([]);
  });

  it("keeps a dependency chain left to right, each blocked card a layer after what blocks it, and wraps the rest below it", () => {
    const loose = range(6, "loose-");
    const nodes = [goal("g"), card("a", "g"), card("b", "g"), card("c", "g"), ...loose.map((id) => card(id, "g"))];
    const edges = [blocks("a", "b"), blocks("b", "c")];
    const layout = computeGraphLayout({ nodes, edges, layout: "layered", width: 1000, wrapLoose: true });
    const chain = placement(layout.nodes, ["a", "b", "c"]);
    expect(["a", "b", "c"].map((id) => chain.get(id)!.layer)).toEqual([0, 1, 2]);
    const chainY = layout.nodes.get("a")!.y;
    expect(layout.nodes.get("b")!.y).toBe(chainY);
    expect(layout.nodes.get("c")!.y).toBe(chainY);
    // The cards with no dependency sit under the chain, more than one across.
    for (const id of loose) expect(layout.nodes.get(id)!.y > chainY).toBe(true);
    expect(new Set(loose.map((id) => Math.round(layout.nodes.get(id)!.x))).size > 1).toBe(true);
    expect(overlapping(layout.nodes, ["a", "b", "c", ...loose])).toEqual([]);
  });

  it("counts a card as linked by any kind of link to a card of its block", () => {
    const nodes = [goal("g"), card("a", "g"), card("b", "g"), card("free", "g")];
    const layout = computeGraphLayout({ nodes, edges: [related("a", "b")], layout: "layered", width: 1000, wrapLoose: true });
    // a and b are joined by a link, so they are not wrapped away from it.
    expect(layout.nodes.get("free")!.y > layout.nodes.get("a")!.y).toBe(true);
    expect(layout.nodes.get("free")!.y > layout.nodes.get("b")!.y).toBe(true);
    expect(layout.routes.has("related:a:b")).toBe(true);
  });

  it("leaves a pinned card in its column", () => {
    const nodes = [card("pinned", undefined, { rank: 2 }), card("a"), card("b")];
    const layout = computeGraphLayout({ nodes, edges: [blocks("a", "b")], layout: "layered", width: 1000, wrapLoose: true });
    const places = placement(layout.nodes, ["a", "b", "pinned"]);
    expect(places.get("pinned")!.layer).toBe(2);
  });

  it("wraps nothing unless asked to", () => {
    const ids = range(12, "loose-");
    const nodes = [goal("g"), ...ids.map((id) => card(id, "g"))];
    const layout = computeGraphLayout({ nodes, edges: [], layout: "layered", width: 1000 });
    const places = placement(layout.nodes, ids);
    expect(new Set([...places.values()].map((place) => place.layer)).size).toBe(1);
    expect(new Set([...places.values()].map((place) => place.order)).size).toBe(12);
  });

  it("wraps four across when it is given no width", () => {
    const ids = range(9, "loose-");
    const layout = computeGraphLayout({ nodes: ids.map((id) => card(id)), edges: [], layout: "layered", wrapLoose: true });
    expect(new Set(ids.map((id) => Math.round(layout.nodes.get(id)!.x))).size).toBe(4);
  });

  it("gives a narrow single column its full width and grows only rows needing another line", () => {
    const nodes = [goal("g"), card("a", "g"), card("b", "g"), card("c", "g")];
    const input = {
      nodes, edges: [], layout: "layered" as const, width: 324, wrapLoose: true,
      measureItemTitle: (value: string) => value === "b" ? 280 : 220,
    };
    const layout = computeGraphLayout(input);
    const cards = ["a", "b", "c"].map(id => layout.nodes.get(id)!);
    expect(cards.map(box => [box.w, box.h])).toEqual([[292, 48], [292, 64], [292, 48]]);
    expect(overlapping(layout.nodes, ["a", "b", "c"])).toEqual([]);
    const dense = computeGraphLayout({ ...input, density: "compact" });
    expect(dense.nodes.get("b")).toMatchObject({ w: 168, h: 36 });
    const wide = computeGraphLayout({ ...input, width: 880 });
    expect(wide.nodes.get("b")).toMatchObject({ w: 272, h: 64 });
    expect(wide.nodes.get("a")!.y).toBe(wide.nodes.get("b")!.y);
  });

  it("packs adjacent single-item goals in reading order without crowding the next row", () => {
    const input = {
      layout: "layered" as const, wrapLoose: true, wrapSmallFrames: true,
      nodes: [goal("g1"), card("a", "g1"), goal("g2"), card("b", "g2"), goal("g3"), card("c", "g3"),
        goal("last"), card("d", "last"), card("e", "last")],
      edges: [blocks("a", "b")], measureItemTitle: (text: string) => text === "a" ? 400 : 100,
    };
    const wide = computeGraphLayout({ ...input, width: 996 });
    const [left, right, third, last] = wide.frames;
    expect(wide.frames.map(frame => frame.id)).toEqual(["g1", "g2", "g3", "last"]);
    expect(right).toMatchObject({ y: left.y, h: left.h, x: left.x + left.w + 16, w: 490 });
    expect(wide.nodes.get("a")!.y).toBe(wide.nodes.get("b")!.y);
    expect(third).toMatchObject({ y: left.y + left.h + 16, x: left.x, w: 490 });
    expect(last).toMatchObject({ y: third.y + third.h + 16, x: left.x, w: 996 });
    expect(overlapping(wide.nodes, ["a", "b", "c", "d", "e"])).toEqual([]);
    expect(wide.routes.has("blocks:a:b")).toBe(true);
    for (const width of [390, 719]) {
      const narrow = computeGraphLayout({ ...input, width });
      expect(narrow.frames.every(frame => frame.w === width)).toBe(true);
      narrow.frames.slice(1).forEach((frame, i) => {
        expect(frame.y).toBe(narrow.frames[i].y + narrow.frames[i].h + 16);
      });
    }
  });

  it("wraps inside a nested frame at the narrower width the nesting leaves", () => {
    const outer = range(8, "outer-");
    const inner = range(8, "inner-");
    const nodes = [goal("g"), goal("n", "g"), ...outer.map((id) => card(id, "g")), ...inner.map((id) => card(id, "n"))];
    const frames: VizFrame[] = [{ id: "g", label: "g" }, { id: "n", label: "n", parent: "g" }];
    // 950 wide: four cards fit the outer frame's 918 px, three the nested frame's 886.
    const layout = computeGraphLayout({ nodes, edges: [], frames, layout: "layered", width: 950, wrapLoose: true });
    expect(new Set(outer.map((id) => Math.round(layout.nodes.get(id)!.x))).size).toBe(4);
    expect(new Set(inner.map((id) => Math.round(layout.nodes.get(id)!.x))).size).toBe(3);
    const nested = layout.frames.find((frame) => frame.id === "n")!;
    for (const id of inner) {
      const box = layout.nodes.get(id)!;
      expect(box.x + box.w / 2 <= nested.x + nested.w).toBe(true);
    }
    expect(overlapping(layout.nodes, [...outer, ...inner])).toEqual([]);
  });
});

describe("layered layout, links", () => {
  it("keeps the row of a link that skips a layer clear of the card between, when asked to", () => {
    // a blocks b, b blocks c, and a blocks c directly: the direct link must
    // not run through b.
    const nodes = [card("a"), card("b"), card("c")];
    const edges = [blocks("a", "b"), blocks("b", "c"), blocks("a", "c")];
    const layout = computeGraphLayout({ nodes, edges, layout: "layered", width: 1200, wrapLoose: true, clearSkippedRows: true });
    const a = layout.nodes.get("a")!;
    const b = layout.nodes.get("b")!;
    const c = layout.nodes.get("c")!;
    expect(a.x < b.x && b.x < c.x).toBe(true);
    // The direct link runs straight along a's row; b sits off it.
    expect(c.y).toBe(a.y);
    expect(Math.abs(b.y - a.y) >= (a.h + b.h) / 2).toBe(true);
    expect(overlapping(layout.nodes, ["a", "b", "c"])).toEqual([]);
    // Unasked, the three share a row, as every layered picture did.
    const plain = computeGraphLayout({ nodes, edges, layout: "layered", width: 1200 });
    expect(new Set(["a", "b", "c"].map((id) => plain.nodes.get(id)!.y)).size).toBe(1);
  });

  it("reserves each row through its last crossing, including reverse links, then makes it available again", () => {
    const ids = ["a", "b", "c", "d", "e", "f", "g"];
    const edges = ids.slice(1).map((id, i) => blocks(ids[i], id));
    edges.push(related("e", "a"), blocks("a", "c"), related("e", "g"));
    const layout = computeGraphLayout({
      layout: "layered", nodes: ids.map(id => card(id)), edges, clearSkippedRows: true,
    });
    const row = (id: string) => layout.nodes.get(id)!.y;
    for (const id of ["b", "c", "d", "f"]) expect(row(id)).not.toBe(row("a"));
    expect(row("e")).toBe(row("a"));
    expect(row("g")).toBe(row("a"));
  });

  it("folds deep descendants into the right frame even when its parent is part of a cycle", () => {
    const frames: VizFrame[] = Array.from({ length: 1_000 }, (_, i) => ({
      id: "f" + i, label: "Group " + i, parent: "f" + (i === 999 ? 998 : i + 1),
    }));
    const layout = computeGraphLayout({
      layout: "layered", frames, nodes: [card("deep", "f0"), card("shallow", "f997"), card("other", "f999")],
      edges: [blocks("deep", "shallow"), blocks("shallow", "other")], wrapLoose: true,
    });
    expect(layout.frames.map(f => [f.id, f.depth, f.parent, f.itemCount])).toEqual([
      ["f998", 1, undefined, 2], ["f999", 1, undefined, 1], ["f997", 2, "f998", 2],
    ]);
    expect(layout.nodes.get("deep")!.x).toBeLessThan(layout.nodes.get("shallow")!.x);
    expect(layout.routes.size).toBe(2);
  });

  it("places every card once with no overlap in a layer, across frames, nested frames, chains and loose cards", () => {
    const nodes: VizNode[] = [goal("g1"), goal("g2"), goal("n1", "g1")];
    const edges: VizEdge[] = [];
    const ids: string[] = [];
    for (const [frame, count] of [["g1", 14], ["g2", 9], ["n1", 7]] as const) {
      for (let index = 0; index < count; index += 1) {
        const id = `${frame}-${index}`;
        ids.push(id);
        nodes.push(card(id, frame));
        // Every third card is blocked by the one before it; every fifth by two.
        if (index % 3 === 2) edges.push(blocks(`${frame}-${index - 1}`, id));
        if (index % 5 === 4) edges.push(blocks(`${frame}-${index - 4}`, id));
      }
    }
    // A link between frames: its ends are placed by their own frames.
    edges.push(blocks("g1-0", "g2-0"));
    const layout = computeGraphLayout({ nodes, edges, layout: "layered", width: 1100, wrapLoose: true, clearSkippedRows: true });
    for (const id of ids) expect(layout.nodes.has(id)).toBe(true);
    expect(overlapping(layout.nodes, ids)).toEqual([]);
    for (const edge of edges) {
      const from = layout.nodes.get(edge.from)!;
      const to = layout.nodes.get(edge.to)!;
      const sameFrame = edge.from.split("-")[0] === edge.to.split("-")[0];
      // Inside a frame a blocked card is always right of its blocker.
      if (sameFrame) expect(from.x < to.x).toBe(true);
    }
  });

  it("gives the same picture for the same input", () => {
    const build = () => {
      const nodes = [goal("g"), ...range(20, "i-").map((id) => card(id, "g"))];
      const edges = [blocks("i-00", "i-05"), blocks("i-05", "i-09"), blocks("i-02", "i-09"), related("i-11", "i-12")];
      return computeGraphLayout({ nodes, edges, layout: "layered", width: 1000, wrapLoose: true, clearSkippedRows: true });
    };
    const first = build();
    const second = build();
    expect([...second.nodes.entries()]).toEqual([...first.nodes.entries()]);
    expect(second.bounds).toEqual(first.bounds);
  });

  it("lays out 2,000 cards in 100 frames well inside a frame's budget of work", () => {
    const nodes: VizNode[] = [];
    const edges: VizEdge[] = [];
    for (let frame = 0; frame < 100; frame += 1) {
      const frameId = `g${frame}`;
      nodes.push(goal(frameId));
      for (let index = 0; index < 20; index += 1) {
        const id = `${frameId}-${index}`;
        nodes.push(card(id, frameId));
        if (index % 4 === 3) edges.push(blocks(`${frameId}-${index - 1}`, id));
        if (index % 7 === 6) edges.push(blocks(`${frameId}-${index - 6}`, id));
      }
    }
    const started = performance.now();
    const layout = computeGraphLayout({ nodes, edges, layout: "layered", width: 1200, wrapLoose: true, clearSkippedRows: true });
    const elapsed = performance.now() - started;
    expect(layout.nodes.size).toBe(2100);
    const size = itemCardSize("comfortable");
    // Wrapped, a frame of 20 cards is a few rows, not a column of 20.
    const first = layout.frames.find((frame) => frame.id === "g0")!;
    expect(first.h < 12 * size.h).toBe(true);
    // Generous for a loaded machine; the run prints the real figure.
    console.info(`layered layout of 2,000 cards in 100 frames: ${elapsed.toFixed(1)} ms`);
    expect(elapsed < 1500).toBe(true);
  });
});
