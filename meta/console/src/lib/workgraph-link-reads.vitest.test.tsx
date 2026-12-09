import React from "react";
import { act, fireEvent, render } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { WorkGraphPanel } from "../panels/WorkGraphPanel";
import type { WorkGraphPanelData } from "../panels/WorkGraphPanel";
import type { WorkGraphSnapshotResult, WorkGraphWireEdge, WorkGraphWireItem } from "../types";
import { NavigationFocusProvider, useNavigationFocusSource } from "./navigation-focus";
import { readWorkGraphPanel, type WorkGraphPanelReadMemory } from "./workgraph-read";

// A link from another panel to a work item, over the working set. The panel
// tells its host which item is open; the host, which reads as the Console
// app does, keeps that item among the items by reading it by its id when
// the working set lacks it. Every request to the door is counted: a link to
// a finished item, and an item that finishes while it is open, read one item
// by its id at each refresh, never the finished rows, and nothing when
// nothing changed.

const AT = "2026-11-18T09:00:00Z";
const FINISHED = new Set(["completed", "cancelled", "failed"]);
const item = (id: string, title: string, status = "open"): WorkGraphWireItem =>
  ({ id, title, status, revision: 1, created_at: AT, updated_at: AT });
const parent = (child: string, of: string): WorkGraphWireEdge => ({ kind: "parent", from_id: child, to_id: of });

const SHIP = item("ship", "Ship the release", "in_progress");
const BUILD = item("build", "Build the binaries", "in_progress");
const TAG = item("tag", "Tag the commit");
const NOTES = item("notes", "Write the notes", "completed");

type Request = { kind: "items" | "finished rows" | "count" | "by id"; id?: string };

/// The ledger behind a door that answers as the runtime does, counting
/// every request.
function ledgerDoor(initial: WorkGraphWireItem[]) {
  const state = { items: initial };
  const requests: Request[] = [];
  const snapshot = async (params: { include_terminal?: boolean; limit: number; statuses?: string[] }): Promise<WorkGraphSnapshotResult> => {
    requests.push({ kind: params.limit === 0 ? "count" : params.include_terminal ? "finished rows" : "items" });
    const matching = state.items.filter((entry) => (
      (params.include_terminal === true || !FINISHED.has(entry.status || "open"))
      && (!params.statuses || params.statuses.includes(entry.status || "open"))
    ));
    const page = matching.slice(0, params.limit);
    const ids = new Set(page.map((entry) => entry.id));
    return {
      captured_at: new Date(Date.parse(AT) + requests.length * 1000).toISOString(),
      items: page,
      edges: page.filter((entry) => entry.id !== "ship" && ids.has("ship")).map((entry) => parent(entry.id as string, "ship")),
      attention: [],
      ready_item_ids: page.filter((entry) => entry.status === "open").map((entry) => entry.id as string),
      total_items: matching.length,
      truncated: page.length < matching.length,
    };
  };
  const byId = async (id: string) => {
    requests.push({ kind: "by id", id });
    return state.items.find((entry) => entry.id === id) ?? null;
  };
  return { state, requests, snapshot, byId };
}

interface Probe {
  wants: boolean[];
  /// Follow a link to an item.
  raise: (id: string) => void;
  /// The ledger changed: a signal's refresh.
  signal: () => void;
}

/// A host that reads as the Console app does.
function Host({ door, probe }: { door: ReturnType<typeof ledgerDoor>; probe: Probe }): React.JSX.Element {
  const source = useNavigationFocusSource();
  probe.raise = (id) => source.focus("work-item", id);
  const wish = React.useRef(false);
  const asked = React.useRef(false);
  const kept = React.useRef<string | null>(null);
  const held = React.useRef(new Set<string>());
  const memory = React.useRef<WorkGraphPanelReadMemory | null>(null);
  const [data, setData] = React.useState<WorkGraphPanelData>({
    items: [], edges: [], attention: [], events: [], capturedAt: null,
    finishedHeld: false, finishedCounts: null, activity: { state: "unread", cut: false, readAt: null },
    unavailable: false, denied: false, error: null,
  });
  const refresh = React.useCallback(async () => {
    asked.current = wish.current;
    const read = await readWorkGraphPanel(door.snapshot, {
      limit: 1000,
      finished: wish.current,
      counts: "changed",
      previous: memory.current,
      keep: kept.current ? [kept.current] : [],
      readItem: door.byId,
    });
    memory.current = read.memory;
    held.current = new Set(read.ledger.items.map((entry) => entry.id as string));
    setData((current) => ({
      ...current,
      items: read.ledger.items,
      edges: read.ledger.edges,
      capturedAt: read.ledger.capturedAt,
      readyItemIds: read.ledger.readyItemIds,
      finishedHeld: read.ledger.finishedHeld,
      finishedCounts: read.finishedCounts,
      unreadableItemIds: [...(read.memory.unreadable ?? [])],
    }));
  }, [door]);
  probe.signal = () => { void refresh(); };
  React.useEffect(() => { void refresh(); }, [refresh]);
  const onWantFinished = React.useCallback((want: boolean) => {
    probe.wants.push(want);
    // As the app does: a wish that goes reads nothing, and one that appears
    // reads unless the newest read asked for the finished rows.
    wish.current = want;
    if (want && !asked.current) void refresh();
  }, [probe, refresh]);
  const onKeepItem = React.useCallback((id: string | null) => {
    kept.current = id;
    if (id && !held.current.has(id)) void refresh();
  }, [refresh]);
  return (
    <NavigationFocusProvider value={source.value}>
      <WorkGraphPanel
        data={data}
        canManage={false}
        onRefresh={() => {}}
        onWantFinished={onWantFinished}
        onKeepItem={onKeepItem}
        onReadActivity={() => {}}
      />
    </NavigationFocusProvider>
  );
}

