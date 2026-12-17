import React from "react";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createWorkOrderItemTitles } from "../lib/work-order-item-titles";
import type { HandoffContext } from "../lib/handoff-standing";
import { WorkOrdersPanel, type WorkOrdersApi } from "./WorkOrdersPanel";
import { WorkOrderObservations } from "../lib/work-order-observations";

afterEach(cleanup);

const scope = { realm_id: "main", namespace: "desk" };
const key = { kind: "agent", id: "mob/desk/agent/scout" };
const order = {
  ...scope, id: "one", version: 2, state: "accepted", standing: "current", kind: "assign",
  offerer: { kind: "local", key: { kind: "principal", id: "host" } },
  acceptor: { kind: "local", key }, subject: { item: { item_id: "item", item_revision: 4 } },
};
const context: HandoffContext = {
  mobId: "desk",
  standing: { mob_id: "desk", standing: "idle", counts: { runs: 0, parked_admission: 0 } },
  graph: {
    items: [
      { ...scope, id: "item", revision: 4, title: "Check", status: "in_progress", claim: { owner: { key, display_name: "Holder" } } },
      { ...scope, id: "dep", title: "Release review", status: "failed" },
    ],
    edges: ["dep", "unreadable-id"].map((from_id) => ({ kind: "blocks", from_id, to_id: "item" })),
    liveComplete: true, capturedAt: "2030-12-31T12:00:00Z", attention: [], events: [],
    unavailable: false, denied: false, error: null,
  },
};
const api = (over: Partial<WorkOrdersApi> = {}): WorkOrdersApi => ({
  door: { readOnly: true },
  read: async (asked) => ({ orders: asked.list === "mine" && asked.side === "offerer" ? [order] : [] }),
  send: vi.fn(),
  ...over,
});

