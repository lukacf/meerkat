/**
 * The console v2 Memory panel (spec B3): the not-set-up state, dream runs
 * withheld by access, proposal authors in words, the landscape's record
 * ticks, the Records views and the biography drawer.
 */
import React from "react";
import { act, fireEvent, render } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type {
  MemoryDreamRun,
  MemoryFullRecord,
  MemoryPanelRecord,
  MemoryPanelRecordsResult,
  MemoryProposalEntry,
  MemoryScopeOverview,
} from "../../types";
import { MemoryPanel } from "../MemoryPanel";
import { AgentDirectoryProvider, createAgentDirectory } from "../../../../packages/console-components/src/panel-kit";

// DOM assertions compare booleans and strings, never elements.

const NOW = Date.now();
const HOUR = 60 * 60 * 1000;
const DAY = 24 * HOUR;

function record(overrides: Partial<MemoryPanelRecord> & Pick<MemoryPanelRecord, "id" | "title">): MemoryPanelRecord {
  return {
    kind: "fact",
    trust: "agent_observed",
    status: { status: "active" },
    scope: { scope: "identity", realm: "ops", identity: "billing" },
    created_at_ms: NOW - 2 * DAY,
    updated_at_ms: NOW - 2 * DAY,
    ...overrides,
  };
}

const tip = record({ id: "mem-v3", title: "Refund approval threshold", supersedes: "mem-v2", kind: "procedure" });
const middle = record({
  id: "mem-v2",
  title: "Refund approval threshold",
  supersedes: "mem-v1",
  kind: "procedure",
  status: { status: "superseded", by: "mem-v3" },
  created_at_ms: NOW - 5 * DAY,
  updated_at_ms: NOW - 5 * DAY,
});
const oldest = record({
  id: "mem-v1",
  title: "Refund approval threshold",
  kind: "procedure",
  status: { status: "superseded", by: "mem-v2" },
  created_at_ms: NOW - 9 * DAY,
  updated_at_ms: NOW - 9 * DAY,
});
const quarantined = record({
  id: "mem-q",
  title: "Regional carrier API access",
  status: { status: "quarantined", reason: "matches a secret pattern" },
  created_at_ms: NOW - HOUR,
  updated_at_ms: NOW - HOUR,
});
const team = record({
  id: "mem-team",
  title: "Escalation map",
  kind: "relationship",
  scope: { scope: "mob", realm: "ops", mob: "customer-ops" },
  created_at_ms: NOW - 40 * DAY,
  updated_at_ms: NOW - 40 * DAY,
});
const records = [tip, middle, oldest, quarantined, team];

const overview: MemoryScopeOverview[] = [
  { realm: "ops", scope_kind: "identity", scope_key: "billing", active: 1, quarantined: 1, superseded: 2, tombstoned: 0, body_bytes: 1400 },
  { realm: "ops", scope_kind: "mob", scope_key: "customer-ops", active: 1, quarantined: 0, superseded: 0, tombstoned: 0, body_bytes: 734, floor_pressure: true },
];

type PanelProps = Partial<React.ComponentProps<typeof MemoryPanel>>;

function panel(props: PanelProps) {
  const directory = createAgentDirectory([{ id: "billing", label: "Billing" }, { id: "shipping", label: "Shipping" }]);
  return (
    <AgentDirectoryProvider directory={directory}>
      <MemoryPanel
        records={records}
        realms={["ops"]}
        quarantineRecords={[quarantined]}
        pendingPromotions={[]}
        dreams={[]}
        detail={null}
        overview={{ scopes: overview, realms: ["ops"], floors: { records: 4000, bytes: 32 * 1024 * 1024 } }}
        canReviewQuarantine
        onRefresh={() => undefined}
        onSelectRecord={() => undefined}
        onClearDetail={() => undefined}
        {...props}
      />
    </AgentDirectoryProvider>
  );
}

function renderPanel(props: PanelProps = {}) {
  return render(panel(props));
}

function text(view: ReturnType<typeof render>, testId: string): string {
  return view.getByTestId(testId).textContent ?? "";
}

