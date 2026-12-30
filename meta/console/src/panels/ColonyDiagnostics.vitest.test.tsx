import React from "react";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ConsoleAgent, ConsoleFrame } from "../types";
import type { HandoffContext } from "../lib/handoff-standing";
import { WorkOrderObservations } from "../lib/work-order-observations";
import { trendFrames } from "../lib/trend-frames";
import { WorkOrdersPanel, type WorkOrdersApi } from "./WorkOrdersPanel";
import type { CoordinationInput } from "./CoordinationTrends";

afterEach(cleanup);

const now = new Date("2030-12-31T12:00:00").getTime();
const scope = { realm_id: "main", namespace: "desk" };
const key = { kind: "agent", id: "mob/desk/agent/scout" };
const order = {
  ...scope, id: "one", version: 2, state: "accepted", standing: "current", kind: "assign",
  offerer: { kind: "local", key: { kind: "principal", id: "host" } },
  acceptor: { kind: "local", key }, subject: { item: { item_id: "check", item_revision: 4 } },
};
const offer = { ...order, id: "two", state: "offered", subject: { proposed: { title: "Approve the test plan" } } };
const api: WorkOrdersApi = {
  door: { readOnly: true },
  read: vi.fn(async asked => ({ orders: asked.list === "pending" ? [offer] : asked.list === "mine" && asked.side === "offerer" ? [order] : [] })),
  send: vi.fn(),
};
const graph: NonNullable<HandoffContext["graph"]> = {
  items: [
    { ...scope, id: "check", revision: 4, title: "Check deployment", status: "in_progress",
      claim: { owner: { key }, claimed_at: new Date(now - 90_000).toISOString() } },
    { ...scope, id: "test", revision: 3, status: "open", title: "Test upgrade",
      operational: { work_ref: { ...scope, item_id: "test" }, revision: 3, claim: "unclaimed",
        state: "waiting", ready: false, waiting_on: [{ kind: "unresolved_blocker", item_id: "check" }] } },
  ],
  edges: [], liveComplete: true, capturedAt: new Date(now).toISOString(), attention: [], events: [],
  unavailable: false, denied: false, error: null,
};
const context: HandoffContext = { mobId: "desk", standing: { mob_id: "desk", standing: "busy" }, graph };
const scout: ConsoleAgent = {
  label: "Scout display", identity: "scout", member_id: "scout", agent_id: "scout",
  kind: "agent", mob_id: "desk", response_phase: "generating",
};
const usage = {
  input_tokens: 12_000, cache_read_tokens: 4_000, cache_creation_tokens: 7_000, output_tokens: 1_000,
  accounting: { provider: "openai", model: "gpt-6.3-astra", convention: "open_ai_input_includes_cached_subset",
    aggregation: "provider_inclusive_input_total", presented_tokens: 12_000 },
};
const frames: ConsoleFrame[] = [
  { id: "charge", identity: "scout", event: "turn_completed", timestampMs: now - 5, data: { usage } },
  { id: "unpriced", identity: "scout", event: "turn_completed", timestampMs: now, data: {} },
  { id: "call", identity: "scout", event: "tool_call_requested", timestampMs: now, data: { id: "q", name: "send_message" } },
];
function roster(agents: ConsoleAgent[] = [scout]) {
  const coordination: CoordinationInput = (id, bounds) => trendFrames(id, bounds, agents, frames, [], false);
  return { agents, coordination: vi.fn(coordination) };
}
async function show() {
  fireEvent.click(await screen.findByRole("button", { name: "Diagnostics" }));
  return screen.getByRole("region", { name: "Colony diagnostics" });
}