describe("handoffs alongside Work orders", () => {
  it("keeps a message-only handoff conditional when idle, including on an empty order list", async () => {
    const door = api({ read: async () => ({ orders: [] }) });
    const view = render(<WorkOrdersPanel api={door} handoffs={{ ...context, graph: undefined }} />);
    const unconfirmed = await screen.findByTestId("handoff-unconfirmed");
    expect(unconfirmed.textContent).toContain("If you intended a handoff");
    expect(unconfirmed.textContent).toContain("A message or parent link alone");
    expect(screen.getByTestId("handoff-standing").textContent).toContain("0 accepted");
    expect(screen.queryByTestId("handoff-review")).toBeNull();
    view.rerender(<WorkOrdersPanel api={door} handoffs={{ ...context, standing: { mob_id: "desk", standing: "unknown" } }} />);
    expect(screen.queryByTestId("handoff-unconfirmed")).toBeNull();
    expect(door.send).not.toHaveBeenCalled();
  });

  it("flags visible open child work without treating the parent or a claim as a confirmed handoff", async () => {
    const door = api();
    const graph = { ...context.graph!, items: [
      ...context.graph!.items, { ...scope, id: "child", title: "Review", status: "open" },
    ], edges: [{ ...scope, kind: "parent", from_id: "child", to_id: "item" }] };
    const view = render(<WorkOrdersPanel api={door} handoffs={{ ...context, graph }} />);
    expect((await screen.findByTestId("handoff-unconfirmed")).textContent).toContain("1 parent with open child");
    expect(screen.getByTestId("handoff-standing").textContent).toContain("1 accepted");
    view.rerender(<WorkOrdersPanel api={door} handoffs={{ ...context, graph: { ...graph, unreadableItemIds: ["child"] } }} />);
    expect(screen.queryByTestId("handoff-unconfirmed")).toBeNull();
    expect(door.send).not.toHaveBeenCalled();
  });

  it("keeps acceptance visible alongside current queued or running work and drops the observation with access", async () => {
    const door = api();
    const flow = { mob_id: "desk", flow_id: "review", run_id: "attempt", observed_at: "2030-12-31T12:00:02Z" };
    const panel = (queued: boolean, denied = false) => <WorkOrdersPanel api={door} handoffs={{ ...context, graph: {
      ...context.graph!, denied, edges: [], items: [{ ...context.graph!.items[0],
        claim: { owner: { key }, claimed_at: "2030-12-31T11:59:00Z" },
        operational: { work_ref: { ...scope, item_id: "item" }, revision: 4, claim: "indefinite",
          waiting_on: [], ready: false, ...(queued ? { state: "queued", queued: flow } : { state: "executing", running: flow }) },
      }],
    } }} />;
    const view = render(panel(true));
    const row = await screen.findByTestId("work-order:offerer:one");
    expect(row.textContent).toContain("Queued");
    fireEvent.click(row);
    expect(screen.getByTestId("handoff-detail").textContent).toContain("Queued · desk / review / attempt");
    view.rerender(panel(false));
    expect(row.textContent).toContain("Running");
    expect(screen.getByTestId("handoff-detail").textContent).toContain("Recorded");
    view.rerender(panel(false, true));
    expect(row.textContent).toContain("Activity unknown");
    expect(screen.getByTestId("handoff-detail").textContent).not.toContain("attempt");
    expect(door.send).not.toHaveBeenCalled();
  });

  it("reads only standing on entry, checks the ledger on request and refreshes both afterward", async () => {
    const door = api();
    const readStanding = vi.fn(async () => context.standing);
    const readSnapshot = vi.fn(async () => ({
      ...scope, captured_at: context.graph!.capturedAt!, items: context.graph!.items, edges: context.graph!.edges, truncated: false,
    }));
    render(
      <WorkOrderObservations mobId="desk" readStanding={readStanding} readSnapshot={readSnapshot}>
        {handoffs => <WorkOrdersPanel api={door} handoffs={handoffs} />}
      </WorkOrderObservations>,
    );
    expect(await screen.findByText("Team idle")).toBeTruthy();
    expect(readStanding).toHaveBeenCalledWith("desk");
    expect(readStanding).toHaveBeenCalledTimes(1);
    expect(readSnapshot).not.toHaveBeenCalled();
    expect((await screen.findByTestId("handoff-idle-warning")).textContent).toContain("accepted orders");
    fireEvent.click(screen.getByRole("button", { name: "Review handoff" }));
    expect(screen.getByTestId("handoff-detail").textContent).toContain("Recorded");
    expect(screen.queryByTestId("handoff-review")).toBeNull();
    expect(readStanding).toHaveBeenCalledTimes(1);
    expect(readSnapshot).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Check handoffs" }));
    expect(await screen.findByText("Work blocked")).toBeTruthy();
    expect(readSnapshot).toHaveBeenCalledTimes(1);
    expect(readStanding).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByTestId("work-orders-reread"));
    await waitFor(() => expect(readSnapshot).toHaveBeenCalledTimes(2));
    expect(readStanding).toHaveBeenCalledTimes(3);
    expect(door.send).not.toHaveBeenCalled();
  });

  it("offers the ledger check on an empty list only when the host provides it", async () => {
    const read = api({ read: async () => ({ orders: [] }) });
    const checkWork = vi.fn();
    const view = render(<WorkOrdersPanel api={read} handoffs={{ ...context, graph: undefined, checkWork }} />);
    await screen.findByTestId("work-orders-empty");
    expect(screen.getByTestId("handoff-standing").textContent).toContain("Team idle");
    expect(screen.queryByTestId("handoff-idle-warning")).toBeNull();
    expect(checkWork).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("handoff-check"));
    expect(checkWork).toHaveBeenCalledTimes(1);
    view.rerender(<WorkOrdersPanel api={read} handoffs={{ ...context, checkWork, workRead: "loading" }} />);
    expect((screen.getByTestId("handoff-check") as HTMLButtonElement).disabled).toBe(true);
    view.rerender(<WorkOrdersPanel api={read} handoffs={{ ...context, workRead: "unavailable" }} />);
    expect(screen.queryByTestId("handoff-check")).toBeNull();
    expect(screen.getByTestId("handoff-standing").textContent).toContain("WorkGraph unavailable");
  });

  it("reviews loaded offers and blocked orders before other acceptances without reading or answering again", async () => {
    const read = vi.fn<WorkOrdersApi["read"]>(async asked => ({ orders: asked.list === "pending" ? [
      { ...order, id: "offer", state: "offered", carried: "carried", subject: { proposed: { title: "Confirm" } } },
    ] : asked.list === "mine" && asked.side === "offerer" ? [
      { ...order, id: "accepted", subject: { item: { item_id: "other", item_revision: 5 } } },
      { ...order, id: "stale", standing: "holder_lapsed_unobserved" },
      { ...order, id: "expired", state: "offered", standing: "offer_expired_unobserved" },
      { ...order, id: "unknown", standing: "unclassified" },
      order,
    ] : [] }));
    const readItem = vi.fn<NonNullable<WorkOrdersApi["readItem"]>>(async () => null);
    const door = api({ read, readItem });
    const refresh = vi.fn(), checkWork = vi.fn();
    render(<WorkOrdersPanel api={door} readTitles={createWorkOrderItemTitles()} handoffs={{ ...context, refresh, checkWork }} />);
    const warning = await screen.findByTestId("handoff-idle-warning");
    expect(warning.textContent).toContain("Review unanswered offers");
    expect(warning.textContent).toContain("Check unresolved prerequisites");
    // The warning can render before the effect that reads the two item titles.
    // Establish which items loaded before checking that review makes no further reads.
    await waitFor(() => expect(readItem.mock.calls.map(([id]) => id).sort()).toEqual(["item", "other"]));
    const initialReads = read.mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: "Review handoff" }));
    expect(screen.getByTestId("work-order-detail:offer").textContent).toContain("Awaiting acceptance");
    const next = () => fireEvent.click(screen.getByRole("button", { name: "Next handoff" }));
    next();
    expect(screen.getByTestId("work-order-detail:one").textContent).toContain("Unresolved prerequisite");
    expect(warning.textContent).toContain("Viewing 2 of 3");
    next();
    expect(screen.getByTestId("work-order-detail:accepted")).toBeTruthy();
    next();
    expect(screen.getByTestId("work-order-detail:offer")).toBeTruthy();
    expect(read).toHaveBeenCalledTimes(initialReads);
    expect(readItem).toHaveBeenCalledTimes(2);
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(checkWork).not.toHaveBeenCalled();
    expect(door.send).not.toHaveBeenCalled();
  });

  it("withdraws the warning when team standing or evidence no longer supports it", async () => {
    const door = api();
    const view = render(<WorkOrdersPanel api={door} handoffs={context} />);
    expect((await screen.findByTestId("handoff-idle-warning")).textContent).toContain("unresolved prerequisites");
    view.rerender(<WorkOrdersPanel api={door} handoffs={{ ...context, workRead: "denied" }} />);
    expect(screen.getByTestId("handoff-idle-warning").textContent).not.toContain("prerequisites");
    for (const standing of [
      { mob_id: "other", standing: "idle" }, { mob_id: "desk", standing: "busy" },
      { mob_id: "desk", standing: "unknown", counts: { runs: 0 } },
      { mob_id: "desk", standing: "idle", members_standing: { standing: "idle", members_read: 1 } },
    ]) {
      view.rerender(<WorkOrdersPanel api={door} handoffs={{ ...context, standing }} />);
      expect(screen.queryByTestId("handoff-idle-warning")).toBeNull();
      expect(screen.queryByTestId("handoff-review")).toBeNull();
    }
  });

  it("shows explicit team standing, outstanding offers and visible blockers without attributing a run", async () => {
    const refresh = vi.fn();
    const door = api({
      read: async (asked) => ({ orders: asked.list === "mine" && asked.side === "offerer" ? [
        order,
        { ...order, id: "two", state: "offered", acceptor: { kind: "counterpart", exchange: "external" },
          carried: "carried", subject: { proposed: { title: "New checks" } } },
        { ...order, id: "three", standing: "item_ended_unobserved" },
      ] : [] }),
    });
    const view = render(<WorkOrdersPanel api={door} handoffs={{ ...context, refresh }} />);
    const summary = (await screen.findByTestId("handoff-standing")).textContent;
    expect(summary).toContain("Team idle");
    expect(summary).toContain("0 runs accepted or in flight");
    expect(summary).toContain("1 awaiting acceptance");
    expect(summary).toContain("1 accepted");
    expect(summary).toContain("1 out of date");
    expect(summary).toContain("1 with blocked work");
    expect(screen.getByTestId("work-order:offerer:one").textContent).toContain("Work blocked");
    fireEvent.click(screen.getByTestId("work-order:offerer:one"));
    const detail = within(screen.getByTestId("handoff-detail"));
    expect(detail.getByText("Holder")).toBeTruthy();
    expect(detail.getByText("Recorded")).toBeTruthy();
    expect(detail.getByText(/Prerequisite · Release review · Failed/)).toBeTruthy();
    expect(detail.getByText("Runs or queue for this order").parentElement?.textContent).toContain("Unknown");
    expect(view.container.textContent).not.toContain("unreadable-id");
    fireEvent.click(screen.getByTestId("work-order:offerer:two"));
    expect(within(screen.getByTestId("handoff-detail")).getByText("Awaiting acceptance")).toBeTruthy();
    expect(refresh).toHaveBeenCalledTimes(1);
    const again = vi.fn();
    view.rerender(<WorkOrdersPanel api={door} handoffs={{ ...context, refresh: again }} />);
    expect(again).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("work-orders-reread"));
    await waitFor(() => expect(again).toHaveBeenCalledTimes(1));
    expect(door.send).not.toHaveBeenCalled();
  });

  it("keeps restricted member standing distinct from team idle and drops graph data when access changes", async () => {
    const door = api();
    const restricted = { ...context, standing: { mob_id: "desk", standing: "unknown", causes: ["members_not_visible"],
      members_standing: { standing: "idle", members_read: 2 } } };
    const view = render(<WorkOrdersPanel api={door} handoffs={restricted} />);
    const band = await screen.findByTestId("handoff-standing");
    expect(band.textContent).toContain("Team unknown");
    expect(band.textContent).toContain("Visible members only · 2 read · idle");
    expect(band.textContent).not.toContain("Team idle");
    fireEvent.click(screen.getByTestId("work-order:offerer:one"));
    expect(screen.getByTestId("handoff-detail").textContent).toContain("Release review");
    view.rerender(<WorkOrdersPanel api={door} handoffs={{ ...restricted, graph: { ...context.graph!, denied: true } }} />);
    expect(band.textContent).toContain("No access to WorkGraph");
    expect(view.container.textContent).not.toContain("Release review");
    expect(within(screen.getByTestId("handoff-detail")).queryByText("Holder")).toBeNull();
  });

  it("distinguishes incomplete and unavailable reads from an empty list, and keeps a closure separate from the snapshot", async () => {
    const failed = api({ read: async () => { throw new Error("unavailable"); } });
    const view = render(<WorkOrdersPanel api={failed} handoffs={context} />);
    expect((await screen.findByTestId("handoff-standing")).textContent).toContain("Order data unavailable");
    view.unmount();
    const partial = api({ read: async (asked) => {
      if (asked.list === "pending") throw new Error("unavailable");
      return { orders: [] };
    } });
    const some = render(<WorkOrdersPanel api={partial} handoffs={context} />);
    expect((await screen.findByTestId("handoff-standing")).textContent).toContain("Order list incomplete");
    expect(screen.getByTestId("work-orders-empty").textContent).not.toContain("No work orders yet");
    some.unmount();
    const closed = api({ read: async (asked) => ({ orders: asked.list === "pending" ? [] : [{
      ...order, state: "closed", closure: { outcome: "failed" },
    }] }) });
    render(<WorkOrdersPanel api={closed} handoffs={{ ...context, graph: { ...context.graph!, liveComplete: false } }} />);
    expect((await screen.findByTestId("handoff-standing")).textContent).toContain("Partial WorkGraph snapshot");
    expect(screen.queryByTestId("handoff-idle-warning")).toBeNull();
    fireEvent.click(screen.getByTestId("work-order:acceptor:one"));
    expect(within(screen.getByTestId("handoff-detail")).getByText("failed")).toBeTruthy();
  });
});
