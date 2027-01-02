import React from "react";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { workQueue, queueOrder } from "../lib/workgraph-queue";
import type { WorkDisposition } from "../lib/workgraph-disposition";
import { readWorkGraphWorkingSet } from "../lib/workgraph-read";
import type { WorkGraphWireEvent, WorkGraphWireItem } from "../types";
import { WorkGraphPanel, __workGraphPanelTest, type WorkGraphPanelData } from "./WorkGraphPanel";
import { WorkGraphQueue } from "./WorkGraphQueue";

afterEach(() => { cleanup(); __workGraphPanelTest.resetPageMemory(); });
const keys = { realm_id: "main", namespace: "team" };
const at = (min: number) => new Date(Date.UTC(2026, 8, 14, 11, min)).toISOString();
const party = (id: string, kind = "agent") => ({ key: { kind, id }, display_name: "Reviewer" });
function item(id: string, changes: Partial<WorkGraphWireItem> = {}): WorkGraphWireItem {
  return { ...keys, id, title: id, revision: 3, status: "open", priority: "medium",
    created_at: at(0), updated_at: at(28), ...changes };
}
function claim(id: string, until?: string) {
  return { owner: party(id), claimed_at: at(1), lease_expires_at: until };
}
function data(items: WorkGraphWireItem[], changes: Partial<WorkGraphPanelData> = {}): WorkGraphPanelData {
  return { items, edges: [], events: [], attention: [], readyItemIds: [], capturedAt: at(30),
    unavailable: false, error: null, denied: false, liveComplete: true, ...changes };
}
function evidence(row: WorkGraphWireItem, minute: number): WorkGraphWireEvent {
  return { ...keys, at: at(minute), kind: "evidence_added", item_id: row.id, payload: { item: { ...row, revision: 2 } } };
}
function op(id: string, extra: WorkGraphWireItem["operational"] = {}): WorkGraphWireItem["operational"] {
  return { work_ref: { ...keys, item_id: id }, revision: 3, state: "unknown", claim: "unclaimed",
    ready: false, waiting_on: [], ...extra };
}

