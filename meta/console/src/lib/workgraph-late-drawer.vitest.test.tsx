import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ConsoleApp } from "../ConsoleApp";
import { CONSOLE_RPC_METHODS } from "./contract";
import type { MetaConsoleTransport } from "./headless";
import type { WorkGraphPanelData } from "../panels/WorkGraphPanel";
import { __workGraphPanelTest } from "../panels/WorkGraphPanel";

// Observe the data received by the real panel as well as its DOM.
const observed = vi.hoisted(() => ({ data: null as WorkGraphPanelData | null }));
vi.mock("../panels/WorkGraphPanel", async importOriginal => {
  const real = await importOriginal<typeof import("../panels/WorkGraphPanel")>();
  return { ...real, WorkGraphPanel(props: React.ComponentProps<typeof real.WorkGraphPanel>) {
    observed.data = props.data;
    return <real.WorkGraphPanel {...props} />;
  }};
});

beforeEach(() => { observed.data = null; __workGraphPanelTest.resetPageMemory(); localStorage.clear(); sessionStorage.clear(); });
afterEach(cleanup);

function gate() {
  let release!: () => void;
  const pending = new Promise<void>(resolve => { release = resolve; });
  return { release, pending };
}

function transportDefaults(): Omit<MetaConsoleTransport, "executeCommand"> {
  return {
    loadExperience: async () => ({
      contract_version: "test", runtime_id: "fixture", storage_scope: "test", console_policy: {},
      console_config: { layout: { initial_control: "workgraph" } },
      agent_sidebar: { live_snapshot: { agents: [] } },
      panel_runtimes: ["alpha", "beta"].map(key => ({ key, label: key, namespace: key, workgraph: true })),
      workgraph: { available: true, can_view: true, can_manage: true },
      activity_feed: { filter_presets: [], active_preset_id: "all" },
    }) as never,
    capabilities: async () => ({ version: "test", methods: Object.values(CONSOLE_RPC_METHODS) }) as never,
    loadModules: async () => ({ modules: [] }) as never,
    queryTimeline: async () => ({ frames: [], available: true }) as never,
    subscribeTimeline: () => () => {},
    send: vi.fn(),
  };
}

