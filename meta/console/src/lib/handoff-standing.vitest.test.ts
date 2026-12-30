import { describe, expect, it } from "vitest";
import type { WorkGraphPanelData } from "../panels/WorkGraphPanel";
import type { WorkGraphWireItem } from "../types";
import { handoffReport, teamStanding } from "./handoff-standing";
import { parseReadWorkOrder } from "./work-orders-list";

const scope = { realm_id: "main", namespace: "desk" };
const scout = { kind: "agent", id: "mob/desk/agent/scout" };
const claim = { owner: { key: scout, display_name: "Scout" } };
const item: WorkGraphWireItem = {
  ...scope, id: "item", revision: 4, title: "Review", status: "in_progress",
  claim, owner: { display_name: "Assigned owner" }, machine_state: { unresolved_blocker_count: 100 },
};
const graph: WorkGraphPanelData = {
  items: [item], edges: [], events: [], attention: [], capturedAt: "2030-12-31T12:00:00Z",
  liveComplete: true, unavailable: false, denied: false, error: null,
};

function view(over: Record<string, unknown> = {}, data: Partial<WorkGraphPanelData> = {}) {
  const order = parseReadWorkOrder({
    ...scope, id: "order", state: "accepted", standing: "current", version: 3, kind: "assign",
    acceptor: { kind: "local", key: scout }, subject: { item: { item_id: "item", item_revision: 4 } },
    ...over,
  })!;
  return handoffReport([{ ...order, sides: ["offerer"] }], { graph: { ...graph, ...data } }, () => undefined).rows.get("order")!;
}