describe("operational queue", () => {
  it("defers graph bindings in Queue and resolves the latest snapshot on opening Outline", () => {
    let reads = 0;
    const snapshot = (goal: string) => data([item(goal), item("child", { status: "blocked" })], {
      operational: true, finishedHeld: false,
      edges: [{ kind: "blocks", from_id: goal, to_id: "child" }],
      readyItemIds: [goal],
      attention: [{ binding_id: "agent", get work_ref() { reads++; return { item_id: goal }; } }],
    });
    const panel = (state: WorkGraphPanelData) => <WorkGraphPanel data={state} canManage={false} onRefresh={vi.fn()} />;
    const view = render(panel(snapshot("original")));
    expect(view.getByTestId("workgraph-summary").textContent).toContain("1 blocked");
    const next = snapshot("current");
    view.rerender(panel(next));
    view.rerender(panel({ ...next, finishedCounts: { total: 7, failed: 3 } }));
    expect(view.getByTestId("workgraph-summary").textContent).toContain("9 items");
    expect(view.getByTestId("workgraph-summary").textContent).toContain("3 failed");
    expect(view.getByTestId("workgraph-queue-item:current")).toBeTruthy();
    expect(reads).toBe(0);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    expect(reads).toBeGreaterThan(0);
    expect(view.getByTestId("workgraph-goal-open:current")).toBeTruthy();
    expect(view.queryByTestId("workgraph-goal-open:original")).toBeNull();
  });

  it("keeps large holder lists bounded and lets the keyboard reach and clear a holder after refresh", () => {
    const items = Array.from({ length: 1000 }, (_, i) => item("row-" + i, {
      status: "in_progress", claim: { ...claim("agent-" + i),
        owner: { ...party("agent-" + i), display_name: "Worker " + i } },
    }));
    const queue = (rows: WorkGraphWireItem[]) => <WorkGraphQueue data={data(rows)} scope="current"
      onScope={vi.fn()} onRefresh={vi.fn()} />;
    const page = render(queue(items));
    expect(page.queryByLabelText("Holder")?.querySelectorAll("option").length ?? 0).toBeLessThan(20);
    fireEvent.click(page.getByRole("button", { name: "Next queue items" }));
    const trigger = page.getByRole("button", { name: "Filter by holder" });
    fireEvent.click(trigger);
    const search = () => page.getByRole("combobox", { name: "Search holders" });
    const options = page.getByRole("listbox").querySelectorAll('[role="option"]');
    expect(options.length).toBeLessThan(80);
    expect(options[0].getAttribute("aria-setsize")).toBe("1001");
    fireEvent.change(search(), { target: { value: "worker 999" } });
    fireEvent.keyDown(search(), { key: "Enter" });
    expect(document.activeElement).toBe(trigger);
    expect(page.getAllByTestId(/^workgraph-queue-item:/).map(el => el.dataset.testid))
      .toEqual(["workgraph-queue-item:row-999"]);
    page.rerender(queue(items.slice(0, -1)));
    expect(trigger.textContent).toContain("Unavailable");
    expect(page.queryAllByTestId(/^workgraph-queue-item:/)).toHaveLength(0);
    fireEvent.click(trigger);
    fireEvent.keyDown(search(), { key: "Home" });
    fireEvent.keyDown(search(), { key: "Enter" });
    expect(page.getAllByTestId(/^workgraph-queue-item:/)).toHaveLength(30);
    expect(page.getByTestId("workgraph-queue-item:row-0")).toBeTruthy();
  });

  it("builds search text once per row when needed and replaces it on a fresh snapshot", () => {
    const items = Array.from({ length: 1000 }, (_, i) => item("row-" + i));
    let reads = 0;
    for (const row of items) Object.defineProperty(row, "labels", { get() { reads++; return ["audit"]; } });
    const queue = (rows: WorkGraphWireItem[]) => <WorkGraphQueue data={data(rows)} scope="current"
      onScope={vi.fn()} onRefresh={vi.fn()} />;
    const page = render(queue(items));
    const search = (value: string) => fireEvent.change(page.getByTestId("workgraph-queue-search"), { target: { value } });
    reads = 0;
    search("audit z");
    expect(reads).toBe(items.length);
    reads = 0;
    search("audit ze");
    search("audit zebra");
    expect(reads).toBe(0);
    expect(page.queryAllByTestId(/^workgraph-queue-item:/)).toHaveLength(0);
    page.rerender(queue([item("row-999", { labels: ["audit", "zebra"] })]));
    expect(page.getByTestId("workgraph-queue-item:row-999")).toBeTruthy();
  });

  it("separates a manual block from prerequisite waits and only reclaims a server-ready expired lease", () => {
    const rows = [
      item("paused", { status: "blocked", operational: op("paused", { state: "waiting",
        waiting_on: [{ kind: "blocked" }, { kind: "unresolved_blocker", item_id: "prior" }] }) }),
      item("prior", { status: "in_progress", claim: claim("agent", at(29)),
        operational: op("prior", { state: "ready", ready: true, claim: "expired" }) }),
      item("deferred", { status: "in_progress", claim: claim("agent", at(29)), snoozed_until: at(35) }),
      item("open-wait", { snoozed_until: at(35) }),
    ];
    const onClaim = vi.fn(), onUnblock = vi.fn();
    const panel = (canManage: boolean, readyItemIds: string[] | null) => <WorkGraphPanel
      data={data(rows, { readyItemIds })} canManage={canManage} onClaim={onClaim} onUnblock={onUnblock} onRefresh={vi.fn()} />;
    const page = render(panel(true, ["prior"]));
    fireEvent.click(page.getByTestId("workgraph-view-toggle:queue"));
    expect(page.getByTestId("workgraph-queue-item:paused").textContent).toMatch(/Manually blocked.*Needs prior/);
    fireEvent.click(page.getByTestId("workgraph-panel-action:paused:unblock"));
    expect(onUnblock).toHaveBeenCalledWith({ itemId: "paused", namespace: "team", revision: 3 });
    expect(onClaim).not.toHaveBeenCalled();
    fireEvent.click(page.getByTestId("workgraph-panel-action:prior:claim"));
    expect(onClaim).toHaveBeenCalledWith({ itemId: "prior", namespace: "team", revision: 3 });
    fireEvent.click(page.getByTestId("workgraph-view-toggle:tree"));
    expect(page.getByTestId("workgraph-panel-action:prior:claim").textContent).toBe("Reclaim");
    expect(page.queryByTestId("workgraph-panel-action:deferred:claim")).toBeNull();
    expect(page.queryByTestId("workgraph-panel-action:open-wait:claim")).toBeNull();
    page.rerender(panel(true, null));
    expect(page.queryByTestId("workgraph-panel-action:prior:claim")).toBeNull();
    page.rerender(panel(false, ["prior"]));
    expect(page.queryByTestId("workgraph-panel-action:paused:unblock")).toBeNull();
    expect(page.queryByTestId("workgraph-panel-action:prior:claim")).toBeNull();
  });

  it("compares leases with the capture time and never treats an assignment, heartbeat or receipt as activity", () => {
    const cases = [
      item("unknown", { status: "in_progress", owner: party("a") }),
      item("expired", { status: "in_progress", claim: claim("a", at(30)) }),
      item("legacy", { status: "in_progress", claim: claim("a") }),
      item("held", { status: "in_progress", claim: claim("b", at(31)), owner: party("assigned") }),
      item("broken", { status: "in_progress", claim: claim("a", "invalid") }),
    ];
    const { rows } = workQueue(data(cases, { readyItemIds: ["expired"], events:
      ["claimed", "updated", "execution_bound", "execution_transitioned", "readiness_observed", "heartbeat", "receipt"]
        .map(kind => ({ ...evidence(cases[3], 20), kind })) }))!;
    expect(rows.map(row => row.scopes)).toEqual([
      ["current"], ["current", "ready", "stale"], ["current", "indefinite", "held"], ["current", "held"], ["current"],
    ]);
    expect(rows.map(row => row.lease)).toEqual(["none", "expired", "indefinite", "held", "unknown"]);
    expect(rows[1].reason).toMatch(/Ready to reclaim/);
    expect(rows[3].assigned?.key).not.toBe(rows[3].holder?.key);
    expect(rows.every(row => !row.evidenceAt)).toBe(true);
    expect(workQueue(data([cases[1]], { readyItemIds: null }))!.rows[0].state).toBe("Unknown");
  });

  it("shows scoped causes and deferrals and does not copy a name from another namespace or an outside row", () => {
    const items = [
      item("wait"), item("blocked", { status: "blocked" }), item("later", { snoozed_until: at(36), not_before: at(44) }),
      item("hidden"), item("outside"), item("open", { finish_by: at(56) }),
      item("fail", { status: "failed" }), item("outside-source"), item("foreign", { namespace: "other", title: "Private" }),
      item("goal"), item("child"),
    ];
    const edges = [["fail", "wait"], ["outside-source", "outside"], ["foreign", "hidden"], ["child", "goal"]]
      .map(([from_id, to_id]) => ({ ...keys, from_id, to_id, kind: from_id === "child" ? "parent" : "blocks" }));
    const result = workQueue(data(items, { edges, outsideSnapshotIds: ["outside-source"], readyItemIds: ["open"] }))!;
    const byId = new Map(result.rows.map(row => [row.id, row]));
    expect(byId.get("wait")?.reason).toMatch(/Needs fail · Failed/);
    expect(byId.get("goal")?.reason).toContain("Unfinished child");
    expect(byId.get("later")?.state).toBe("Deferred");
    expect(byId.get("hidden")?.state).toBe("Unknown");
    expect(byId.get("outside")?.state).toBe("Unknown");
    expect(byId.has("outside-source")).toBe(false);
    expect(byId.get("open")?.state).toBe("Ready");
    expect(result.rows.filter(row => row.scopes.includes("waiting")).map(row => row.id))
      .toEqual(["wait", "blocked", "later", "goal"]);
  });

  it("orders tied work across pages without parsing creation dates in the comparator", () => {
    let reads = 0;
    const items = Array.from({ length: 1560 }, (_, index) => {
      const row = item("row-" + index);
      const stamp = at((index * 431) % 29);
      Object.defineProperty(row, "created_at", { get() { reads++; return stamp; } });
      return row;
    });
    const rows = workQueue(data(items, { readyItemIds: items.map(row => row.id!) }))!.rows;
    reads = 0;
    rows.sort(queueOrder);
    expect(reads).toBe(0);
    expect(rows.map(row => row.id)).toEqual(items.sort((a, b) =>
      Date.parse(a.created_at!) - Date.parse(b.created_at!) || a.id!.localeCompare(b.id!)).map(row => row.id));
    const unknown = workQueue(data([item("b", { created_at: "bad" }), item("a", { created_at: undefined })]))!;
    expect(unknown.rows.sort(queueOrder).map(row => row.id)).toEqual(["a", "b"]);
  });

  it("keeps queue rows for count-only updates but rechecks readiness, revision and access", () => {
    const task = item("goal");
    let reads = 0;
    Object.defineProperty(task, "created_at", { get() { reads++; return at(0); } });
    const snapshot = data([task, item("dependency")], { readyItemIds: ["goal"], finishedHeld: false });
    const panel = (changes: Partial<WorkGraphPanelData>) => <WorkGraphQueue
      data={{ ...snapshot, ...changes }} scope="current" onScope={vi.fn()} onRefresh={vi.fn()} />;
    const page = render(panel({}));
    const row = () => page.getByTestId("workgraph-queue-item:goal");
    expect(row()).toHaveTextContent("Ready to claim");
    expect(reads).toBeGreaterThan(0);
    reads = 0;
    page.rerender(panel({ refreshing: true, finishedCounts: { total: 81, failed: 4 } }));
    expect(page.getByTestId("workgraph-queue:history")).toHaveTextContent("81");
    expect(reads).toBe(0);
    page.rerender(panel({ edges: [{ ...keys, from_id: "dependency", to_id: "goal", kind: "blocks" }] }));
    expect(row()).toHaveTextContent("Needs dependency");
    page.rerender(panel({ readyItemIds: [] }));
    expect(row()).toHaveTextContent("Unknown");
    page.rerender(panel({ items: [item("goal", { title: "Updated", revision: 4 })] }));
    expect(row()).toHaveTextContent("Updated");
    expect(row()).toHaveTextContent("revision 4");
    for (const changes of [{ unreadableItemIds: ["goal"] }, { outsideSnapshotIds: ["goal"] },
      { denied: true }, { unavailable: true }, { error: "failed" }, { moved: true }]) {
      page.rerender(panel({}));
      expect(row()).toHaveTextContent("Ready to claim");
      page.rerender(panel(changes));
      expect(page.queryByTestId("workgraph-queue-item:goal")).toBeNull();
    }
  });

  it("orders ready work by priority then visible evidence, excluding unrelated or inaccessible events and updates", () => {
    const ref = { kind: "check", id: "result" };
    const a = item("a", { evidence_refs: [ref], updated_at: at(29) });
    const b = item("b", { evidence_refs: [ref] });
    const c = item("c", { priority: "high" });
    const d = item("d", { priority: "high", status: "blocked" });
    const events = [evidence(a, 7), evidence(b, 14), { ...evidence(a, 26), kind: "updated" },
      { ...evidence(a, 24), namespace: "other" }, evidence({ ...a, realm_id: "other" }, 25),
      evidence({ ...a, evidence_refs: [{ ...ref, id: "removed" }] }, 23), { ...evidence(b, 22), item_id: "a" },
      { ...evidence(a, 27), payload: { item: { ...a, revision: 4 } } }, evidence(a, 50)];
    const snapshot = data([a, b, c, d], { events, readyItemIds: ["a", "b", "c"] });
    const rows = workQueue(snapshot)!.rows.sort(queueOrder);
    expect(rows.map(row => row.id)).toEqual(["c", "b", "a", "d"]);
    expect(rows[2].evidenceAt).toBe(Date.parse(at(7)));
    const failed = workQueue({ ...snapshot, activity: { state: "failed", cut: false, readAt: null } })!;
    expect(failed.rows.every(row => row.evidenceAt === undefined)).toBe(true);
    for (const over of [{ denied: true }, { unavailable: true }, { moved: true }, { error: "failed" }, { capturedAt: null }]) {
      expect(workQueue({ ...snapshot, ...over })).toBeNull();
    }
    expect(workQueue(data([a, a, b], { unreadableItemIds: ["b"] }))?.rows).toEqual([]);
  });

  it("requests scoped activity only on demand and loses evidence timing when the read fails", () => {
    const row = item("check", { evidence_refs: [{ kind: "file", id: "ref" }] });
    const snapshot = data([row], { events: [evidence(row, 10), { ...evidence(row, 25), kind: "claimed" }] });
    const onReadActivity = vi.fn();
    const panel = (state: "read" | "failed" | "unread" | "reading") => (
      <WorkGraphPanel data={{ ...snapshot, activity: { state, readAt: null, cut: false } }}
        onReadActivity={onReadActivity} canManage={false} onRefresh={vi.fn()} />
    );
    const page = render(panel("unread"));
    fireEvent.click(page.getByTestId("workgraph-view-toggle:queue"));
    const text = () => page.getByTestId("workgraph-queue-item:check").textContent;
    expect(text()).toContain("Time unknown");
    expect(onReadActivity).not.toHaveBeenCalled();
    fireEvent.click(page.getByTestId("workgraph-queue-activity"));
    expect(onReadActivity).toHaveBeenCalledOnce();
    page.rerender(panel("reading"));
    expect(page.getByTestId("workgraph-queue-activity").hasAttribute("disabled")).toBe(true);
    page.rerender(panel("read"));
    expect(text()).not.toContain("Time unknown");
    expect(text()).toContain("Substantive progress · Unknown");
    page.rerender(panel("failed"));
    expect(text()).toContain("Time unknown");
    expect(onReadActivity).toHaveBeenCalledOnce();
  });

  it("keeps a large set paged, protects distinct principal keys and uses the existing history request only on demand", () => {
    const items = Array.from({ length: 160 }, (_, index) => item("row-" + index, {
      status: "in_progress", claim: { ...claim("unused", index < 48 ? undefined : at(55)),
        owner: party("person-" + index % 8, index % 16 < 8 ? "agent" : "principal") },
    }));
    const snapshot = data([...items, item("shipment", { labels: ["release:weekly"], priority: "high" }),
      item("release in title", { labels: ["pre-release"] })], {
      readyItemIds: ["shipment"], finishedHeld: false, finishedCounts: { total: 530, failed: 1 },
      activity: { state: "unread", cut: false, readAt: null },
    });
    const rows = workQueue(snapshot)!.rows.slice(0, items.length);
    expect(new Set(rows.map(row => row.holder?.key)).size).toBe(16);
    expect(new Set(rows.map(row => row.holder?.name)).size).toBe(16);
    const onWantFinished = vi.fn(), onReadActivity = vi.fn(), onClaim = vi.fn();
    const props = { onWantFinished, onReadActivity, onClaim, canManage: true, onRefresh: vi.fn() };
    const page = render(<WorkGraphPanel data={snapshot} {...props} />);
    fireEvent.click(page.getByTestId("workgraph-view-toggle:queue"));
    const choose = (scope: string) => fireEvent.click(page.getByTestId("workgraph-queue:" + scope));
    expect(page.getByTestId("workgraph-queue:current").getAttribute("aria-pressed")).toBe("true");
    expect(page.getByTestId("workgraph-queue:held").textContent).toContain("160");
    expect(page.getByTestId("workgraph-queue:active").textContent).toContain("0");
    expect(page.getByTestId("workgraph-queue:indefinite").textContent).toContain("48");
    expect(page.getByTestId("workgraph-queue:history").textContent).toContain("530");
    expect(page.getAllByTestId(/^workgraph-queue-item:/)).toHaveLength(30);
    expect(page.getAllByTestId(/^workgraph-queue-item:/)[0].textContent).toContain("shipment");
    fireEvent.click(page.getByRole("button", { name: "Next queue items" }));
    choose("release");
    expect(page.getAllByTestId(/^workgraph-queue-item:/)).toHaveLength(1);
    choose("backlog");
    fireEvent.change(page.getByTestId("workgraph-queue-priority"), { target: { value: "high" } });
    expect(page.getAllByTestId(/^workgraph-queue-item:/)).toHaveLength(1);
    choose("indefinite");
    const first = page.getAllByTestId(/^workgraph-queue-item:/)[0];
    fireEvent.click(first.querySelector("summary")!);
    expect(first.textContent).toContain("Execution · Unknown");
    expect(first.textContent).toContain("no expiry");
    expect(onReadActivity).not.toHaveBeenCalled();
    expect(onClaim).not.toHaveBeenCalled();
    expect(onWantFinished.mock.calls.every(([want]) => !want)).toBe(true);
    choose("history");
    expect(onWantFinished.mock.calls.at(-1)?.[0]).toBe(true);
    expect(page.getByText(/Finished rows are not loaded/)).toBeTruthy();
    const done = [item("old", { status: "completed", terminal_at: at(4) }), item("recent", { status: "failed", terminal_at: at(23) })];
    page.rerender(<WorkGraphPanel data={{ ...snapshot, items: [...items, ...done], finishedHeld: true, truncated: true,
      more: true, total: 690 }} {...props} onReadMore={vi.fn()} />);
    expect(page.getAllByTestId(/^workgraph-queue-item:/).map(el => el.dataset.testid)).toEqual([
      "workgraph-queue-item:recent", "workgraph-queue-item:old",
    ]);
    expect(page.getByTestId("workgraph-load-more")).toBeTruthy();
    choose("current");
    expect(onWantFinished.mock.calls.at(-1)?.[0]).toBe(false);
    page.rerender(<WorkGraphPanel data={{ ...snapshot, denied: true }} {...props} />);
    expect(page.queryByTestId("workgraph-queue")).toBeNull();
    expect(page.container.textContent).not.toContain("Reviewer");
  });
});