it.each(["success", "denial", "switch", "action", "refresh", "history", "mixed", "queued denial", "late activity", "late failure", "restored"])(
  "holds the first count during drawer interaction (%s)", async scenario => {
    const counts = gate();
    const activity = gate();
    const revoked = ["late activity", "late failure", "restored"].includes(scenario);
    const trace: string[] = [];
    const writes: unknown[] = [];
    const transport: MetaConsoleTransport = {
      ...transportDefaults(),
      executeCommand: async ({ command, params }) => {
        const namespace = String(params?.runtime_key);
        const result = (value: unknown) => ({ command, accepted: true, result: value }) as never;
        if (command === "workgraphUnblock") {
          trace.push("unblock");
          writes.push(params);
        }
        if (command === "workgraphEvents") {
          const first = !trace.includes("alpha-activity");
          trace.push(namespace + "-activity");
          if (first && (revoked || scenario === "switch")) {
            await activity.pending;
            if (scenario === "late failure") throw new Error("Old activity unavailable");
          }
          return result({ events: [{ item_id: "task", kind: "created", namespace, seq: first ? 4 : 7 }] });
        }
        if (command !== "workgraphSnapshot") return result({});
        const count = params?.limit === 0;
        const phase = count ? params?.statuses ? "failed" : "total" : params?.include_terminal ? "history" : "rows";
        const tag = namespace + "-" + phase;
        const first = !trace.includes(tag);
        trace.push(tag);
        // The server may have captured a count before a subsequent action
        // while its response is still in transit.
        const mark = 7 + writes.length;
        if (tag === "alpha-total" && first) await counts.pending;
        if ((tag === "alpha-total" && first && (scenario === "denial" || revoked))
          || (scenario === "queued denial" && (count || !first))) {
          throw Object.assign(new Error("Denied"), { rpcError: { code: -32030 } });
        }
        const task = { id: "task", namespace, title: "Task for " + namespace,
          status: writes.length ? "open" : "blocked", revision: 4 + writes.length };
        const done = { id: "done", namespace, title: "Finished", status: "completed", revision: 7 };
        return result({
          namespace, event_high_water_mark: mark, captured_at: "2026-11-18T09:00:00Z",
          items: count ? [] : params?.include_terminal ? [task, done] : [task],
          total_items: params?.statuses ? 0 : params?.include_terminal ? 2 : 1, truncated: count,
        });
      },
    };
    render(<ConsoleApp baseUrl="" transport={transport} />);
    await waitFor(() => expect(trace).toContain("alpha-total"));
    fireEvent.click(await screen.findByTestId("workgraph-view-toggle:tree"));
    fireEvent.click(await screen.findByTestId("workgraph-panel-item:task"));
    const drawer = await screen.findByTestId("workgraph-drawer");
    expect(drawer).toHaveTextContent("Task for alpha");
    await waitFor(() => expect(trace).toContain("alpha-activity"));
    trace.push("drawer-open");
    expect(trace.filter(x => x === "alpha-rows")).toHaveLength(1);
    if (scenario === "switch") {
      fireEvent.change(screen.getByRole("combobox", { name: "Work Graph team" }), { target: { value: "beta" } });
      await waitFor(() => expect(trace).toContain("beta-failed"));
      expect(screen.queryAllByText("Task for alpha")).toHaveLength(0);
      fireEvent.click(screen.getByTestId("workgraph-view-toggle:tree"));
      fireEvent.click(await screen.findByTestId("workgraph-panel-item:task"));
      await waitFor(() => expect(observed.data?.events[0]?.namespace).toBe("beta"));
    } else if (scenario === "action") {
      fireEvent.click(screen.getAllByTestId("workgraph-panel-action:task:unblock")[0]);
      await waitFor(() => expect(writes).toEqual([expect.objectContaining({ runtime_key: "alpha", id: "task", namespace: "alpha", expected_revision: 4 })]));
      expect(drawer).toHaveTextContent("Blocked");
    } else if (["refresh", "history", "mixed", "queued denial"].includes(scenario)) {
      if (scenario !== "history") fireEvent.click(screen.getByTestId("workgraph-panel-refresh"));
      if (scenario === "history" || scenario === "mixed") fireEvent.click(screen.getByTestId("workgraph-show-finished"));
      expect(trace).not.toContain("alpha-history");
    }
    expect(trace.filter(x => x === "alpha-rows")).toHaveLength(1);
    trace.push("count-release");
    await act(async () => { counts.release(); });
    if (scenario === "restored") {
      expect(screen.getByTestId("workgraph-panel-denied")).toBeTruthy();
      fireEvent.click(screen.getByTestId("workgraph-panel-refresh"));
      await screen.findByTestId("workgraph-panel-item:task");
      if (!screen.queryByTestId("workgraph-drawer")) fireEvent.click(screen.getByTestId("workgraph-panel-item:task"));
      await waitFor(() => expect(observed.data?.events[0]?.seq).toBe(7));
    }
    trace.push("activity-release");
    await act(async () => { activity.release(); });
    const requests = trace.filter(tag => tag.startsWith("alpha-"));
    const open = ["alpha-rows", "alpha-total", "alpha-activity"];
    if (scenario === "action" || scenario === "refresh") {
      expect(requests).toEqual([...open, "alpha-rows", "alpha-total", "alpha-failed", "alpha-activity"]);
      expect(observed.data?.finishedCounts).toEqual({ total: 1, failed: 0 });
    }
    if (scenario === "history" || scenario === "mixed") {
      expect(requests).toEqual([...open, "alpha-history", ...(scenario === "mixed" ? ["alpha-activity"] : [])]);
      expect(observed.data?.items.map(item => item.id)).toContain("done");
    }
    if (scenario === "queued denial") expect(requests).toEqual([...open, "alpha-rows"]);
    if (scenario === "restored") {
      expect(observed.data?.events[0]?.seq).toBe(7);
    } else if (scenario === "denial" || scenario === "queued denial" || revoked) {
      expect(screen.getByTestId("workgraph-panel-denied")).toBeTruthy();
      expect(screen.queryByTestId("workgraph-drawer")).toBeNull();
      expect(observed.data?.items).toEqual([]);
      expect(observed.data?.events).toEqual([]);
      expect(observed.data?.activity?.state).toBe("unread");
    } else if (scenario === "switch") {
      expect(screen.queryAllByText("Task for alpha")).toHaveLength(0);
      expect(observed.data?.items[0]?.namespace).toBe("beta");
      expect(observed.data?.events.map(event => event.namespace)).toEqual(["beta"]);
      expect(screen.getByTestId("workgraph-drawer")).toHaveTextContent("Task for beta");
      expect(trace).not.toContain("alpha-failed");
    } else {
      expect(screen.getByTestId("workgraph-drawer")).toBe(drawer);
      expect(drawer).toHaveTextContent("Task for alpha");
      if (scenario === "success") expect(observed.data?.finishedCounts).toEqual({ total: 1, failed: 0 });
      if (scenario === "action") expect(observed.data?.items[0]).toMatchObject({ revision: 5, status: "open" });
    }
  },
);

