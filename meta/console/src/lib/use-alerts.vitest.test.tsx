import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useAlerts } from "./use-alerts";
import { alertsWithPlacedAgents } from "./host-list-agents";
import { normalizeAlert, type AlertSnapshot } from "../../../packages/console-core/src/pending-alerts";

afterEach(cleanup);

const PENDING_ID = `decision:${"a".repeat(64)}`;
const DIGEST = `sha256:${"b".repeat(64)}`;
const wire = {
  pending_id: PENDING_ID,
  origin: { identity: "identity:release-planner" },
  text: "The nightly export failed twice.",
  subject_digest: DIGEST,
};

function mount(initial: { scopeKey?: string; enabled?: boolean; readOnly?: boolean; readOnlyReason?: "sign_in" } = {}) {
  const load = vi.fn(async () => ({ alerts: [wire] }));
  const decide = vi.fn(async (_params: unknown) => ({ pending_id: PENDING_ID, kind: "alert", outcome: "acknowledged", decided_at_ms: 7 }));
  const owner = {};
  // Every render's scope beside the scope of the snapshot it returned.
  const renders: Array<[string, string | undefined]> = [];
  const hook = renderHook(
    (props: { scopeKey: string; enabled: boolean; readOnly: boolean; readOnlyReason?: "sign_in" }) => {
      const view = useAlerts({ ...props, owner, load, decide });
      renders.push([props.scopeKey, view?.snapshot.scopeKey]);
      return view;
    },
    { initialProps: { scopeKey: "scope-a", enabled: true, readOnly: false, ...initial } },
  );
  return { hook, load, decide, renders };
}

describe("useAlerts", () => {
  it("reads the open alerts for its scope and acknowledges through the decide call, with approve and the digest alone", async () => {
    const { hook, load, decide } = mount();
    await waitFor(() => expect(hook.result.current?.snapshot.status).toBe("ready"));
    expect(hook.result.current?.snapshot.scopeKey).toBe("scope-a");
    expect(hook.result.current?.snapshot.alerts.map((alert) => alert.pendingId)).toEqual([PENDING_ID]);
    expect(load).toHaveBeenCalledTimes(1);
    await act(async () => { await hook.result.current?.onAcknowledge(PENDING_ID); });
    expect(decide).toHaveBeenCalledTimes(1);
    expect(decide.mock.calls[0][0]).toEqual({ pending_id: PENDING_ID, decision: "approve", presented_digest: DIGEST });
    expect(hook.result.current?.snapshot.decisions[PENDING_ID]).toEqual({ phase: "acknowledged", decidedAtMs: 7 });
  });

  it("reads the alerts again when asked to", async () => {
    const { hook, load } = mount();
    await waitFor(() => expect(hook.result.current?.snapshot.status).toBe("ready"));
    await act(async () => { await hook.result.current?.onRefresh?.(); });
    expect(load).toHaveBeenCalledTimes(2);
  });

  it("reads nothing while disabled", async () => {
    const { hook, load } = mount({ enabled: false });
    await act(async () => { await Promise.resolve(); });
    expect(hook.result.current).toBeUndefined();
    expect(load).not.toHaveBeenCalled();
  });

  it("starts over for a new scope and never shows the previous scope's alerts under it", async () => {
    const { hook, load, renders } = mount();
    await waitFor(() => expect(hook.result.current?.snapshot.status).toBe("ready"));
    hook.rerender({ scopeKey: "scope-b", enabled: true, readOnly: false });
    await waitFor(() => expect(hook.result.current?.snapshot.status).toBe("ready"));
    expect(hook.result.current?.snapshot.scopeKey).toBe("scope-b");
    expect(load).toHaveBeenCalledTimes(2);
    expect(renders.some(([scope]) => scope === "scope-b")).toBe(true);
    expect(renders.filter(([scope, shown]) => shown !== undefined && shown !== scope)).toEqual([]);
  });

  it("shows a caller who is no signed-in person the alerts and sends nothing for them", async () => {
    const { hook, decide } = mount({ readOnly: true, readOnlyReason: "sign_in" });
    await waitFor(() => expect(hook.result.current?.snapshot.status).toBe("ready"));
    expect(hook.result.current?.snapshot).toMatchObject({ readOnly: true, readOnlyReason: "sign_in" });
    await act(async () => { await hook.result.current?.onAcknowledge(PENDING_ID); });
    expect(decide).not.toHaveBeenCalled();
  });
});

describe("alertsWithPlacedAgents", () => {
  it("hands each raising agent on as the console places it, open and acknowledged alike, and returns its input when nothing changed", () => {
    const open = normalizeAlert(wire)!;
    const closed = normalizeAlert({ ...wire, pending_id: `decision:${"c".repeat(64)}`, origin: { identity: "identity:watcher", mob_id: "mob-two" } })!;
    const snapshot: AlertSnapshot = {
      scopeKey: "scope", status: "ready", alerts: [open], closed: [{ alert: closed, closedAtMs: 5 }], decisions: {}, notices: [], slots: {}, readOnly: false,
    };
    const view = { snapshot, onAcknowledge: vi.fn() };
    expect(alertsWithPlacedAgents(view, (name) => name)).toBe(view);
    const placed = alertsWithPlacedAgents(view, (name, mobId) => `${mobId ?? "launch"}/${name}`);
    expect(placed.snapshot.alerts.map((alert) => alert.origin.identity)).toEqual(["launch/identity:release-planner"]);
    expect(placed.snapshot.closed.map((entry) => entry.alert.origin.identity)).toEqual(["mob-two/identity:watcher"]);
    // The view it was given is not changed.
    expect(view.snapshot.alerts[0].origin.identity).toBe("identity:release-planner");
  });
});