describe("operational snapshots", () => {
  it("uses the runtime's ready verdict, priority and progress to show next work after a fresh read", () => {
    function reclaimable(id: string, priority: string, atMinute: number) {
      return item(id, { priority, status: "in_progress", claim: claim("old", at(27)),
        operational: op(id, { state: "ready", ready: true, claim: "expired", progress_at: at(atMinute) }) });
    }
    const older = reclaimable("older", "high", 3);
    const recent = reclaimable("recent", "high", 13);
    const latest = reclaimable("latest", "low", 25);
    const busy = item("running", { priority: "high", operational: op("running", { state: "executing", ready: true,
      running: { mob_id: "m", flow_id: "check", run_id: "one", observed_at: at(30) } }) });
    const pending = item("pending", { priority: "high", operational: op("pending", { state: "queued", ready: true,
      queued: { mob_id: "m", flow_id: "check", run_id: "two", observed_at: at(31) } }) });
    const snapshot = data([older, recent, latest, busy, pending], { operational: true,
      readyItemIds: ["older", "recent", "latest", "running", "pending"] });
    const view = (data: WorkGraphPanelData) => <WorkGraphPanel data={data} canManage={false} onRefresh={vi.fn()} />;
    const page = render(view(snapshot));
    expect(page.getByText("Next ready in this snapshot · recent")).toBeTruthy();
    expect(page.getByTestId("workgraph-queue:active").textContent).toContain("1");
    expect(page.getByTestId("workgraph-queue:queued").textContent).toContain("1");
    expect(page.getByTestId("workgraph-queue-item:pending").textContent).toContain("Queued flow · m / check / two");
    expect(page.getByTestId("workgraph-queue-item:pending").textContent).toContain("Execution · Unknown");
    expect(page.getByTestId("workgraph-queue:ready").textContent).toContain("3");
    page.rerender(view({ ...snapshot, items: [older, latest, busy] }));
    expect(page.getByText("Next ready in this snapshot · older")).toBeTruthy();
    const unclaimed = item("unclaimed", { priority: "high",
      operational: op("unclaimed", { state: "ready", ready: true, progress_at: at(22) }) });
    page.rerender(view({ ...snapshot, items: [older, recent, latest, unclaimed] }));
    expect(page.getByText("Next ready in this snapshot · unclaimed")).toBeTruthy();
    expect(page.getByTestId("workgraph-queue-item:unclaimed").textContent).not.toContain("Stale");
  });

  it("lands in Queue with 138 claims, 58 indefinite claims and 12 keys verified as seven distinct holders", async () => {
    const items = Array.from({ length: 138 }, (_, i) => {
      const id = "job-" + i;
      const slot = i % 12;
      const agent = slot < 7 ? "agent-" + slot : "agent-" + (slot - 7);
      return item(id, {
        status: "in_progress",
        claim: { ...claim(agent, i < 58 ? undefined : at(35)),
          owner: slot < 7 ? party(agent) : party("alias-" + slot, "session") },
        operational: op(id, { claim: i < 58 ? "indefinite" : "leased", display_holder: party(agent).key,
          progress_at: i < 3 ? at(i + 10) : undefined, stale: i === 7 }),
      });
    });
    const live = await readWorkGraphWorkingSet(async () => ({
      ...keys, captured_at: at(30), operational: true, supports_disposition: true, items, truncated: false,
    }), 500);
    expect(live.supportsDisposition).toBe(true);
    const snapshot = data(items, live);
    const { rows } = workQueue(snapshot)!;
    expect(new Set(rows.map(row => row.holder?.key)).size).toBe(7);
    expect(new Set(rows.map(row => row.originalHolder?.key)).size).toBe(12);
    expect(rows.filter(r => r.state === "Unknown")).toHaveLength(138);
    const page = render(<WorkGraphPanel data={snapshot} canManage={false} onRefresh={vi.fn()} />);
    expect(page.getByTestId("workgraph-queue").textContent).toContain("7 holders across 12 claim keys");
    expect(page.getByTestId("workgraph-queue:held").textContent).toContain("138");
    expect(page.getByTestId("workgraph-queue:indefinite").textContent).toContain("58");
    expect(page.getByTestId("workgraph-queue:active").textContent).toContain("0");
    expect(page.getAllByTestId(/^workgraph-queue-item/).slice(0, 4).map(el => el.dataset.testid))
      .toEqual([7, 2, 1, 0].map(i => "workgraph-queue-item:job-" + i));
    const holder = page.getByLabelText("Holder") as HTMLSelectElement;
    expect(holder.options).toHaveLength(8);
    fireEvent.change(holder, { target: { value: rows[0].holder!.key } });
    expect(page.getByTestId("workgraph-queue-item:job-0")).toBeTruthy();
    expect(page.getByTestId("workgraph-queue-item:job-7")).toBeTruthy();
    expect(page.queryByTestId("workgraph-queue-item:job-1")).toBeNull();
    fireEvent.click(page.getByTestId("workgraph-queue:stale"));
    expect(page.getAllByTestId(/^workgraph-queue-item/)).toHaveLength(1);
    const stale = page.getByTestId("workgraph-queue-item:job-7");
    expect(stale.textContent).toContain("Verified member · agent-0");
    expect(stale.textContent).toContain("Claim key · session · alias-7");
    fireEvent.click(page.getByTestId("workgraph-view-toggle:tree"));
    expect(page.queryByTestId("workgraph-queue")).toBeNull();
  });

  it("limits execution, wait reasons, aliases and progress to revision-bound observations", () => {
    const run = { mob_id: "team", flow_id: "review", run_id: "flow-run", observed_at: at(31) };
    const cases = [
      item("live", { operational: op("live", { state: "executing", running: run }) }),
      ...[ { revision: 2 }, { work_ref: { ...keys, item_id: "live", namespace: "elsewhere" } },
        { running: undefined }, { running: { ...run, run_id: "" } } ].map((bad, index) =>
        item("bad-" + index, { operational: op("bad-" + index, { state: "executing", running: run, ...bad }) })),
      item("deferred", { operational: op("deferred", { state: "deferred", waiting_on: [{ kind: "snoozed_until", at: at(42) }] }) }),
      item("waiting", { operational: op("waiting", { state: "waiting", waiting_on: [
        { kind: "unresolved_blocker", item_id: "hidden" }, { kind: "child_join" }, { kind: "not_before", at: at(38) },
      ] }) }),
      item("hidden", { title: "Other tenant", namespace: "elsewhere" }),
      item("first", { status: "in_progress", claim: { ...claim("agent"), owner: party("person", "principal") },
        operational: op("first", { claim: "indefinite", display_holder: party("person").key, progress_at: at(0) }) }),
      item("second", { status: "in_progress", claim: claim("person"), operational: op("second", { claim: "indefinite" }) }),
    ];
    const { rows } = workQueue(data(cases, { operational: true }))!;
    expect(rows.filter(row => row.scopes.includes("active")).map(row => row.run)).toEqual([run]);
    expect(rows.slice(1, 5).every(row => row.state === "Unknown")).toBe(true);
    expect(rows[5].reason).toContain("Snoozed");
    expect(rows[6].reason).toContain("Review required child outcomes");
    expect(rows[6].reason).toContain("Recheck after");
    expect(rows[6].reason).not.toContain("Other tenant");
    expect(rows[8].holder?.key).not.toBe(rows[9].holder?.key);
    expect(rows[8].progressAt).toBeUndefined();
  });
});