it.each(["success", "held", "denial", "changed", "failure", "switch", "unblock", "new drawer"])(
  "shows a refreshed drawer before the optional counts settle (%s)", async scenario => {
    const count = gate();
    const activity = gate();
    const calls: string[] = [];
    const activityMarks: number[] = [];
    const writes: unknown[] = [];
    let revision = 1;
    const transport: MetaConsoleTransport = {
      ...transportDefaults(),
      executeCommand: async ({ command, params }) => {
        const namespace = String(params?.runtime_key);
        const result = (value: unknown) => ({ command, accepted: true, result: value }) as never;
        const task = { id: "task", namespace, revision, title: `${namespace} plan ${revision}`,
          status: writes.length ? "open" : "blocked" };
        if (command === "workgraphEvents") {
          calls.push("activity");
          activityMarks.push(Number(params?.after_seq) + Number(params?.limit));
          if (scenario === "denial") await activity.pending;
          return result({ events: [{ namespace, seq: 5000 + revision, item_id: "task" }] });
        }
        if (command === "workgraphUnblock") {
          writes.push(params);
          revision++;
          return result({});
        }
        if (command === "workgraphGet") {
          calls.push("held");
          return result({ item: { ...task, status: "completed" } });
        }
        if (command !== "workgraphSnapshot") return result({});
        const phase = params?.limit ? "rows" : params?.statuses ? "failed" : "total";
        calls.push(`${namespace}-${phase}`);
        const snapshot = { namespace, captured_at: "2026-11-18T09:00:00Z", event_high_water_mark: 5000 + revision };
        if (namespace === "alpha" && revision === 2 && phase === "total") {
          await count.pending;
          if (scenario === "failure") throw new Error("Count unavailable");
          if (scenario === "changed") snapshot.event_high_water_mark++;
        }
        if (scenario === "denial" && revision === 2 && phase === "failed") {
          throw Object.assign(new Error("Denied"), { rpcError: { code: -32030 } });
        }
        const rows = scenario === "held" && revision === 2 ? [{ ...task, id: "other", title: "Other work" }] : [task];
        if (scenario === "new drawer") rows.push({ ...task, id: "other", title: "Second task" });
        return result({ ...snapshot, items: phase === "rows" ? rows : [],
          total_items: phase === "rows" ? rows.length : phase === "total" ? rows.length + revision : 0 });
      },
    };
    render(<ConsoleApp baseUrl="" transport={transport} />);
    await waitFor(() => expect(observed.data?.finishedCounts?.total).toBe(1));
    fireEvent.click(screen.getByTestId("workgraph-view-toggle:tree"));
    const openDrawer = () => fireEvent.click(screen.getByTestId("workgraph-panel-item:task"));
    if (scenario !== "denial") openDrawer();
    const original = screen.queryByTestId("workgraph-drawer");
    revision = 2;
    fireEvent.click(screen.getByTestId("workgraph-panel-refresh"));
    await waitFor(() => expect(calls.filter(call => call === "alpha-total")).toHaveLength(2));
    if (scenario === "denial") openDrawer();
    const drawer = screen.getByTestId("workgraph-drawer");
    if (original) expect(drawer).toBe(original);
    expect(drawer).toHaveTextContent("alpha plan 2");
    expect(observed.data?.finishedCounts).toBeNull();
    expect(observed.data?.refreshing).toBe(true);
    if (scenario === "held") {
      expect(drawer).toHaveTextContent("Completed");
      expect(observed.data?.outsideSnapshotIds).toEqual(["task"]);
    }
    if (scenario === "switch") {
      fireEvent.change(screen.getByRole("combobox", { name: "Work Graph team" }), { target: { value: "beta" } });
      await waitFor(() => expect(observed.data?.items[0]?.namespace).toBe("beta"));
    }
    if (scenario === "new drawer") {
      // Once the previous activity is old enough, opening another drawer
      // reads the new mark even while the optional counts are in flight.
      const now = Date.now();
      const clock = vi.spyOn(Date, "now").mockReturnValue(now + 31_000);
      try {
        await act(async () => { fireEvent.click(screen.getByTestId("workgraph-panel-item:other")); });
        expect(activityMarks).toEqual([5001, 5002]);
      } finally {
        clock.mockRestore();
      }
    }
    if (scenario === "unblock") {
      fireEvent.click(screen.getAllByTestId("workgraph-panel-action:task:unblock")[0]);
      await waitFor(() => expect(writes).toEqual([expect.objectContaining({ expected_revision: 2, namespace: "alpha" })]));
      expect(calls.filter(call => call === "alpha-rows")).toHaveLength(2);
    }
    await act(async () => { count.release(); });
    await act(async () => { activity.release(); });
    if (scenario === "denial") {
      expect(screen.getByTestId("workgraph-panel-denied")).toBeTruthy();
      expect(screen.queryByTestId("workgraph-drawer")).toBeNull();
      expect(observed.data?.events).toEqual([]);
    } else if (scenario === "switch") {
      expect(observed.data?.items[0]?.namespace).toBe("beta");
      expect(calls.filter(call => call === "alpha-failed")).toHaveLength(1);
    } else if (scenario === "new drawer") {
      expect(screen.getByTestId("workgraph-drawer")).toHaveTextContent("Second task");
      expect(activityMarks).toEqual([5001, 5002]);
    } else {
      expect(screen.getByTestId("workgraph-drawer")).toBe(drawer);
      expect(drawer).toHaveTextContent(`alpha plan ${revision}`);
      expect(observed.data?.finishedCounts).toEqual(["changed", "failure"].includes(scenario)
        ? null : { total: revision, failed: 0 });
      expect(calls.filter(call => call === "activity")).toHaveLength(revision);
      expect(observed.data?.refreshing).toBe(false);
    }
  },
);