describe("team and handoff evidence", () => {
  it("requires an accepted local order and the exact observed attempt to show queued or running work", () => {
    const running = { mob_id: "desk", flow_id: "review", run_id: "one", observed_at: "2030-12-31T12:00:01Z" };
    const current = { ...item, claim: { ...claim, claimed_at: "2030-12-31T11:30:00Z" } };
    const work = (over: WorkGraphWireItem["operational"], order = {}) => view(order, { items: [{ ...current, operational: {
      work_ref: { ...scope, item_id: "item" }, revision: 4, claim: "indefinite", waiting_on: [], ready: false, ...over,
    } }] });
    expect(work({ state: "executing", running }).activity).toBe("Running");
    expect(work({ state: "queued", queued: running }).activity).toBe("Queued");
    expect(work({ state: "waiting", waiting_on: [{ kind: "child_join" }] }).waiting).toMatch(/child outcomes/);
    for (const over of [{ state: "offered" }, { state: "closed" }, { standing: "holder_lapsed_unobserved" },
      { acceptor: { kind: "local", key: { ...scout, kind: "principal" } } }]) {
      expect(work({ state: "executing", running }, over).activity).toBeUndefined();
    }
    for (const over of [{ revision: 2 }, { work_ref: { ...scope, item_id: "elsewhere" } },
      { queued: running }, { running: { ...running, observed_at: "2030-12-31T11:15:00Z" } }]) {
      expect(work({ state: "executing", running, ...over }).activity).toBeUndefined();
    }
    expect(work({ state: "queued" }, { carried: "carried", parent: { item_id: "item" } }).activity).toBeUndefined();
  });

  it("requires an explicit, scoped verdict and never promotes a subset or count to team idle", () => {
    const read = (raw: object) => teamStanding({ mobId: "desk", standing: { mob_id: "desk", ...raw } });
    expect(read({ standing: "idle", counts: { runs: 0, parked_admission: 0 } })).toEqual({ standing: "idle", runs: 0, parked: 0 });
    expect(read({ standing: "unknown", counts: { runs: 0 } }).standing).toBe("unknown");
    expect(read({ standing: "busy", mob_id: "elsewhere", counts: { runs: 12 } })).toEqual({ standing: "unknown" });
    expect(read({ standing: "dormant" }).standing).toBe("dormant");
    expect(read({ standing: "idle", causes: ["members_not_visible"], counts: { runs: 12 },
      members_standing: { standing: "idle", members_read: 2 } })).toEqual({ standing: "unknown", members: { standing: "idle", read: 2 } });
    expect(read({ standing: "unknown", members_standing: { standing: "idle", members_read: 0 } })).toEqual({ standing: "unknown" });
    expect(teamStanding({ standing: { mob_id: "desk", standing: "idle" } })).toEqual({ standing: "unknown" });
  });

  it("attributes acceptance to the order alone, independent of delivery, a parent or a matching claim", () => {
    const offer = { state: "offered", carried: "carried", parent: { item_id: "item", order_id: "another" } };
    expect(view(offer)).toMatchObject({ acceptance: "Awaiting acceptance", holder: "Scout" });
    const proposed = view({ ...offer, subject: { proposed: { title: "Review" } } });
    expect(proposed.holder).toBeUndefined();
    expect(proposed.item).toBeUndefined();
    expect(view({ state: "severed", decisions: [{ input: "accept" }, { input: "sever" }] }).acceptance).toBe("Recorded");
    expect(view({ state: "accepted", standing: "holder_lapsed_unobserved" })).toMatchObject({ acceptance: "Recorded", stale: true });
    expect(view({ state: "offered", standing: "offer_expired_unobserved" }).stale).toBe(true);
    expect(view({ state: "accepted", standing: "not_classified" }).acceptance).toBe("Unknown");
    expect(view({ state: "closed", closure: { outcome: "failed" } })).toMatchObject({ outcome: "failed", acceptance: "Recorded" });
  });

  it("matches both scope keys, item and revision without relying on names or older by-id reads", () => {
    for (const over of [
      { namespace: "elsewhere" }, { realm_id: "another" }, { namespace: undefined }, { realm_id: undefined },
      { subject: { item: { item_id: "item", item_revision: 5 } } }, { subject: { item: { item_id: "item" } } },
      { acceptor: { kind: "counterpart", exchange: "remote" } }, { updated_at: "2031-01-01T00:00:00Z" },
    ]) expect(view(over).holder).toBeUndefined();
    for (const data of [
      { items: [item, item] }, { unreadableItemIds: ["item"] }, { outsideSnapshotIds: ["item"] },
      { denied: true }, { unavailable: true }, { moved: true }, { error: "unreadable" }, { capturedAt: null },
    ]) expect(view({}, data).holder).toBeUndefined();
    expect(view({ state: "offered" }, { items: [{ ...item, revision: 7 }] }).note).toMatch(/changed after the offer/);
    expect(view({}, { items: [{ ...item, revision: 7 }] }).holder).toBe("Scout");
  });

  it("checks claim identity including the owner kind and lease instead of using the assigned owner", () => {
    expect(view()).toMatchObject({ holder: "Scout", blocked: false, dependencies: [] });
    expect(view({}, { items: [{ ...item, claim: undefined }] }).holder).toBe("No claim shown");
    expect(view({}, { items: [{ ...item, status: "completed" }] }).holder).toBe("Item ended");
    expect(view({}, { items: [{ ...item, claim: { owner: { key: { ...scout, kind: "principal" } } } }] }).note).toMatch(/different holder/);
    for (const [lease_expires_at, holder] of [
      ["2030-12-31T12:00:00Z", "Lease expired"], ["2031-01-01T12:00:00Z", "Scout"], ["bad", "Unknown"],
    ]) expect(view({}, { items: [{ ...item, claim: { ...claim, lease_expires_at } }] }).holder).toBe(holder);
  });

  it("uses only visible in-scope dependencies, treating failed and cancelled prerequisites as unresolved", () => {
    const dependency = { ...scope, id: "dep", title: "Check result" };
    const edges = ["dep", "private", "foreign"].map((from_id) => ({ kind: "blocks", from_id, to_id: "item" }));
    for (const status of ["open", "completed", "failed", "cancelled"]) {
      const result = view({}, { items: [item, { ...dependency, status },
        { ...dependency, id: "foreign", namespace: "foreign", title: "Private title" }], edges: [...edges, ...edges] });
      expect(result.dependencies).toEqual([{
        relation: "Prerequisite", title: "Check result", status: expect.any(String), unresolved: status !== "completed",
      }]);
      expect(result.blocked).toBe(status !== "completed");
      expect(JSON.stringify(result)).not.toMatch(/private|foreign/i);
    }
    const incomplete = view({}, { items: [item, dependency], edges });
    expect(incomplete.blocked).toBe(false);
    expect(incomplete.dependencies?.[0].status).toBe("Unknown");
    for (const status of ["completed", "unknown"]) {
      const unchecked = view({}, { items: [{ ...item, status }, { ...dependency, status: "open" }], edges });
      expect(unchecked.dependencies?.[0].unresolved).toBe(false);
      expect(unchecked.blocked).toBe(false);
    }
    const child = view({}, { items: [item, { ...dependency, status: "open" }], edges: [
      { kind: "parent", from_id: "dep", to_id: "item" }, { kind: "blocks", from_id: "item", to_id: "dep" },
    ] });
    expect(child.dependencies).toEqual([{ relation: "Child", title: "Check result", status: "Open", unresolved: false }]);
    expect(child.blocked).toBe(false);
    expect(view({}, { items: [item, { ...dependency, status: "cancelled" }], edges: [
      ...edges, { kind: "parent", from_id: "dep", to_id: "item" },
    ] }).blocked).toBe(true);
  });
});