describe("Memory panel v2", () => {
  it("says memory is not set up, with what it would show and how to set it up", () => {
    const view = renderPanel({ unavailable: true });
    const state = text(view, "memory-not-set-up");
    expect(state.includes("Memory isn't set up on this runtime.")).toBe(true);
    expect(state.includes("Agents remember facts, preferences and procedures here")).toBe(true);
    expect(view.getByText("How to set up memory").closest("a")?.getAttribute("href")?.startsWith("https://")).toBe(true);
    expect(view.queryByTestId("memory-unavailable") === null).toBe(false);
    expect(view.queryByTestId("memory-tab:holdings")).toBeNull();
    expect(/no access/i.test(text(view, "memory-panel"))).toBe(false);
  });

  it("finishes a slow trust check across identical refreshes and cancels obsolete checks", async () => {
    const cursors: unknown[] = [];
    const pending: Array<(result: MemoryPanelRecordsResult | null) => void> = [];
    const onQueryRecords = (params: Record<string, unknown>) => {
      cursors.push(params.cursor);
      return new Promise<MemoryPanelRecordsResult | null>(resolve => pending.push(resolve));
    };
    const refresh = (rows = records) => panel({ onQueryRecords, records: rows.map(row => ({ ...row })) });
    const view = render(refresh());
    const verdict = () => view.getByTestId("memory-verdict:lattice").getAttribute("data-status");
    const finish = (rows: MemoryPanelRecord[], next_cursor: string | null = null) =>
      act(async () => pending.shift()!({ records: rows, realms: ["ops"], next_cursor }));

    await finish([tip], "older");
    view.rerender(refresh());
    view.rerender(refresh());
    expect(cursors).toEqual([undefined, "older"]);
    await finish([middle, oldest]);
    expect(verdict()).toBe("holding");
    view.rerender(refresh());
    expect(cursors).toHaveLength(2);

    view.rerender(refresh([middle]));
    expect(view.getByTestId("memory-verdict-recheck:lattice")).toBeInTheDocument();
    view.rerender(refresh([oldest]));
    await finish([middle], "obsolete");
    expect(cursors).toEqual([undefined, "older", undefined, undefined]);
    await finish([oldest]);
    expect(verdict()).toBe("holding");
    expect(view.queryByTestId("memory-verdict-recheck:lattice")).toBeNull();
  });

  it("retries a denied trust check on refresh and stops reading after leaving Holdings", async () => {
    const pending: Array<(result: MemoryPanelRecordsResult | null) => void> = [];
    const onQueryRecords = () => new Promise<MemoryPanelRecordsResult | null>(resolve => pending.push(resolve));
    const view = renderPanel({ onQueryRecords });
    await act(async () => pending.shift()!(null));
    view.rerender(panel({ onQueryRecords, records: [...records] }));
    expect(pending).toHaveLength(1);
    fireEvent.click(view.getByTestId("memory-tab:records"));
    await act(async () => pending.shift()!({ records: [tip], realms: ["ops"], next_cursor: "older" }));
    expect(pending).toHaveLength(0);
    fireEvent.click(view.getByTestId("memory-tab:holdings"));
    expect(pending).toHaveLength(1);
    await act(async () => pending.shift()!({ records, realms: ["ops"], next_cursor: null }));
    expect(view.getByTestId("memory-verdict:lattice").getAttribute("data-status")).toBe("holding");
  });

  it("shows dream runs withheld by access calmly, never as no dream yet", () => {
    const view = renderPanel({ dreamsWithheld: true, dreamRunsWithheld: true });
    const tile = view.getByTestId("memory-verdict:dreams");
    expect(tile.getAttribute("data-status")).toBe("no-grant");
    expect((tile.textContent ?? "").includes("Dream history is withheld by access")).toBe(true);
    fireEvent.click(view.getByTestId("memory-tab:dreams"));
    expect(text(view, "memory-dream-runs-withheld").includes("Dream history needs access to all memory in this space.")).toBe(true);
    expect(text(view, "memory-dreams-withheld").includes("Withheld by access.")).toBe(true);
    const dreams = text(view, "memory-panel");
    expect(/no dream (run is recorded|runs recorded|ran this week)/i.test(dreams)).toBe(false);
    expect(/realm/i.test(dreams)).toBe(false);
  });

  it("keeps the empty dream history copy when the server sends no flag", () => {
    const view = renderPanel();
    fireEvent.click(view.getByTestId("memory-tab:dreams"));
    expect(view.queryByTestId("memory-dream-runs-withheld")).toBeNull();
    expect(text(view, "memory-dream-runs").includes("No dream run is recorded yet.")).toBe(true);
  });

  it("names a proposal's author in words, never the server's Debug text", () => {
    const proposals: MemoryProposalEntry[] = [
      { realm: "ops", proposal_id: "p-1", scope_kind: "mob", scope_key: "customer-ops", title: "Weekend refund cap", kind: "procedure", author: "Agent { identity: \"billing\" }" },
      { realm: "ops", proposal_id: "p-2", scope_kind: "mob", scope_key: "customer-ops", title: "Merged escalation", kind: "relationship", author: "Steward { run_id: \"dream-7\" }" },
    ];
    const view = renderPanel({ proposals });
    fireEvent.click(view.getByTestId("memory-tab:pipeline"));
    const first = text(view, "memory-proposal:p-1");
    expect(first.includes("proposed by Billing")).toBe(true);
    expect(/Agent \{|identity:|"/.test(first)).toBe(false);
    const second = text(view, "memory-proposal:p-2");
    expect(second.includes("proposed by the memory steward")).toBe(true);
    expect(/Steward \{|dream-7/.test(second)).toBe(false);
  });

  it("draws each record of a scope as a tick that opens it, with earlier records counted", () => {
    const opened: string[] = [];
    const view = renderPanel({ onSelectRecord: (_realm, id) => opened.push(id) });
    const landscape = view.getByTestId("memory-landscape");
    expect(landscape.querySelectorAll('[data-testid^="memory-landscape-tick:"]').length).toBe(4);
    const tick = view.getByTestId("memory-landscape-tick:mem-q");
    expect(tick.getAttribute("data-shape")).toBe("triangle");
    expect((tick.getAttribute("aria-label") ?? "").startsWith("Regional carrier API access")).toBe(true);
    // The strip is one tab stop: focus a mark, Enter opens its record.
    fireEvent.focus(tick);
    fireEvent.keyDown(tick, { key: "Enter" });
    expect(opened).toEqual(["mem-q"]);
    // The team record is older than the window: counted, not drawn.
    const teamRow = text(view, "memory-holdings-scope:mob:ops:customer-ops");
    expect(teamRow.includes("+1")).toBe(true);
    expect(view.queryByTestId("memory-landscape-tick:mem-team")).toBeNull();
    expect(view.getByTestId("memory-holdings-floor:mob:ops:customer-ops").textContent).toBe("Near limit");
    // The ticks carry no text of their own: row text never grows keys.
    expect(/mem-/.test(teamRow)).toBe(false);
  });

  it("keeps a scope tied to its space when an agent works in several", async () => {
    const queries: Record<string, unknown>[] = [];
    const view = renderPanel({
      realms: ["ops", "lab"],
      overview: { scopes: [overview[0]!, { ...overview[0]!, realm: "lab" }], realms: ["ops", "lab"], floors: { records: 4000, bytes: 33554432 } },
      onQueryRecords: async params => {
        queries.push(params);
        return { records: [], realms: ["lab"], next_cursor: null };
      },
    });
    const row = view.getByTestId("memory-holdings-scope:identity:lab:billing");
    const owner = row.querySelector("button")!;
    expect(owner).toHaveAccessibleDescription(/lab space Agent memory .*active/);
    await act(async () => { fireEvent.click(owner); });
    expect(queries.at(-1)).toMatchObject({ realm: "lab", identity: "billing" });
    expect((view.getByTestId("memory-filter:realm") as HTMLSelectElement).value).toBe("lab");
  });

  it("keeps a large scope list searchable and remembers the page across Records", () => {
    const scopes = Array.from({ length: 521 }, (_, i) => ({
      ...overview[0]!, scope_key: `agent-${String(i).padStart(3, "0")}`, floor_pressure: i === 520,
    }));
    const view = renderPanel({ overview: { scopes, realms: ["ops"], floors: { records: 4000, bytes: 33554432 } } });
    const mounted = () => view.getByTestId("memory-landscape").querySelectorAll(".memory-landscape__row").length;
    const search = () => view.getByTestId("memory-scopes-search");
    const last = "memory-holdings-scope:identity:ops:agent-520";
    expect(mounted()).toBe(20);
    expect(view.queryByTestId(last)).toBeNull();
    fireEvent.change(view.getByLabelText("Select range of memory scopes"), { target: { value: "26" } });
    expect(mounted()).toBe(1);
    fireEvent.click(view.getByTestId(last));
    expect(view.getByTestId("memory-tab:records").getAttribute("aria-selected")).toBe("true");
    fireEvent.click(view.getByTestId("memory-tab:holdings"));
    expect(mounted()).toBe(1);
    expect(view.queryByTestId(last)).not.toBeNull();
    fireEvent.change(search(), { target: { value: "agent-007 ops" } });
    expect(mounted()).toBe(1);
    expect(view.queryByTestId(last)).toBeNull();
    fireEvent.change(search(), { target: { value: "near limit" } });
    expect(mounted()).toBe(1);
    expect(view.queryByTestId(last)).not.toBeNull();
    fireEvent.change(search(), { target: { value: "absent" } });
    expect(mounted()).toBe(0);
    expect(text(view, "memory-landscape")).toContain("No memory scopes match");
  });

  it("switches the Records view between List, Timeline and Clusters", () => {
    const view = renderPanel();
    fireEvent.click(view.getByTestId("memory-tab:records"));
    expect(view.getByTestId("memory-records-view:list").getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(view.getByTestId("memory-records-view:timeline"));
    expect(view.queryByTestId("memory-records-timeline") === null).toBe(false);
    expect(view.container.querySelectorAll('[data-testid^="memory-record:"]').length).toBe(records.length);
    fireEvent.click(view.getByTestId("memory-records-view:clusters"));
    const procedures = text(view, "memory-cluster:procedure");
    expect(procedures.includes("Procedures")).toBe(true);
    expect(procedures.includes("3")).toBe(true);
    fireEvent.click(view.getByTestId("memory-cluster:procedure").querySelector("button") as HTMLElement);
    expect(view.getByTestId("memory-records-view:list").getAttribute("aria-pressed")).toBe("true");
    expect(view.getByTestId("memory-records-kind:procedure").getAttribute("aria-pressed")).toBe("true");
    expect(view.container.querySelectorAll('[data-testid^="memory-record:"]').length).toBe(3);
  });

  it("keeps the query and view intact when compact filters are closed", () => {
    const view = renderPanel({ onQueryRecords: async () => null });
    fireEvent.click(view.getByTestId("memory-tab:records"));
    const toggle = view.getByTestId("memory-filter-toggle");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    const agent = view.getByTestId("memory-filter-input") as HTMLInputElement;
    fireEvent.change(agent, { target: { value: "billing" } });
    fireEvent.click(toggle);
    expect(toggle.textContent).toContain("(1)");
    expect(agent.value).toBe("billing");
    fireEvent.click(view.getByTestId("memory-records-kind:procedure"));
    fireEvent.click(view.getByTestId("memory-records-refine-clear"));
    expect(agent.value).toBe("billing");
    expect(view.getByTestId("memory-records-kind:procedure").getAttribute("aria-pressed")).toBe("false");
    expect(view.getByTestId("memory-records-view:list").getAttribute("aria-pressed")).toBe("true");
  });

  it("ranges over every loaded match without mounting the entire timeline", () => {
    const many = Array.from({ length: 520 }, (_, i) => record({ id: `memo-${i}`, title: `Shipment ${i}` }));
    const view = renderPanel({ records: many, quarantineRecords: [] });
    const mounted = () => view.container.querySelectorAll('[data-testid^="memory-record:"]').length;
    fireEvent.click(view.getByTestId("memory-tab:records"));
    expect(mounted()).toBe(100);
    fireEvent.change(view.getByLabelText("Select range of loaded records"), { target: { value: "5" } });
    expect(mounted()).toBe(20);
    expect(view.queryByTestId("memory-record:memo-519")).not.toBeNull();
    fireEvent.change(view.getByTestId("memory-records-search"), { target: { value: "shipment" } });
    expect(mounted()).toBe(48);
    expect(view.queryByTestId("memory-record:memo-0")).not.toBeNull();
    fireEvent.click(view.getByTestId("memory-records-view:timeline"));
    expect(mounted()).toBe(48);
    fireEvent.change(view.getByLabelText("Select range of matching records"), { target: { value: "10" } });
    expect(mounted()).toBe(40);
    expect(view.queryByTestId("memory-record:memo-519")).not.toBeNull();
    fireEvent.change(view.getByTestId("memory-records-search"), { target: { value: "shipment 16" } });
    expect(mounted()).toBe(11);
    expect(view.queryByTestId("memory-record:memo-16")).not.toBeNull();
    expect(view.queryByTestId("memory-records-pages")).toBeNull();
  });

  it("keeps the previous page visible while appending and reveals the next full range", async () => {
    const many = Array.from({ length: 100 }, (_, i) => record({ id: `memo-${i}`, title: `Shipment ${i}` }));
    let finish!: (page: MemoryPanelRecordsResult) => void;
    const pending = new Promise<MemoryPanelRecordsResult>(resolve => { finish = resolve; });
    const view = renderPanel({
      records: many, quarantineRecords: [], nextCursor: "continue",
      onQueryRecords: params => params.cursor === "continue" ? pending
        : Promise.resolve({ records: many, realms: ["ops"], next_cursor: null }),
    });
    fireEvent.click(view.getByTestId("memory-tab:records"));
    fireEvent.click(view.getByTestId("memory-load-more"));
    expect(view.queryByTestId("memory-record:memo-0")).not.toBeNull();
    expect((view.getByTestId("memory-load-more") as HTMLButtonElement).disabled).toBe(true);
    await act(async () => { finish({ records: [tip], next_cursor: null, realms: ["ops"] }); });
    expect(view.queryByTestId("memory-record:mem-v3")).not.toBeNull();
    expect(view.queryByTestId("memory-record:memo-0")).toBeNull();
    fireEvent.change(view.getByLabelText("Select range of loaded records"), { target: { value: "0" } });
    expect(view.queryByTestId("memory-record:memo-0")).not.toBeNull();
  });

  it("finds loaded records by text in titles, descriptions and tags, highlighted", () => {
    const view = renderPanel();
    fireEvent.click(view.getByTestId("memory-tab:records"));
    fireEvent.change(view.getByTestId("memory-records-search"), { target: { value: "carrier" } });
    const rows = view.container.querySelectorAll('[data-testid^="memory-record:"]');
    expect(rows.length).toBe(1);
    expect(rows[0].querySelector("mark")?.textContent).toBe("carrier");
  });

  it("opens a record's biography in the drawer with its versions oldest first", async () => {
    const detail = {
      realm: "ops",
      record: { ...tip, body: "Refunds above 250 EUR need a team lead's sign-off.", content_hash: "abc" } as MemoryFullRecord,
      chain: [oldest, middle, tip],
      injections: [{ record_id: tip.id, identity: "billing", surface: "turn" as const, at_ms: NOW - HOUR }],
    };
    const cleared: number[] = [];
    const view = renderPanel({ detail, onClearDetail: () => cleared.push(1) });
    await act(async () => undefined);
    const drawer = view.getByTestId("memory-detail");
    // The versions graph (the kit's GraphView): one node per version, the
    // open one selected.
    const graph = view.getByTestId("memory-biography-versions");
    const nodes = Array.from(graph.querySelectorAll('[data-testid^="memory-versions-node:"]'), (node) => node.getAttribute("data-testid"));
    expect(nodes.sort()).toEqual(["memory-versions-node:mem-v1", "memory-versions-node:mem-v2", "memory-versions-node:mem-v3"]);
    expect(view.getByTestId("memory-versions-node:mem-v3").getAttribute("data-current")).toBe("true");
    expect(view.getByTestId("memory-versions-node:mem-v3").getAttribute("aria-pressed")).toBe("true");
    const chain = Array.from(drawer.querySelectorAll('[data-testid^="memory-chain:"]'), (row) => row.getAttribute("data-testid"));
    expect(chain).toEqual(["memory-chain:mem-v1", "memory-chain:mem-v2", "memory-chain:mem-v3"]);
    expect(view.getByTestId("memory-chain:mem-v3").getAttribute("data-current")).toBe("true");
    expect(text(view, "memory-detail-life").includes("Given to Billing during a turn")).toBe(true);
    // The drawer opens beside the tab the reader is on.
    expect(view.getByTestId("memory-tab:holdings").getAttribute("aria-selected")).toBe("true");
    fireEvent.click(view.getByTestId("memory-detail-back"));
    expect(cleared.length).toBe(1);
  });

  it("opens a long history at the selected version and can reach every merged source", () => {
    const chain = Array.from({ length: 32 }, (_, i) => record({ id: `memo-${i}`, title: `Revision ${i + 1}` }));
    const sources = Array.from({ length: 43 }, (_, i) => `origin-${i}`);
    const opened: string[] = [];
    const view = renderPanel({
      detail: { realm: "ops", record: { ...chain[31]!, body: "Version 32", derived_from: sources }, chain, injections: [] },
      onSelectRecord: (realm, id) => opened.push(`${realm}/${id}`),
    });
    const nodes = () => view.getByTestId("memory-biography-versions").querySelectorAll('[data-testid^="memory-versions-node:"]');
    expect(nodes().length).toBe(8);
    expect(view.getByTestId("memory-versions-node:memo-31").getAttribute("aria-pressed")).toBe("true");
    fireEvent.change(view.getByLabelText("Select range of versions"), { target: { value: "0" } });
    expect(view.queryByTestId("memory-chain:memo-31") === null).toBe(true);
    fireEvent.click(view.getByTestId("memory-versions-node:memo-0"));
    expect(opened).toEqual(["ops/memo-0"]);
    fireEvent.click(view.getByTestId("memory-current-version"));
    expect(text(view, "memory-chain:memo-31")).toContain("Revision 32");
    fireEvent.change(view.getByTestId("memory-source-search"), { target: { value: "origin-42" } });
    fireEvent.click(view.getByTestId("memory-source:origin-42"));
    expect(opened).toEqual(["ops/memo-0", "ops/origin-42"]);
  });

  it("lists merged sources without inventing a version when the chain is unavailable", () => {
    const view = renderPanel({
      detail: { realm: "ops", record: { ...tip, body: "Body", derived_from: ["early"] }, chain: [], injections: [] },
    });
    expect(text(view, "memory-detail-lineage")).toContain("merged into this record");
    expect(text(view, "memory-source:early")).toContain("early");
    expect(view.queryByTestId("memory-current-version") === null).toBe(true);
  });

  it("keeps the rationale through Escape and waits for confirmation before discarding", async () => {
    const attempts: string[] = [];
    let closed = false;
    const view = renderPanel({
      detail: {
        realm: "ops", record: { ...quarantined, body: "Body", content_hash: "abc" }, chain: [], injections: [],
      },
      onClearDetail: () => { closed = true; },
      onDecideQuarantine: async (_realm, _record, verdict, rationale) => {
        attempts.push(`${verdict}: ${rationale}`);
        throw new Error("Write failed");
      },
    });
    const discard = view.getByTestId("memory-quarantine-tombstone");
    fireEvent.change(view.getByTestId("memory-quarantine-rationale"), { target: { value: "Duplicate" } });
    fireEvent.click(discard);
    expect(view.getByRole("alertdialog").textContent).toContain(quarantined.title);
    fireEvent.keyDown(view.getByTestId("memory-discard-cancel"), { key: "Escape" });
    expect(view.queryByTestId("memory-discard-apply") === null).toBe(true);
    expect(closed).toBe(false);
    expect(attempts).toEqual([]);
    fireEvent.click(discard);
    await act(async () => { fireEvent.click(view.getByTestId("memory-discard-apply")); });
    expect(attempts).toEqual(["tombstone: Duplicate"]);
    expect(text(view, "memory-quarantine-error").length).toBeGreaterThan(0);
  });

  it("counts active memory across spaces for an agent beyond the first page and opens that exact filter", async () => {
    const scopes = Array.from({ length: 520 }, (_, i) => ({
      ...overview[0]!, scope_key: `agent-${String(i + 1).padStart(3, "0")}`, active: 12,
    }));
    scopes.push({ ...scopes[519]!, realm: "tools", active: 3 });
    const queried: Array<Record<string, unknown>> = [];
    const view = renderPanel({
      overview: { scopes, realms: ["ops", "tools"] },
      nextCursor: "more",
      onQueryRecords: async params => { queried.push(params); return null; },
    });
    fireEvent.click(view.getByTestId("memory-tab:knowledge"));
    fireEvent.click(view.getByTestId("memory-knowledge-identity"));
    const search = view.getByRole("combobox", { name: "Search agents" });
    fireEvent.change(search, { target: { value: "agent-520" } });
    expect(view.getAllByRole("option").length).toBe(1);
    fireEvent.keyDown(search, { key: "Enter" });
    const last = "memory-knowledge-segment:identity:agent-520";
    expect(text(view, last)).toContain("15 records");
    await act(async () => { fireEvent.click(view.getByTestId(last)); });
    expect(queried.at(-1)).toMatchObject({ identity: "agent-520", status: "active" });
  });

  it("keeps recent memory events and marks on the same page and labels partial counts", () => {
    const injections = Array.from({ length: 20 }, (_, i) => ({
      realm: "ops", identity: `worker-${i}`, record_id: `memo-${i}`, surface: "turn", at_ms: NOW - i * HOUR / 5,
    }));
    const view = renderPanel({
      injections, overview: { scopes: [{ ...overview[0]!, active: 2000 }], realms: ["ops"] }, nextCursor: "more",
    });
    expect(text(view, "memory-glance:records")).toMatch(/\d+\+ written this week/);
    expect(text(view, "memory-glance:given")).toContain("20+");
    fireEvent.click(view.getByTestId("memory-tab:knowledge"));
    const marks = () => view.container.querySelectorAll(".memory-given-lane").length;
    expect(marks()).toBe(10);
    expect(view.queryByTestId("memory-injection:19") === null).toBe(true);
    fireEvent.change(view.getByTestId("memory-given-search"), { target: { value: "worker-19" } });
    expect(marks()).toBe(1);
    expect(text(view, "memory-knowledge-given:worker-19")).toContain("1");
    expect(text(view, "memory-injection:19")).toContain("Given to Worker 19");
  });

  it("counts memory given from the ledger rows it lists, in the server's wire shape", async () => {
    // The record read's injections as the server serializes them
    // (InjectionLogEntry): no session key on a build row, at_ms in epoch ms.
    // The record's own counter disagrees, as on a store whose rows were
    // written without it; USE follows the rows it lists.
    const wire = JSON.parse(
      JSON.stringify({
        realm: "ops",
        record: { ...tip, body: "Refunds above 250 EUR need a team lead's sign-off.", usage: { injected_count: 0, explicit_recall_count: 2 } },
        chain: [tip],
        injections: [
          { record_id: tip.id, identity: "billing", surface: "build", at_ms: NOW - 2 * HOUR },
          { record_id: tip.id, identity: "shipping", session_key: "sess-7", surface: "turn", at_ms: NOW - 5 * HOUR },
        ],
      }),
    );
    const view = renderPanel({ detail: wire });
    await act(async () => undefined);
    const life = text(view, "memory-detail-life");
    expect(life.includes("given to agents 2 · recalled 2")).toBe(true);
    expect(life.includes("1970")).toBe(false);
    const row = text(view, "memory-detail-injection:0");
    expect(row.startsWith("Given to Billing at startup")).toBe(true);
    expect(row.includes("2h ago")).toBe(true);
    expect(text(view, "memory-detail-injection:1").startsWith("Given to Shipping during a turn")).toBe(true);
  });

  it("keeps the injection history when lifetime counts cannot be read", async () => {
    const view = renderPanel({ detail: {
      realm: "ops",
      record: { ...tip, body: "Body.", usage: { status: "unreadable" } } as MemoryFullRecord,
      chain: [tip],
      injections: [{ record_id: tip.id, identity: "billing", surface: "turn", at_ms: NOW - HOUR }],
    } });
    await act(async () => undefined);
    const life = text(view, "memory-detail-life");
    expect(life).toContain("given to agents 1 · Recall and usefulness counts unavailable");
    expect(life).not.toContain("recalled 0");
    expect(text(view, "memory-detail-injection:0")).toContain("Given to Billing");
  });

  it("reads 50+ given when the record read carries the server's 50 ledger rows", async () => {
    const injections = Array.from({ length: 50 }, (_, index) => ({
      record_id: tip.id,
      identity: "billing",
      surface: "turn",
      session_key: `sess-${index}`,
      at_ms: NOW - (index + 1) * HOUR,
    }));
    const view = renderPanel({ detail: { realm: "ops", record: { ...tip, body: "Body.", usage: { injected_count: 120 } } as MemoryFullRecord, chain: [tip], injections } });
    await act(async () => undefined);
    expect(text(view, "memory-detail-life").includes("given to agents 50+")).toBe(true);
  });

  it("leaves out proposals of a scope kind the probes denied", () => {
    const proposals: MemoryProposalEntry[] = [
      { realm: "ops", proposal_id: "p-op", scope_kind: "operator", scope_key: "lead@example.test", title: "Operator note", kind: "fact" },
      { realm: "ops", proposal_id: "p-team", scope_kind: "mob", scope_key: "customer-ops", title: "Team note", kind: "fact" },
    ];
    const view = renderPanel({ proposals, operatorScopeDenied: true });
    fireEvent.click(view.getByTestId("memory-tab:pipeline"));
    expect(view.queryByTestId("memory-proposal:p-op")).toBeNull();
    expect(view.queryByTestId("memory-proposal:p-team") === null).toBe(false);
  });

  it("opens a crowded run even when its sheet is on another page and hidden by search", () => {
    const dreamRuns = Array.from({ length: 20 }, (_, i) => ({
      realm: "ops", run_id: `run-${i}`, partition: "team", started_at_ms: NOW - HOUR - i * 1000, ops_committed: i + 1,
    }));
    const view = renderPanel({ dreamRuns });
    fireEvent.click(view.getByTestId("memory-tab:dreams"));
    expect(view.container.querySelectorAll(".memory-week__bar").length).toBe(1);
    expect(view.container.querySelectorAll(".memory-dream-run").length).toBe(10);
    fireEvent.change(view.getByTestId("memory-dream-runs-search"), { target: { value: "nonexistent" } });
    expect(view.container.querySelectorAll(".memory-dream-run").length).toBe(0);
    fireEvent.click(view.getByTestId("memory-dreams-group:run-19"));
    fireEvent.click(view.getByTestId("memory-dreams-choice:run-19"));
    expect(view.queryByTestId("memory-dream-run-detail:run-19") === null).toBe(false);
    expect(view.getByTestId("memory-dream-run:run-19").contains(document.activeElement)).toBe(true);
    expect(view.queryByTestId("memory-dream-choices") === null).toBe(true);
  });

  it("keeps an audit-only run separate from a sheet with the same id in a different space", () => {
    const view = renderPanel({
      realms: ["ops", "lab"],
      dreams: [{ realm: "lab", run_id: "r", first_op_at_ms: NOW - HOUR, ops: 1 }],
      dreamRuns: [{ realm: "ops", run_id: "r", partition: "team", started_at_ms: NOW - HOUR, ops_committed: 2 }],
    });
    fireEvent.click(view.getByTestId("memory-tab:dreams"));
    const bars = view.getAllByTestId("memory-dreams-bar:r");
    expect(bars.length).toBe(2);
    fireEvent.click(bars.find(bar => bar.getAttribute("aria-label")?.includes("lab space"))!);
    expect(view.queryByTestId("memory-dream-run-detail:r") === null).toBe(true);
    expect(document.activeElement?.contains(view.getByTestId("memory-dream:r"))).toBe(true);
    expect(text(view, "memory-dream:r")).toContain("lab space");
    expect(text(view, "memory-dream:r")).not.toContain("the team");
  });

  it("draws the week of dream runs as bars that open their run", () => {
    const dreams: MemoryDreamRun[] = [
      { realm: "ops", run_id: "run-7", first_op_at_ms: NOW - 3 * HOUR, last_op_at_ms: NOW - 3 * HOUR + 60_000, ops: 4, quarantined_ops: 1 },
    ];
    const view = renderPanel({
      dreams,
      dreamRuns: [{ realm: "ops", run_id: "run-7", partition: "team", started_at_ms: NOW - 3 * HOUR - 90_000, completed_at_ms: NOW - 3 * HOUR + 60_000, ops_committed: 4 }],
    });
    fireEvent.click(view.getByTestId("memory-tab:dreams"));
    const bar = view.getByTestId("memory-dreams-bar:run-7");
    expect((bar.getAttribute("aria-label") ?? "").includes("Dream for the team")).toBe(true);
    expect((bar.getAttribute("aria-label") ?? "").includes("1 quarantined")).toBe(true);
    fireEvent.click(bar);
    expect(view.queryByTestId("memory-dream-run-detail:run-7") === null).toBe(false);
  });
});