// Keep the real navigation callback that a Files or Agent Details link uses.
const workLink = vi.hoisted(() => ({ open: undefined as undefined | ((id: string) => void) }));
vi.mock("./console-navigation", async importOriginal => {
  const real = await importOriginal<typeof import("./console-navigation")>();
  return { ...real, buildConsoleNavigation(...args: Parameters<typeof real.buildConsoleNavigation>) {
    const navigation = real.buildConsoleNavigation(...args);
    workLink.open = navigation.openWorkItem;
    return navigation;
  }};
});

it.each(["completed", "failed", "outside window", "refused", "temporary failure"])(
  "settles an opening link when the operational snapshot includes counts (%s)", async scenario => {
    const detail = gate();
    const defaults = transportDefaults();
    const calls: string[] = [];
    const scope = { realm_id: "main", namespace: "alpha" };
    const counts = { total: 3, failed: 1 };
    const transport: MetaConsoleTransport = {
      ...defaults,
      loadExperience: async () => ({
        ...await defaults.loadExperience(), console_config: { layout: { initial_control: "roster" } },
      }) as never,
      executeCommand: async ({ command, params }) => {
        const answer = (result: unknown) => ({ command, accepted: true, result }) as never;
        if (command === "workgraphSnapshot") {
          const id = params?.cursor ? "second" : "first";
          calls.push(params?.limit === 0 ? "count" : params?.include_terminal ? "history" : id);
          const cut = scenario === "outside window";
          return answer({
            ...scope, operational: true, event_high_water_mark: 10, anchor_event_seq: 10, changed_since_anchor: false,
            captured_at: "2026-11-18T09:00:00Z", finished_counts: counts, ready_item_ids: [id],
            items: [{ ...scope, id, title: id, status: "open", revision: 1, operational: {
              work_ref: { ...scope, item_id: id }, revision: 1, state: "ready", ready: true, claim: "unclaimed", waiting_on: [],
            } }],
            total_items: cut ? 3 : 1, truncated: cut, next_cursor: cut ? id + "-cursor" : undefined,
          });
        }
        if (command === "workgraphGet") {
          calls.push(String(params?.id));
          await detail.pending;
          if (scenario === "refused") throw Object.assign(new Error("Refused"), {
            rpcError: { code: -32000, data: { kind: "workgraph_error" } },
          });
          if (scenario === "temporary failure" && calls.filter(call => call === "target").length === 1) {
            throw new Error("Unavailable");
          }
          const status = scenario === "outside window" ? "open" : scenario === "failed" ? "failed" : "completed";
          return answer({ item: { ...scope, id: "target", title: "Linked work", revision: 2, status } });
        }
        return answer({});
      },
    };
    render(<ConsoleApp baseUrl="" transport={transport} />);
    await screen.findByTestId("nav:workgraph");
    act(() => workLink.open!("target"));
    await waitFor(() => expect(observed.data?.items[0]?.id).toBe("first"));
    const expected = scenario === "outside window" ? ["first", "second", "target"] : ["first", "target"];
    expect(calls).toEqual(expected);
    expect(screen.queryByTestId("workgraph-drawer")).toBeNull();
    await act(async () => { detail.release(); });
    if (scenario === "refused") {
      expect(observed.data?.unreadableItemIds).toEqual(["target"]);
      expect(screen.queryByTestId("workgraph-drawer")).toBeNull();
    } else {
      if (scenario === "temporary failure") {
        expect(observed.data?.unreadableItemIds).toEqual([]);
        expect(screen.queryByTestId("workgraph-drawer")).toBeNull();
        fireEvent.click(screen.getByTestId("workgraph-panel-refresh"));
        expected.push("first", "target");
      }
      expect(await screen.findByTestId("workgraph-drawer")).toHaveTextContent("Linked work");
      expect(observed.data?.outsideSnapshotIds).toEqual(["target"]);
    }
    expect(observed.data?.finishedCounts).toEqual(counts);
    expect(calls).toEqual(expected);
  },
);