describe("group review", () => {
  const principal = "person";
  const receipt = (request: WorkDisposition) => ({ ...request, realm_id: keys.realm_id, at: at(33),
    actor: { kind: "principal", id: principal }, items: request.items.map(pin => ({ ...pin, revision: pin.expected_revision + 1 })) });
  const snapshot = data([item("one"), item("two"), item("keep"), item("outside", { namespace: "private" }),
    item("missing", { revision: undefined })], { operational: true, supportsDisposition: true });
  it("pages and searches all group receipts independently of the history rows", () => {
    const rows = Array.from({ length: 500 }, (_, i) => {
      const id = "archived-" + i;
      const record = { ...keys, key: "request-" + i, actor: { kind: "principal", id: principal },
        action: "cancel", at: at(10), items: [{ id, expected_revision: 2, revision: 3 }], reason: "Review " + i };
      return item(id, { status: "cancelled", operational: op(id, { state: "terminal", dispositions: [record] }) });
    });
    const queue = (observer: string) => <WorkGraphQueue data={data(rows, { supportsDisposition: true })}
      observer={observer} scope="history" onScope={vi.fn()} onRefresh={vi.fn()} />;
    const page = render(queue(principal));
    const history = page.getAllByTestId("workgraph-group-history")[0];
    expect(history.querySelectorAll("summary")).toHaveLength(8);
    fireEvent.click(page.getByRole("button", { name: "Next group actions" }));
    expect(history.textContent).toContain("request-8");
    const search = page.getByRole("searchbox", { name: "Search group actions" });
    fireEvent.change(search, { target: { value: "archived-499" } });
    expect(history.querySelectorAll("summary")).toHaveLength(1);
    expect(history.textContent).toContain("request-499");
    expect(page.getAllByTestId(/^workgraph-queue-item:/)).toHaveLength(30);
    page.rerender(queue("other"));
    expect(page.queryByTestId("workgraph-group-history")).toBeNull();
    expect(page.queryByDisplayValue("archived-499")).toBeNull();
  });

  it("shows the operator's historical receipts on current and finished rows without inferring a group from a link", () => {
    const retained = { id: "keep", expected_revision: 2 };
    const group = { ...keys, key: "one", actor: { kind: "principal", id: principal }, action: "consolidate",
      at: at(12), items: [{ id: "one", expected_revision: 1, revision: 1 }], retained, reason: "Shared review" };
    const replaced = { ...group, key: "two", action: "supersede", at: at(18),
      items: [{ id: "two", expected_revision: 2, revision: 3 }], reason: "Replacement ready" };
    const rows = [
      item("one", { operational: op("one", { dispositions: [group] }) }),
      item("keep", { operational: op("keep", { dispositions: [replaced, group] }) }),
      item("two", { status: "cancelled", operational: op("two", { state: "terminal", dispositions: [replaced] }) }),
      item("link"),
    ];
    const props = { canManage: false, onRefresh: vi.fn() };
    const panel = (observer?: string, changes: Partial<WorkGraphPanelData> = {}) =>
      <WorkGraphPanel {...props} observer={observer} data={data(rows, { operational: true, supportsDisposition: true,
        edges: [{ ...keys, kind: "related", from_id: "keep", to_id: "link" }], ...changes })} />;
    const page = render(panel(principal));
    const shown = (id: string) => page.getByTestId("workgraph-queue-item:" + id).textContent;
    expect(shown("link")).not.toContain("Consolidation");
    expect(shown("one")).toContain("Source item · Shared review");
    expect(shown("keep")).toContain("Retained item · Replacement ready");
    fireEvent.click(page.getByTestId("workgraph-queue:history"));
    expect(shown("two")).toContain("Source · two · cancelled · revision 2 → 3");
    const history = page.getAllByTestId("workgraph-group-history")[0];
    expect(history.querySelectorAll("summary")).toHaveLength(2);
    expect(history.querySelector("summary")?.textContent).toMatch(/Supersession/);
    expect(history.textContent).toContain("Shared review");
    page.rerender(panel(principal, { supportsDisposition: false }));
    expect(page.queryByTestId("workgraph-group-history")).toBeNull();
    page.rerender(panel(principal, { unreadableItemIds: ["keep"] }));
    expect(page.queryByText(/Shared review/)).toBeNull();
    expect(page.queryByText(/Replacement ready/)).toBeNull();
    for (const who of [undefined, "other"]) {
      page.rerender(panel(who));
      expect(page.queryByTestId("workgraph-group-history")).toBeNull();
    }
    const invalid = [{ ...group, namespace: "other" }, { ...group, at: at(33) },
      { ...group, action: "cancel" }, { ...group, actor: { kind: "session", id: principal } },
      { ...group, items: [{ id: "one", expected_revision: 8, revision: 8 }] },
      { ...group, items: [{ id: "another", expected_revision: 1, revision: 1 }] }];
    page.rerender(panel(principal, { items: [item("one", { operational: op("one", { dispositions: invalid }) })] }));
    expect(page.queryByTestId("workgraph-group-history")).toBeNull();
  });

  const setup = (send = vi.fn(async (request: WorkDisposition): Promise<unknown> => receipt(request))) => {
    const refresh = vi.fn();
    const panel = (changes: Partial<WorkGraphPanelData> = {}, canManage = true) =>
      <WorkGraphPanel data={{ ...snapshot, ...changes }} canManage={canManage} disposition={{ principal, send }} onRefresh={refresh} />;
    const page = render(panel());
    const click = (text: string) => fireEvent.click(page.getByRole("button", { name: text }));
    const change = (label: string, value: string) => fireEvent.change(page.getByLabelText(label), { target: { value } });
    const start = (action = "supersede") => {
      click("Group actions");
      change("Action", action);
      for (const name of ["two", "one", ...(action === "cancel" ? [] : ["keep"])]) fireEvent.click(page.getByLabelText("Select " + name));
      if (action !== "cancel") change("Retain", "keep");
      change("Reason", "Replaced");
    };
    return { page, send, panel, click, change, start, refresh };
  };

  it("gates actions on authority and snapshot support and pins all reviewed revisions", async () => {
    const { page, send, panel, start, click, change, refresh } = setup();
    page.rerender(panel({}, false));
    expect(page.queryByText("Group actions")).toBeNull();
    page.rerender(panel({ supportsDisposition: undefined }));
    expect(page.queryByText("Group actions")).toBeNull();
    page.rerender(panel());
    start();
    expect(page.getByLabelText("Select outside").hasAttribute("disabled")).toBe(true);
    expect(page.getByLabelText("Select missing").hasAttribute("disabled")).toBe(true);
    change("Reason", "é".repeat(257));
    expect(page.getByText("Review group").closest("button")?.disabled).toBe(true);
    change("Reason", "first\u2028second");
    expect(page.getByText("Review group").closest("button")?.disabled).toBe(true);
    change("Reason", "Replaced");
    click("Review group");
    expect(page.container.textContent).toContain("Retain · keep · keep · revision 3");
    expect(send).not.toHaveBeenCalled();
    click("Apply reviewed group");
    await page.findByText(/Group confirmed/);
    expect(send).toHaveBeenCalledExactlyOnceWith({ namespace: keys.namespace, key: expect.any(String), action: "supersede",
      items: [{ id: "two", expected_revision: 3 }, { id: "one", expected_revision: 3 }],
      retained: { id: "keep", expected_revision: 3 }, reason: "Replaced" });
    click("Close and refresh");
    expect(refresh).toHaveBeenCalledOnce();
  });

  it("blocks a changed or missing revision after review", () => {
    const { page, send, panel, start, click } = setup();
    start("consolidate"); click("Review group");
    page.rerender(panel({ items: [item("one"), item("two"), item("keep", { revision: 4 })] }));
    expect(page.getByText("Apply reviewed group").closest("button")?.disabled).toBe(true);
    page.rerender(panel({ unreadableItemIds: ["two"] }));
    expect(page.queryByText(/Source · two/)).toBeNull();
    expect(send).not.toHaveBeenCalled();
  });

  it("replays only on explicit request using the same key and ordered payload after a lost or mismatched reply", async () => {
    const { page, send, start, click } = setup();
    send.mockRejectedValueOnce(new Error("Reply lost"))
      .mockImplementationOnce(async request => ({ ...receipt(request),
        items: request.items.map(pin => ({ ...pin, revision: pin.expected_revision + 2 })) }))
      .mockImplementationOnce(async request => ({ ...receipt(request), actor: { id: "other", kind: "principal" } }));
    start("cancel"); click("Review group"); click("Apply reviewed group");
    await page.findByText(/Outcome unknown/);
    expect(send).toHaveBeenCalledOnce();
    expect(send.mock.calls[0][0]).not.toHaveProperty("retained");
    click("Replay same request");
    await page.findByText(/Outcome unknown/);
    click("Replay same request");
    await page.findByText(/Outcome unknown/);
    click("Replay same request");
    await page.findByText(/Group confirmed/);
    expect(send.mock.calls).toHaveLength(4);
    for (const [request] of send.mock.calls) expect(request).toBe(send.mock.calls[0][0]);
  });

  it("requires fresh review after a revision conflict instead of retrying", async () => {
    const { send, page, start, click } = setup();
    send.mockRejectedValueOnce({ rpcError: { code: -32042 } });
    start(); click("Review group"); click("Apply reviewed group");
    await waitFor(() => expect(page.getByRole("alert").textContent).toMatch(/Revision conflict/));
    expect(page.queryByText("Replay same request")).toBeNull();
    expect(send).toHaveBeenCalledOnce();
  });

  it("does not carry a lost reply into another namespace or principal", async () => {
    const { send, page, panel, start, click } = setup();
    send.mockRejectedValueOnce(new Error("Reply lost"));
    start(); click("Review group"); click("Apply reviewed group");
    await page.findByText(/Outcome unknown/);
    page.rerender(panel({ items: snapshot.items.map(row => ({ ...row, namespace: "new" })) }));
    expect(page.getByText("Replay same request").closest("button")?.disabled).toBe(true);
    page.rerender(<WorkGraphPanel data={snapshot} canManage disposition={{ principal: "another", send }} onRefresh={vi.fn()} />);
    expect(page.queryByText("Replay same request")).toBeNull();
    expect(send).toHaveBeenCalledOnce();
  });
});