describe("Colony diagnostics in Work orders", () => {
  it("keeps member activity separate from an accepted order, explains waits and opens an actionable offer", async () => {
    const activity = roster();
    const checkWork = vi.fn();
    render(<WorkOrdersPanel now={() => now} api={api} handoffs={{ ...context, checkWork }} activity={activity} />);
    expect(activity.coordination).not.toHaveBeenCalled();
    const panel = await show();
    expect(panel.textContent).toContain("Needs Check deployment");
    expect(panel.textContent).toContain("Start unconfirmed");
    expect(panel.textContent).toContain("Working");
    expect(panel.textContent).toContain("0.1196–0.1896");
    expect(panel.textContent).toContain("1 of 2 turns");
    expect(panel.textContent).toContain("1 / 1");
    const waiting = within(panel).getByRole("button", { name: "Waiting · 1" });
    fireEvent.click(waiting);
    expect(panel.textContent).not.toContain("Confirm progress with the holder");
    expect(panel.textContent).toContain("Needs Check deployment");
    expect(within(panel).getByRole("button", { name: "Waiting · 1" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(waiting);
    expect(panel.textContent).toContain("Confirm progress with the holder");
    expect(checkWork).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Review Approve the test plan" }));
    expect(screen.getByTestId("handoff-detail").textContent).toContain("Awaiting acceptance");
    expect(api.send).not.toHaveBeenCalled();
  });

  it("shows observed execution with its time, then drops activity and evidence when access changes", async () => {
    const running = { mob_id: "desk", flow_id: "ship", run_id: "attempt", observed_at: new Date(now).toISOString() };
    const loaded = { ...graph, items: [{ ...graph.items[0], operational: {
      work_ref: { ...scope, item_id: "check" }, revision: 4, claim: "indefinite" as const,
      waiting_on: [], state: "executing" as const, ready: false, running,
    } }] };
    const page = render(<WorkOrdersPanel api={api} now={() => now} activity={roster()} handoffs={{ ...context, graph: loaded }} />);
    const panel = await show();
    expect(panel.textContent).toContain("Flow ship observed running");
    expect(panel.textContent).toContain("0.1196");
    page.rerender(<WorkOrdersPanel api={api} handoffs={{ ...context, graph: { ...loaded, denied: true } }} />);
    expect(panel.textContent).toContain("No access to WorkGraph");
    expect(panel.textContent).not.toMatch(/ship|Scout display|0\.1196/);
  });

  it("omits other teams, ambiguous identities and absent measurements", async () => {
    const other = { ...scout, identity: "b", label: "Private", mob_id: "other" };
    const quiet = { ...scout, identity: "quiet", response_phase: undefined, label: "New member" };
    const activity = roster([scout, { ...scout, mob_id: "other" }, other, quiet]);
    render(<WorkOrdersPanel api={api} handoffs={{ ...context, graph: undefined }} now={() => now} activity={activity} />);
    const panel = await show();
    expect(panel.textContent).not.toMatch(/Private|Scout display|0\.1196|0 USD/);
    expect(panel.textContent).toContain("New member");
    expect(panel.textContent).toContain("Unknown");
    expect(activity.coordination.mock.calls.map(([key]) => key)).toEqual(["quiet"]);
  });

  it("requires the separate snapshot action, even with no linked orders, and keeps view changes local", async () => {
    const read = vi.fn(async () => ({ orders: [] }));
    const readSnapshot = vi.fn(async () => ({
      ...scope, items: graph.items, edges: [], captured_at: graph.capturedAt!, truncated: true,
    }));
    render(
      <WorkOrderObservations mobId="desk" readSnapshot={readSnapshot}>
        {handoffs => <WorkOrdersPanel api={{ ...api, read }} handoffs={handoffs} />}
      </WorkOrderObservations>,
    );
    const panel = await show();
    expect(panel.textContent).toContain("Choose Check handoffs");
    expect(readSnapshot).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Check handoffs" }));
    expect(await within(panel).findByText(/Needs Check deployment/)).toBeTruthy();
    expect(panel.textContent).toContain("Partial WorkGraph snapshot");
    const snapshotReads = readSnapshot.mock.calls.length;
    const orderReads = read.mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: "Orders" }));
    expect((await show()).textContent).toContain("Test upgrade");
    expect(readSnapshot).toHaveBeenCalledTimes(snapshotReads);
    expect(read).toHaveBeenCalledTimes(orderReads);
  });

  it("preserves measured zero, keeps same-name members separate and bounds the initial cost calculation", async () => {
    const agents = Array.from({ length: 11 }, (_, n) => ({ ...scout, identity: n ? `member${n}` : "scout" }));
    const zero = { ...usage, input_tokens: 0, output_tokens: 0, cache_read_tokens: 0, cache_creation_tokens: 0,
      accounting: { ...usage.accounting, presented_tokens: 0 } };
    const coordination = vi.fn<CoordinationInput>((id, bounds) => trendFrames(id, bounds, agents,
      [{ ...frames[0], data: { usage: zero } }], [], false));
    render(<WorkOrdersPanel now={() => now} api={api} handoffs={context} activity={{ agents, coordination }} />);
    const panel = await show();
    expect(panel.textContent).toContain("0 USD");
    expect(panel.textContent).toContain("Scout display · member1");
    expect(panel.textContent).not.toContain("member10");
    expect(coordination).toHaveBeenCalledTimes(8);
    fireEvent.click(within(panel).getByRole("button", { name: "Next team members" }));
    expect(panel.textContent).toContain("Scout display · member10");
    expect(panel.textContent).not.toContain("0 USD");
  });
});