it.each(["active", "single team", "finished", "refused", "denied", "switch", "switch before rows", "refresh"])(
  "uses the opening snapshot for a work item link (%s)", async scenario => {
    const rows = gate(), detail = gate(), total = gate();
    const calls: string[] = [];
    const defaults = transportDefaults();
    const active = scenario === "active" || scenario === "single team";
    const transport: MetaConsoleTransport = {
      ...defaults,
      loadExperience: async () => ({
        ...await defaults.loadExperience(),
        console_config: { layout: { initial_control: "roster" } },
        ...(scenario === "single team" ? { panel_runtimes: undefined } : {}),
      }) as never,
      executeCommand: async ({ command, params }) => {
        const namespace = String(params?.runtime_key ?? "alpha");
        const answer = (result: unknown) => ({ command, accepted: true, result }) as never;
        const task = { id: "task", title: "Working for " + namespace, namespace, status: "open", revision: 4 };
        if (command === "workgraphGet") {
          calls.push(namespace + "-get");
          expect(params?.id).toBe("done");
          await detail.pending;
          if (scenario === "refused") throw Object.assign(new Error("Refused"), {
            rpcError: { code: -32000, data: { kind: "workgraph_error" } },
          });
          return answer({ item: { ...task, id: "done", title: "Finished for " + namespace, status: "completed" } });
        }
        if (command === "workgraphEvents") {
          calls.push(namespace + "-events");
          return answer({ events: [] });
        }
        if (command !== "workgraphSnapshot") return answer({});
        const count = params?.limit === 0;
        const kind = !count ? "rows" : params?.statuses ? "failed" : "total";
        calls.push(namespace + "-" + kind);
        if (namespace === "alpha" && kind === "rows") await rows.pending;
        if (namespace === "alpha" && kind === "total") {
          await total.pending;
          if (scenario === "denied") throw Object.assign(new Error("Denied"), { rpcError: { code: -32030 } });
        }
        return answer({
          namespace, event_high_water_mark: 10, captured_at: "2026-11-18T09:00:00Z",
          items: count ? [] : [task], total_items: count ? params?.statuses ? 0 : 2 : 1, truncated: count,
        });
      },
    };
    render(<ConsoleApp baseUrl="" transport={transport} />);
    await screen.findByTestId("nav:workgraph");
    act(() => workLink.open!(active ? "task" : "done"));
    await waitFor(() => expect(calls).toContain("alpha-rows"));
    const changeTeam = () => fireEvent.change(screen.getByRole("combobox", { name: "Work Graph team" }),
      { target: { value: "beta" } });
    if (scenario === "switch before rows") changeTeam();
    await act(async () => { rows.release(); });
    if (scenario !== "switch before rows") {
      await waitFor(() => expect(observed.data?.items[0]?.id).toBe("task"));
      if (!active) {
        expect(calls).toEqual(["alpha-rows", "alpha-get"]);
        expect(screen.queryByTestId("workgraph-drawer")).toBeNull();
      }
    }
    if (scenario === "switch") changeTeam();
    await act(async () => { detail.release(); });
    if (scenario.startsWith("switch")) {
      await waitFor(() => expect(calls).toContain("beta-failed"));
      expect(calls.filter(tag => tag.startsWith("beta-"))).toEqual(["beta-rows", "beta-total", "beta-failed"]);
      expect(screen.queryByTestId("workgraph-drawer")).toBeNull();
      expect(observed.data?.items[0]?.namespace).toBe("beta");
      return;
    }
    await waitFor(() => expect(calls).toContain("alpha-total"));
    if (scenario === "refused") {
      expect(observed.data?.unreadableItemIds).toEqual(["done"]);
      expect(screen.queryByTestId("workgraph-drawer")).toBeNull();
    } else {
      expect(await screen.findByTestId("workgraph-drawer")).toHaveTextContent(active ? "Working for alpha" : "Finished for alpha");
      expect(observed.data?.outsideSnapshotIds).toEqual(active ? undefined : ["done"]);
      await waitFor(() => expect(calls).toContain("alpha-events"));
    }
    if (scenario === "refresh") fireEvent.click(screen.getByTestId("workgraph-panel-refresh"));
    await act(async () => { total.release(); });
    expect(calls.filter(tag => tag === "alpha-rows")).toHaveLength(scenario === "refresh" ? 2 : 1);
    expect(calls.filter(tag => tag === "alpha-get")).toHaveLength(active ? 0 : scenario === "refresh" ? 2 : 1);
    if (scenario === "denied") {
      expect(screen.getByTestId("workgraph-panel-denied")).toBeTruthy();
      expect(screen.queryByTestId("workgraph-drawer")).toBeNull();
      expect(observed.data?.items).toEqual([]);
    } else {
      expect(observed.data?.finishedCounts).toEqual({ total: 1, failed: 0 });
      expect(calls.filter(tag => tag === "alpha-events")).toHaveLength(
        scenario === "refused" ? 0 : scenario === "refresh" ? 2 : 1,
      );
    }
  },
);