const wait = (ms: number) => act(async () => { await new Promise((resolve) => window.setTimeout(resolve, ms)); });
/// Several short waits: each lets a pending read answer and the panel
/// render it.
const rounds = async (count: number) => { for (let index = 0; index < count; index += 1) await wait(10); };
const newProbe = (): Probe => ({ wants: [], raise: () => {}, signal: () => {} });
const kinds = (requests: Request[]) => requests.map((request) => (request.kind === "by id" ? `by id ${request.id}` : request.kind));

describe("a link to a work item over the working set", () => {
  it("opens a finished item by reading it by its id, and reads nothing more until the ledger changes", async () => {
    const door = ledgerDoor([SHIP, BUILD, TAG, NOTES]);
    const probe = newProbe();
    const view = render(<Host door={door} probe={probe} />);
    await rounds(6);
    // The docking: the working set and the two counts.
    expect(kinds(door.requests)).toEqual(["items", "count", "count"]);
    door.requests.length = 0;

    await act(async () => { probe.raise("notes"); });
    await rounds(10);
    expect(view.getByTestId("workgraph-drawer").textContent).toContain("Write the notes");
    // One refresh for the link: the working set again and the item by its
    // id. No finished row, and no count (the working set did not change).
    expect(kinds(door.requests)).toEqual(["items", "by id notes"]);
    // And then nothing, however long the drawer stays open.
    await rounds(40);
    expect(kinds(door.requests)).toEqual(["items", "by id notes"]);
    expect(probe.wants.every((want) => want === false)).toBe(true);

    // Each refresh a signal owes reads the working set and that one item.
    door.requests.length = 0;
    for (let index = 0; index < 5; index += 1) {
      await act(async () => { probe.signal(); });
      await rounds(3);
    }
    expect(kinds(door.requests)).toEqual(Array.from({ length: 5 }, () => ["items", "by id notes"]).flat());
    expect(view.getByTestId("workgraph-drawer").textContent).toContain("Write the notes");

    // The drawer closed: the item is no longer read.
    fireEvent.click(view.getByRole("button", { name: /close/i }));
    door.requests.length = 0;
    await act(async () => { probe.signal(); });
    await rounds(6);
    expect(kinds(door.requests)).toEqual(["items"]);
    await rounds(30);
    expect(kinds(door.requests)).toEqual(["items"]);
    view.unmount();
  }, 60_000);

  it("keeps an item that a link opened and that finished later, by its id, without a loop", async () => {
    const door = ledgerDoor([SHIP, BUILD, TAG, NOTES]);
    const probe = newProbe();
    const view = render(<Host door={door} probe={probe} />);
    await rounds(6);
    door.requests.length = 0;

    // The link names an open item: the working set holds it, nothing is read.
    await act(async () => { probe.raise("tag"); });
    await rounds(10);
    expect(view.getByTestId("workgraph-drawer").textContent).toContain("Tag the commit");
    expect(kinds(door.requests)).toEqual([]);

    // The item is completed while its drawer is open.
    door.state.items = [SHIP, BUILD, { ...TAG, status: "completed", revision: 2 }, NOTES];
    await act(async () => { probe.signal(); });
    await rounds(10);
    // One refresh: the working set (it lost an item, so the finished items
    // are counted again) and the open item by its id.
    expect(kinds(door.requests)).toEqual(["items", "count", "count", "by id tag"]);
    const drawer = view.getByTestId("workgraph-drawer").textContent ?? "";
    expect(drawer).toContain("Tag the commit");
    expect(drawer).toContain("Completed");
    // Nothing more is read while nothing changes.
    await rounds(40);
    expect(kinds(door.requests)).toEqual(["items", "count", "count", "by id tag"]);
    expect(probe.wants.every((want) => want === false)).toBe(true);
    view.unmount();
  }, 60_000);

  it("lets go of an item the runtime does not hold, after one read by its id", async () => {
    const door = ledgerDoor([SHIP, BUILD, TAG, NOTES]);
    const probe = newProbe();
    const view = render(<Host door={door} probe={probe} />);
    await rounds(6);
    door.requests.length = 0;

    await act(async () => { probe.raise("gone"); });
    await rounds(10);
    expect(view.queryByTestId("workgraph-drawer")).toBeNull();
    expect(kinds(door.requests)).toEqual(["items", "by id gone"]);
    // The pane let go of it: a later refresh does not ask for it again.
    door.requests.length = 0;
    await act(async () => { probe.signal(); });
    await rounds(10);
    expect(kinds(door.requests)).toEqual(["items"]);
    view.unmount();
  }, 60_000);
});