describe("operator wait notes", () => {
  const note = { reason: "Waiting for the review", resume_when: "The reviewer signs off" };
  const deferred = item("later", { wait_note: note, snoozed_until: at(55),
    operational: op("later", { state: "deferred", waiting_on: [{ kind: "snoozed_until", at: at(55) }] }) });
  const open = item("open", { finish_by: at(45), labels: ["shipping"], operational: op("open", { state: "ready", ready: true }) });

  it("shows guidance beside a deferral without changing readiness or granting write access", () => {
    const update = vi.fn();
    const view = (canManage: boolean, observer?: string, supportsWaitNote?: boolean) =>
      <WorkGraphPanel data={data([deferred, { ...open, wait_note: note }], { operational: true, supportsWaitNote })}
        canManage={canManage} observer={observer} updateWait={update} onRefresh={vi.fn()} />;
    const page = render(view(false, "person", true));
    const later = page.getByTestId("workgraph-queue-item:later");
    expect(later.querySelector("summary")?.textContent).toContain("Resume when The reviewer signs off");
    expect(later.textContent).toContain("Guidance only");
    const ready = page.getByTestId("workgraph-queue-item:open").querySelector("summary")?.textContent;
    expect(ready).toContain("Ready");
    expect(ready).not.toContain("Waiting for the review");
    for (const props of [view(false, "person", true), view(true, undefined, true), view(true, "person")]) {
      page.rerender(props);
      expect(page.queryByText("Edit wait note")).toBeNull();
    }
    expect(update).not.toHaveBeenCalled();
  });

  it("sets a trimmed note and defers an open item only when explicitly requested", async () => {
    const update = vi.fn(async (change: { snoozed_until?: string }) => ({
      item: { ...open, revision: 4, wait_note: note, snoozed_until: change.snoozed_until },
    }));
    const refresh = vi.fn();
    const view = (rows: WorkGraphWireItem[]) =>
      <WorkGraphPanel data={data(rows, { operational: true, supportsWaitNote: true })}
        observer="ops" canManage updateWait={update} onRefresh={refresh} />;
    const page = render(view([open]));
    fireEvent.click(page.getByText("Add wait note"));
    const why = page.getByLabelText("Wait reason");
    const resume = page.getByLabelText("Resume when");
    fireEvent.change(why, { target: { value: "x".repeat(513) } });
    fireEvent.change(resume, { target: { value: note.resume_when } });
    expect(page.getByText("Save wait note").closest("button")?.disabled).toBe(true);
    fireEvent.change(why, { target: { value: "🙂".repeat(512) } });
    expect(page.getByText("Save wait note").closest("button")?.disabled).toBe(false);
    fireEvent.change(why, { target: { value: "  " + note.reason } });
    const until = page.getByLabelText(/Defer until/);
    fireEvent.change(until, { target: { value: "2001-01-01T10:30" } });
    expect(page.getByText("Save note and defer").closest("button")?.disabled).toBe(true);
    fireEvent.change(until, { target: { value: "2099-01-01T10:30" } });
    fireEvent.click(page.getByText("Save note and defer"));
    await page.findByText("Saved. Refreshing work.");
    expect(refresh).toHaveBeenCalledOnce();
    expect(update).toHaveBeenCalledExactlyOnceWith({
      id: "open", namespace: "team", expected_revision: 3, wait_note: { op: "set", value: note },
      snoozed_until: new Date("2099-01-01T10:30").toISOString(),
    });
  });

  it("clears just the note, discards stale edits and never sends a block or a retry", async () => {
    const update = vi.fn().mockRejectedValue({ rpcError: { code: -32042 } });
    const view = (revision: number) => <WorkGraphPanel observer="person" canManage updateWait={update}
      data={data([{ ...deferred, revision, status: "blocked" }], { supportsWaitNote: true, operational: true })} onRefresh={vi.fn()} />;
    const page = render(view(3));
    fireEvent.click(page.getByText("Edit wait note"));
    expect(page.queryByLabelText(/Defer until/)).toBeNull();
    page.rerender(view(4));
    expect(page.queryByText("Clear wait note")).toBeNull();
    fireEvent.click(page.getByText("Edit wait note"));
    fireEvent.click(page.getByText("Clear wait note"));
    await page.findByText(/Revision conflict/);
    expect(update).toHaveBeenCalledExactlyOnceWith({ id: "later", namespace: "team", expected_revision: 4, wait_note: { op: "clear" } });
  });
});