it.each(["success", "denial", "failure", "switch", "missing readiness", "timed gate", "legacy", "drawer"])(
  "keeps an opening page local to the pending cursor walk (%s)", async scenario => {
    const next = gate();
    const calls: string[] = [];
    const transport: MetaConsoleTransport = {
      ...transportDefaults(),
      executeCommand: async ({ command, params }) => {
        const namespace = String(params?.runtime_key);
        const answer = (result: unknown) => ({ command, accepted: true, result }) as never;
        if (command === "workgraphEvents") {
          calls.push(namespace + "-events");
          return answer({ events: [] });
        }
        if (command !== "workgraphSnapshot") return answer({});
        const count = params?.limit === 0;
        const second = Boolean(params?.cursor);
        calls.push(namespace + (count ? params?.statuses ? "-failed" : "-total" : second ? "-next" : "-rows"));
        const scope = {
          namespace, realm_id: "main", operational: scenario !== "legacy", event_high_water_mark: 8,
          anchor_event_seq: 8, captured_at: "2026-11-18T09:00:00Z", total_items: namespace === "alpha" ? 2 : 1,
        };
        if (count) return answer({ ...scope, total_items: params?.statuses ? 0 : scope.total_items + 1 });
        if (second) {
          await next.pending;
          if (scenario === "denial") throw Object.assign(new Error("Denied"), { rpcError: { code: -32030 } });
          if (scenario === "failure") throw new Error("Lost page");
        }
        const id = second ? "earlier" : "task";
        const title = second ? "Earlier priority" : "Task for " + namespace;
        const row = {
          id, title, namespace, realm_id: "main", revision: 4, status: "open", priority: second ? "high" : "medium",
          not_before: scenario === "timed gate" ? "2026-11-18T11:00:00Z" : undefined,
          operational: { revision: 4, ready: second, state: second ? "ready" : "waiting", claim: "unclaimed",
            work_ref: { namespace, realm_id: "main", item_id: id }, waiting_on: [] },
        };
        const truncated = namespace === "alpha" && !second;
        return answer({
          ...scope, items: [row], ready_item_ids: scenario === "missing readiness" ? undefined : second ? [id] : [],
          edges: second ? [{ kind: "blocks", from_id: id, to_id: "task" }] : [],
          truncated, next_cursor: truncated ? "second" : undefined,
        });
      },
    };
    render(<ConsoleApp baseUrl="" transport={transport} />);
    try {
      await waitFor(() => expect(calls).toContain("alpha-next"));
      if (["missing readiness", "timed gate", "legacy"].includes(scenario)) {
        await act(async () => { await new Promise(resolve => setTimeout(resolve, 110)); });
        expect(screen.queryAllByText("Task for alpha")).toHaveLength(0);
        expect(observed.data?.items.length ?? 0).toBe(0);
      } else {
        await waitFor(() => expect(observed.data?.items[0]?.id).toBe("task"));
        expect(observed.data).toMatchObject({ refreshing: true, liveComplete: false, truncated: true,
          liveTotal: 2, readyItemIds: [], finishedCounts: null });
        expect(screen.getAllByText("Task for alpha").length).toBeGreaterThan(0);
      }
      expect(calls).toEqual(["alpha-rows", "alpha-next"]);
      if (scenario === "drawer") {
        fireEvent.click(screen.getByTestId("workgraph-view-toggle:tree"));
        fireEvent.click(await screen.findByTestId("workgraph-panel-item:task"));
        expect(await screen.findByTestId("workgraph-drawer")).toHaveTextContent("Task for alpha");
        expect(calls).not.toContain("alpha-events");
      }
      if (scenario === "switch") {
        fireEvent.change(screen.getByRole("combobox", { name: "Work Graph team" }), { target: { value: "beta" } });
        await waitFor(() => expect(calls).toContain("beta-failed"));
        expect(screen.queryAllByText("Task for alpha")).toHaveLength(0);
      }
      await act(async () => { next.release(); });
      if (scenario === "switch" || scenario === "denial" || scenario === "failure") {
        expect(calls.filter(c => c.startsWith("alpha"))).toEqual(["alpha-rows", "alpha-next"]);
        expect(screen.queryAllByText("Task for alpha")).toHaveLength(0);
        if (scenario === "denial") expect(await screen.findByTestId("workgraph-panel-denied")).toBeTruthy();
        if (scenario === "failure") expect(observed.data?.error).toContain("Lost page");
        if (scenario === "switch") expect(observed.data?.items[0]?.title).toBe("Task for beta");
      } else {
        await waitFor(() => expect(calls).toContain("alpha-failed"));
        expect(observed.data?.items.map(item => item.id)).toEqual(["task", "earlier"]);
        expect(observed.data?.edges).toEqual([{ kind: "blocks", from_id: "earlier", to_id: "task" }]);
        expect(observed.data?.liveComplete).toBe(true);
        expect(observed.data?.finishedCounts).toEqual({ total: 1, failed: 0 });
        if (scenario === "drawer") {
          expect(screen.getByTestId("workgraph-drawer")).toHaveTextContent("Task for alpha");
          await waitFor(() => expect(calls.filter(call => call === "alpha-events")).toHaveLength(1));
          expect(calls.filter(call => call !== "alpha-events")).toEqual(["alpha-rows", "alpha-next", "alpha-total", "alpha-failed"]);
        }
      }
    } finally { next.release(); }
  },
);