it("keeps History interactive but read-only during the first page, including across a split", () => {
  const finished = item("recent", { status: "completed" });
  const live = item("active");
  const snapshot = data([live], { finishedHeld: false,
    historyPreview: { items: [finished], capturedAt: at(30) } });
  const recovery = vi.fn(() => <button>Mutation</button>);
  const queue = (value: WorkGraphPanelData, scope: "current" | "history" = "history") =>
    <WorkGraphQueue data={value} scope={scope} onScope={vi.fn()} onRefresh={vi.fn()} recovery={recovery} />;
  const view = render(queue(snapshot));
  expect(view.getByTestId("workgraph-history-preview")).toBeTruthy();
  const row = view.getByTestId("workgraph-queue-item:recent");
  fireEvent.click(row.querySelector("summary")!);
  expect(row).toHaveAttribute("open");
  expect(recovery).not.toHaveBeenCalled();
  view.rerender(queue(data([live, finished], { finishedHeld: true })));
  expect(view.getByTestId("workgraph-queue-item:recent")).toBe(row);
  expect(row).toHaveAttribute("open");
  expect(view.queryByTestId("workgraph-history-preview")).toBeNull();
  view.rerender(queue(snapshot, "current"));
  expect(view.queryByTestId("workgraph-queue-item:recent")).toBeNull();
  expect(view.getByTestId("workgraph-queue-item:active")).toBeTruthy();
  view.rerender(queue({ ...snapshot, denied: true }));
  expect(view.queryByTestId("workgraph-queue-item:recent")).toBeNull();
});

it("shows the preview capture time without the older zero History count", () => {
  const live = item("active");
  const snapshot = data([live], { operational: true, finishedHeld: false, finishedCounts: { total: 0, failed: 0 },
    historyPreview: { items: [{ ...live, status: "completed" }], capturedAt: at(35) } });
  const page = render(<WorkGraphPanel data={snapshot} canManage={false} onRefresh={vi.fn()} />);
  const history = page.getByTestId("workgraph-queue:history");
  expect(history).toHaveTextContent("History 0");
  fireEvent.click(history);
  expect(history.querySelector(".cc-count")).toBeNull();
  expect(page.getByTestId("workgraph-history-preview").querySelector("time")).toHaveAttribute("datetime", at(35));
  expect(page.queryByTestId("workgraph-summary")).toBeNull();
  fireEvent.click(page.getByTestId("workgraph-queue:current"));
  expect(history).toHaveTextContent("History 0");
  expect(page.getByTestId("workgraph-summary")).toHaveTextContent("1 item");
});
