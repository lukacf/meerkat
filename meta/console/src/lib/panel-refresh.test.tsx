/**
 * Panel data refreshes are event-driven. On a server slower than the event
 * rate they used to overlap without limit: every tool or lifecycle frame from
 * any agent re-queried topology (and every other docked panel kind), even for
 * panels in hidden tabs, until the browser's per-origin connection limit
 * starved every other console request. These pin the contract: hidden panels
 * are not refreshed, and a visible panel has at most one request in flight,
 * with requests made meanwhile coalesced into one trailing refresh.
 */
import React from "react";
import { act, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createCompletionCheck, createExperienceRefresh, createPanelRefreshFlight, experienceSignal } from "./experience-refresh";
import { ConsoleApp } from "../ConsoleApp";
import { buildControlTarget } from "./adapters";
import { CONSOLE_RPC_METHODS } from "./contract";
import type { MetaConsoleTransport } from "./headless";
import type { ConsoleFrame } from "../types";
import { savePanelRuntimeSelection } from "./panel-runtime";

const CHAT = "identity:agent-000";

function experience() {
  return {
    contract_version: "test",
    runtime_id: "refresh-runtime",
    storage_scope: "refresh-principal",
    console_config: {},
    console_policy: {},
    agent_sidebar: {
      live_snapshot: {
        agents: [0, 1].map((i) => ({
          identity: `identity:agent-00${i}`,
          member_id: `identity:agent-00${i}`,
          agent_id: `identity:agent-00${i}`,
          label: `Agent ${i}`,
          kind: "member",
          role: "worker",
          state: "running",
          addressable: true,
          affordances: {},
          model_capabilities: { image_input: false },
        })),
      },
    },
    activity_feed: { filter_presets: [], active_preset_id: "all" },
  };
}

interface Harness extends MetaConsoleTransport {
  live?: (frame: ConsoleFrame) => void;
  topologyQueries: number;
  inFlight: number;
  maxInFlight: number;
  release: Array<() => void>;
}

function transport(): Harness {
  const harness: Harness = {
    topologyQueries: 0,
    inFlight: 0,
    maxInFlight: 0,
    release: [],
    loadExperience: async () => experience() as never,
    loadModules: async () => ({ modules: [] }) as never,
    capabilities: async () => ({ version: "test", methods: Object.values(CONSOLE_RPC_METHODS) }) as never,
    queryTimeline: async () => ({ frames: [], available: true }) as never,
    subscribeTimeline: (_input, onFrame) => {
      harness.live = onFrame;
      return () => { harness.live = undefined; };
    },
    send: async (input) => ({ interaction_id: "sent", identity: input.identity, cursor: "console:x" }) as never,
    executeCommand: async (input) => {
      if (input.command === "topologyQuery") {
        harness.topologyQueries += 1;
        harness.inFlight += 1;
        harness.maxInFlight = Math.max(harness.maxInFlight, harness.inFlight);
        // A server that answers only when the test says so.
        await new Promise<void>((resolve) => harness.release.push(resolve));
        harness.inFlight -= 1;
        return { command: input.command, accepted: true, result: { members: [], edges: [] } } as never;
      }
      return { command: input.command, accepted: true, result: {} } as never;
    },
  };
  return harness;
}

function seedDock(topologyVisible: boolean): void {
  const topology = { id: "panel-1", mode: "console", target: buildControlTarget("topology") };
  const chat = {
    id: "panel-2",
    mode: "console",
    target: { id: `chat:${CHAT}`, kind: "agent-chat", title: "Agent 0", identity: CHAT, memberId: CHAT },
  };
  window.localStorage.setItem(`meta-console-dock-state:${JSON.stringify(["", "refresh-principal"])}`, JSON.stringify({
    tabs: [
      { id: "tab-1", presetId: "single", layout: { kind: "panel", panelId: "panel-1" } },
      { id: "tab-2", presetId: "single", layout: { kind: "panel", panelId: "panel-2" } },
    ],
    panels: [topology, chat],
    activeTabId: topologyVisible ? "tab-1" : "tab-2",
    focusedPanelId: topologyVisible ? "panel-1" : "panel-2",
  }));
}

async function wait(ms: number): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

/// Tool activity from another agent: each frame schedules a panel refresh.
async function agentActivity(harness: Harness, frames: number): Promise<void> {
  for (let i = 0; i < frames; i += 1) {
    await act(async () => {
      harness.live?.({
        id: `tool:${Date.now()}:${i}`,
        event: "tool_call_requested",
        identity: "identity:agent-001",
        interactionId: "busy",
        timestampMs: Date.now(),
        cursor: `console:${1000 + i}`,
        data: { id: `call-${i}`, name: "read_file" },
      });
    });
    await wait(200);
  }
}

describe("live snapshot requests", () => {
  afterEach(() => vi.useRealTimers());

  it("shares a read that began after the latest event only with activity on that panel", async () => {
    const reads = createPanelRefreshFlight();
    const topology = vi.fn(async () => {});
    const routing = vi.fn(async () => {});
    reads.noteEvent();
    await reads.run("topology", topology);
    await reads.run("topology", topology, "activity");
    await reads.run("routing", routing, "activity");
    expect(topology).toHaveBeenCalledTimes(1);
    expect(routing).toHaveBeenCalledTimes(1);
    await reads.run("topology", topology, "change");
    await reads.run("topology", topology);
    expect(topology).toHaveBeenCalledTimes(3);
    reads.noteEvent();
    await reads.run("topology", topology, "activity");
    expect(topology).toHaveBeenCalledTimes(4);
    reads.finishEvent();
    await reads.run("topology", topology, "activity");
    expect(topology).toHaveBeenCalledTimes(5);
  });

  it("follows an event received during a slow request, and retries a failed panel", async () => {
    const reads = createPanelRefreshFlight();
    let release!: () => void;
    const slow = new Promise<void>(resolve => { release = resolve; });
    const read = vi.fn(async () => {}).mockReturnValueOnce(slow);
    reads.noteEvent();
    const first = reads.run("topology", read, "activity");
    const shared = reads.run("topology", read, "activity");
    reads.noteEvent();
    const later = reads.run("topology", read, "activity");
    expect(read).toHaveBeenCalledTimes(1);
    release();
    await Promise.all([first, shared, later]);
    expect(read).toHaveBeenCalledTimes(2);
    reads.noteEvent();
    read.mockRejectedValueOnce(new Error("offline"));
    await expect(reads.run("topology", read)).rejects.toThrow("offline");
    await reads.run("topology", read, "activity");
    expect(read).toHaveBeenCalledTimes(4);
  });

  it("shares one follow-up across 520 completions and skips settled or restarted agents", async () => {
    vi.useFakeTimers();
    const template = experience().agent_sidebar.live_snapshot.agents[0];
    const roster = Array.from({ length: 520 }, (_, i) => ({
      ...template, identity: `agent-${i}`, member_id: `member-${i}`, agent_id: `agent-${i}`,
      response_phase: i === 519 ? "waiting" as const : null,
    }));
    const current = vi.fn(() => roster);
    const reload = vi.fn(async () => {});
    const check = createCompletionCheck(current, reload);
    for (const agent of roster) check.ended(agent.identity);
    await vi.advanceTimersByTimeAsync(5000);
    expect(current).toHaveBeenCalledTimes(1);
    expect(reload).toHaveBeenCalledTimes(1);
    for (const agent of roster) check.ended(agent.identity);
    check.started("agent-519");
    await vi.advanceTimersByTimeAsync(15_000);
    expect(current).toHaveBeenCalledTimes(2);
    expect(reload).toHaveBeenCalledTimes(1);
    check.stop();
  });

  it("gives late completions time to settle and cancels pending work on disconnect", async () => {
    vi.useFakeTimers();
    const roster = experience().agent_sidebar.live_snapshot.agents.map(agent => ({
      ...agent, response_phase: "waiting" as const,
    }));
    let release!: () => void;
    const slow = new Promise<typeof roster>(resolve => { release = () => resolve(roster); });
    const current = vi.fn(async () => roster).mockReturnValueOnce(slow);
    const reload = vi.fn(async () => {});
    const check = createCompletionCheck(current, reload);
    check.ended(roster[0].identity);
    await vi.advanceTimersByTimeAsync(2400);
    check.ended(roster[1].identity);
    await vi.advanceTimersByTimeAsync(150);
    expect(current).toHaveBeenCalledTimes(1);
    check.started(roster[0].identity);
    release();
    await vi.advanceTimersByTimeAsync(0);
    expect(reload).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(3000);
    expect(reload).toHaveBeenCalledTimes(1);
    check.ended(roster[0].identity);
    check.stop();
    await vi.advanceTimersByTimeAsync(5000);
    expect(current).toHaveBeenCalledTimes(2);
    expect(reload).toHaveBeenCalledTimes(1);
  });

  it("paces snapshots across tool bursts without losing the trailing read", () => {
    vi.useFakeTimers();
    const read = vi.fn();
    const refresh = createExperienceRefresh(read);
    for (let i = 0; i < 20; i++) {
      refresh.schedule("activity");
      vi.advanceTimersByTime(185);
    }
    expect(read).toHaveBeenCalledTimes(2);
    vi.advanceTimersByTime(1000);
    expect(read).toHaveBeenCalledTimes(3);
    expect(read).toHaveBeenLastCalledWith("activity");
    refresh.schedule("activity");
    refresh.stop();
    vi.advanceTimersByTime(5000);
    expect(read).toHaveBeenCalledTimes(3);
  });

  it("brings a pending activity refresh forward for permissions, lifecycle or approval changes", () => {
    vi.useFakeTimers();
    const read = vi.fn();
    const refresh = createExperienceRefresh(read);
    expect(experienceSignal("tool_execution_started")).toBe("activity");
    expect(experienceSignal("gating_decision")).toBe("change");
    expect(experienceSignal("member_retired")).toBe("change");
    expect(experienceSignal("content_delta")).toBeNull();
    refresh.schedule("activity");
    vi.advanceTimersByTime(150);
    refresh.schedule("activity");
    vi.advanceTimersByTime(200);
    refresh.schedule();
    refresh.schedule("activity");
    vi.advanceTimersByTime(150);
    expect(read.mock.calls).toEqual([["activity"], ["change"]]);
    vi.advanceTimersByTime(4000);
    expect(read).toHaveBeenCalledTimes(2);
    // A structural event arriving during the initial settle wins too.
    refresh.schedule("activity");
    vi.advanceTimersByTime(100);
    refresh.schedule("change");
    vi.advanceTimersByTime(50);
    expect(read.mock.calls.at(-1)).toEqual(["change"]);
    expect(read).toHaveBeenCalledTimes(3);
  });
});

describe("event-driven panel refresh", () => {
  beforeEach(() => {
    window.localStorage.clear();
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
    window.localStorage.clear();
  });

  it("rechecks a run that the roster still reports open after completion, without polling every panel", async () => {
    seedDock(false);
    const harness = transport();
    let open = true;
    const read = vi.fn(async () => {
      const snapshot = experience();
      const agents = snapshot.agent_sidebar.live_snapshot.agents.map((agent) => ({
        ...agent, addressability: "addressable", response_phase: null,
        progress: { run_state: open ? "run_open" : "idle", in_flight_work: 0 },
      }));
      return { ...snapshot, agent_sidebar: { live_snapshot: { agents } } } as never;
    });
    harness.loadExperience = read;
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    await wait(300);
    const row = () => view.getByTestId(`sidebar-agent:${CHAT}`);
    expect(row().getAttribute("data-live")).toBe("true");
    read.mockClear();
    await act(async () => {
      for (const identity of [CHAT, "identity:agent-001"]) {
        harness.live!({
          id: `end:${identity}`, event: "interaction_complete", identity,
          timestampMs: Date.now(), interactionId: identity, data: {},
        });
      }
    });
    await wait(400);
    expect(read).toHaveBeenCalledTimes(1);
    // The response phase cleared before the owner closed the run.
    expect(row().getAttribute("data-live")).toBe("true");
    open = false;
    await wait(3500);
    expect(row().hasAttribute("data-live")).toBe(false);
    expect(read).toHaveBeenCalledTimes(2);
    await wait(6000);
    expect(read).toHaveBeenCalledTimes(2);
    expect(harness.topologyQueries).toBe(0);
    view.unmount();
  }, 30_000);

  it("never queries topology for a panel in a hidden tab", async () => {
    seedDock(false);
    const harness = transport();
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    await wait(300);
    await agentActivity(harness, 12);
    await wait(4500);
    expect(harness.topologyQueries).toBe(0);
    view.unmount();
  }, 30_000);

  it("does not make the next runtime wait for the previous map or report its late failure", async () => {
    seedDock(true);
    const harness = transport();
    let runtime = "first";
    harness.loadExperience = async () => ({ ...experience(), runtime_id: runtime }) as never;
    const run = harness.executeCommand;
    harness.executeCommand = async input => {
      const firstRead = input.command === "topologyQuery" && harness.topologyQueries === 0;
      const answer = await run(input);
      if (firstRead) throw new Error("Old map disconnected");
      return answer;
    };
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    await wait(300);
    expect(harness.release).toHaveLength(1);
    const previous = harness.release.shift()!;
    runtime = "second";
    await wait(15_000);
    expect(harness.release).toHaveLength(1);
    await act(async () => { harness.release.shift()?.(); });
    expect(view.queryByTestId("topology-error")).toBeNull();
    // Even when the runtime name is the same, this visit has a fresh map.
    runtime = "first";
    await wait(15_000);
    expect(harness.release).toHaveLength(1);
    await act(async () => { harness.release.shift()?.(); });
    await act(async () => { previous(); });
    expect(harness.inFlight).toBe(0);
    expect(view.queryByTestId("topology-error")).toBeNull();
  });

  it("keeps one topology query in flight and coalesces events into trailing queries", async () => {
    seedDock(true);
    const harness = transport();
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    await wait(300);
    await agentActivity(harness, 12);
    expect(harness.maxInFlight).toBe(1);
    expect(harness.topologyQueries).toBe(1);
    // The last frame arrived at 2500 ms. Releasing the initial query at
    // 2700 starts a trailing query covering even that last frame.
    await act(async () => { harness.release.shift()?.(); });
    expect(harness.topologyQueries).toBe(2);
    expect(harness.release).toHaveLength(1);
    await act(async () => { harness.release.shift()?.(); });
    // Pass two full activity intervals, including the pending tick at
    // 4450. A timer that fires after the server went quiet owes no third read.
    await wait(4500);
    expect(harness.release).toHaveLength(0);
    expect(harness.maxInFlight).toBe(1);
    expect(harness.topologyQueries).toBe(2);
    view.unmount();
  }, 30_000);
});

describe("empty shared-console panels", () => {
  beforeEach(() => window.localStorage.clear());
  afterEach(() => window.localStorage.clear());

  function emptyExperience() {
    return {
      ...experience(),
      agent_sidebar: { live_snapshot: { agents: [] } },
      panel_runtimes: [],
      memory: { available: false, can_read: false },
      workgraph: { available: false, can_view: false, can_manage: false },
    };
  }

  it.each(["stay", "hide", "switch"])("scopes delayed memory events to the visible team (%s)", async (action) => {
    const harness = transport();
    harness.loadExperience = async () => ({
      ...experience(),
      panel_runtimes: ["alpha", "beta"].map(key => ({ key, label: key, namespace: key, memory: true, workgraph: true })),
      memory: { available: true, can_read: true },
      workgraph: { available: true, can_view: true, can_manage: false },
    }) as never;
    const run = harness.executeCommand;
    const reads: unknown[] = [];
    harness.executeCommand = async input => {
      // Count full reads, excluding the two one-row permission probes.
      if (input.command === "listMemoryRecords" && !input.params?.scope) reads.push(input.params?.runtime_key);
      return run(input);
    };
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    fireEvent.click(await view.findByRole("button", { name: "Memory" }));
    await view.findByTestId("memory-refresh");
    expect(reads).toContain("alpha");
    vi.useFakeTimers();
    try {
      const burst = async (start: number) => act(async () => {
        for (let i = start; i < start + 5; i++) {
          harness.live?.({
            id: `commit-${i}`, event: "memory.committed", identity: CHAT, interactionId: "memory",
            timestampMs: Date.now(), cursor: `console:${i}`, data: {},
          });
        }
      });
      await burst(2000);
      await wait(100);
      if (action === "hide") {
        await act(async () => { fireEvent.click(view.getByTestId("nav:workgraph")); });
        expect(view.queryByTestId("memory-refresh")).toBeNull();
      }
      if (action === "switch") {
        await act(async () => { fireEvent.change(view.getByRole("combobox", { name: "Memory team" }), { target: { value: "beta" } }); });
        expect(reads).toContain("beta");
        await burst(3000);
      }
      reads.length = 0;
      await wait(150);
      expect(reads).toEqual(action === "stay" ? ["alpha"] : []);
      await wait(100);
      if (action === "switch") expect(reads).toEqual(["beta"]);
    } finally {
      view.unmount();
      vi.useRealTimers();
    }
  });

  it.each(["success", "failure", "denial", "switch"])(
    "shows open WorkGraph rows while the count is pending (%s)", async outcome => {
      const harness = transport();
      harness.loadExperience = async () => ({
        ...experience(),
        panel_runtimes: ["alpha", "beta"].map(key => ({ key, label: key, namespace: key, workgraph: true })),
        workgraph: { available: true, can_view: true, can_manage: false },
      }) as never;
      const run = harness.executeCommand;
      let release!: () => void;
      let alphaCounts = 0;
      harness.executeCommand = async input => {
        if (input.command !== "workgraphSnapshot") return run(input);
        const namespace = input.params?.runtime_key;
        const count = input.params?.limit === 0;
        if (namespace === "alpha" && count && ++alphaCounts === 1) {
          await new Promise<void>(resolve => { release = resolve; });
          if (outcome === "failure") throw new Error("Count failed");
          if (outcome === "denial") throw Object.assign(new Error("Denied"), { rpcError: { code: -32030 } });
        }
        return { command: input.command, accepted: true, result: {
          namespace, captured_at: "2026-11-18T09:00:00Z", event_high_water_mark: 7,
          items: count ? [] : [{ id: "task", title: `Task for ${namespace}`, status: "open", revision: 1 }],
          total_items: !count ? 1 : input.params?.statuses ? 0 : namespace === "alpha" ? 3 : 6,
        } } as never;
      };
      const view = render(<ConsoleApp baseUrl="" transport={harness} />);
      fireEvent.click(await view.findByRole("button", { name: "WorkGraph" }));
      await waitFor(() => expect(alphaCounts).toBe(1));
      fireEvent.click(await view.findByTestId("workgraph-view-toggle:tree"));
      const row = await view.findByTestId("workgraph-panel-item:task");
      expect(row).toHaveTextContent("Task for alpha");
      const scope = () => view.getByTestId("workgraph-scope");
      expect(scope()).toHaveTextContent("1 open item");
      expect(scope()).not.toHaveTextContent(/\d+ finished/);
      if (outcome === "switch") {
        fireEvent.change(view.getByRole("combobox", { name: "Work Graph team" }), { target: { value: "beta" } });
        await waitFor(() => expect(scope()).toHaveTextContent("5 finished items hidden"));
      }
      await act(async () => { release(); });
      if (outcome === "denial") {
        expect(view.getByTestId("workgraph-panel-denied")).toBeTruthy();
        expect(view.queryByText("Task for alpha")).toBeNull();
      } else if (outcome === "switch") {
        expect(scope()).toHaveTextContent("5 finished items hidden");
        expect(view.queryByText("Task for alpha")).toBeNull();
        expect(alphaCounts).toBe(1);
      } else {
        expect(view.getByTestId("workgraph-panel-item:task")).toBe(row);
        if (outcome === "success") expect(scope()).toHaveTextContent("2 finished items hidden");
        else expect(scope()).not.toHaveTextContent(/\d+ finished/);
      }
      view.unmount();
    },
  );

  it.each([
    ["Memory", "Memory team", "listMemoryRecords", "memory-refresh"],
    ["WorkGraph", "Work Graph team", "workgraphSnapshot", "workgraph-panel-refresh"],
  ])("lets %s switch away and back while the initial team read is stuck", async (name, label, command, refresh) => {
    const harness = transport();
    harness.loadExperience = async () => ({
      ...experience(),
      panel_runtimes: ["alpha", "beta"].map(key => ({ key, label: key, namespace: key, memory: true, workgraph: true })),
      memory: { available: true, can_read: true },
      workgraph: { available: true, can_view: true, can_manage: false },
    }) as never;
    const run = harness.executeCommand;
    let release!: () => void;
    let resume!: () => void;
    let alpha = 0;
    harness.executeCommand = async input => {
      if (input.command === command && input.params?.runtime_key === "alpha") {
        alpha++;
        if (alpha === 1) {
          await new Promise<void>(resolve => { release = resolve; });
          if (name === "WorkGraph") throw new Error("Old team request failed");
        } else if (alpha === 2) {
          await new Promise<void>(resolve => { resume = resolve; });
        }
      }
      return run(input);
    };
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    fireEvent.click(await view.findByRole("button", { name }));
    await waitFor(() => expect(alpha).toBe(1));
    const team = () => view.getByRole("combobox", { name: label });
    team().focus();
    fireEvent.change(team(), { target: { value: "beta" } });
    await view.findByTestId(refresh);
    expect(team()).toHaveValue("beta");
    expect(document.activeElement === team()).toBe(true);
    await act(async () => { fireEvent.change(team(), { target: { value: "alpha" } }); });
    expect(alpha).toBeGreaterThan(1);
    expect(team()).toHaveValue("alpha");
    expect(document.activeElement === team()).toBe(true);
    // Focus stays on the loading picker, but a user who tabs away
    // during the wait keeps their new focus when the results arrive.
    const outside = view.getByTestId(`nav:${name.toLowerCase()}`);
    outside.focus();
    await act(async () => { resume(); });
    expect(outside).toHaveFocus();
    const fresh = view.getByTestId(refresh);
    fresh.focus();
    const reads = alpha;
    await act(async () => { release(); });
    expect(alpha).toBe(reads);
    expect(fresh).toHaveFocus();
    expect(view.container.textContent).not.toContain("Old team request failed");
  });

  it("keeps Memory and WorkGraph discoverable without querying a nonexistent team", async () => {
    const harness = transport();
    harness.loadExperience = async () => emptyExperience() as never;
    const execute = vi.fn(harness.executeCommand);
    harness.executeCommand = execute;
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    const memory = await view.findByRole("button", { name: "Memory" });
    fireEvent.click(memory);
    expect(await view.findByText("No teams are running.")).toBeTruthy();
    expect(view.getByText("Finish setting up a team to inspect its memory and work graph.")).toBeTruthy();
    expect(view.queryByRole("combobox", { name: "Memory team" })).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "WorkGraph" }));
    expect(await view.findByRole("heading", { name: "WorkGraph" })).toBeTruthy();
    expect(view.getByText("No teams are running.")).toBeTruthy();
    expect(execute.mock.calls.filter(([input]) => /memory|workgraph/i.test(input.command))).toHaveLength(0);
    view.unmount();
  });

  it.each(["Memory", "WorkGraph"])("opens %s data when the saved team becomes available", async (name) => {
    savePanelRuntimeSelection(window.localStorage, JSON.stringify(["", "refresh-principal"]), "alpha");
    let started = false;
    const harness = transport();
    harness.loadExperience = async () => (started ? {
      ...experience(),
      panel_runtimes: [{ key: "alpha", label: "Alpha", namespace: "alpha", memory: true, workgraph: true }],
      memory: { available: true, can_read: true },
      workgraph: { available: true, can_view: true, can_manage: false },
    } : emptyExperience()) as never;
    const execute = vi.fn(harness.executeCommand);
    harness.executeCommand = execute;
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    fireEvent.click(await view.findByRole("button", { name }));
    expect(await view.findByText("No teams are running.")).toBeTruthy();
    const queries = () => execute.mock.calls.filter(([input]) => /memory|workgraph/i.test(input.command));
    expect(queries()).toHaveLength(0);
    started = true;
    await act(async () => harness.live?.({
      id: `ready:${name}`, event: "member_ready", identity: CHAT,
      timestampMs: Date.now(), cursor: "console:2000", data: {},
    }));
    await waitFor(() => expect(queries().length).toBeGreaterThan(0));
    expect(view.queryByText("No teams are running.")).toBeNull();
    expect(view.getByRole("combobox", { name: name === "Memory" ? "Memory team" : "Work Graph team" })).toHaveValue("alpha");
    // The picker's visible label says team, not mob.
    const picker = view.getByRole("combobox", { name: name === "Memory" ? "Memory team" : "Work Graph team" });
    expect(picker.closest(".cc-field")?.querySelector("label")?.textContent).toBe("Team");
    for (const [input] of queries()) expect(input.params?.runtime_key).toBe("alpha");
    view.unmount();
  });

  it.each([undefined, [{ key: "restricted", label: "Restricted", namespace: "restricted", memory: true, workgraph: true }]])(
    "does not replace missing capability information or denied access with a setup explanation (%j)",
    async (runtimes) => {
      const harness = transport();
      harness.loadExperience = vi.fn(async () => ({
        ...emptyExperience(), panel_runtimes: runtimes,
        memory: { available: true, can_read: false },
        workgraph: { available: true, can_view: false, can_manage: false },
      }) as never);
      const view = render(<ConsoleApp baseUrl="" transport={harness} />);
      await waitFor(() => expect(harness.loadExperience).toHaveBeenCalled());
      expect(view.queryByRole("button", { name: "Memory" })).toBeNull();
      expect(view.queryByRole("button", { name: "WorkGraph" })).toBeNull();
      expect(view.queryByText("No teams are running.")).toBeNull();
      view.unmount();
    },
  );
});

describe("Topology roles root", () => {
  beforeEach(() => window.localStorage.clear());
  afterEach(() => window.localStorage.clear());

  /// The Roles root's name and tooltip for an experience.
  async function rolesRoot(overrides: Record<string, unknown>): Promise<{ name: string | null; title: string | null }> {
    seedDock(true);
    window.localStorage.setItem("meta-console-topology-view", "roles");
    const harness = transport();
    harness.loadExperience = async () => ({
      ...experience(),
      console_config: { title: "Acme Operations Console" },
      agent_sidebar: { ...experience().agent_sidebar, title: "Agents" },
      ...overrides,
    }) as never;
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    await waitFor(() => expect(view.container.querySelector(".topo-roletree__label") !== null).toBe(true));
    const root = view.container.querySelector(".topo-roletree__label");
    const named = { name: root?.textContent ?? null, title: root?.getAttribute("title") ?? null };
    view.unmount();
    window.localStorage.clear();
    return named;
  }

  const withMobId = (mob_id: string) => ({ topology: { live_snapshot: { nodes: [], node_count: 0, mob_id } } });
  const panelRuntime = (label: string) => ({ key: `runtime-${label}`, label, namespace: label, memory: false, workgraph: false });

  it("names the team by the mob id the experience names, in words, never the console's title", async () => {
    expect(await rolesRoot(withMobId("ops-team"))).toEqual({ name: "Ops team", title: "ops-team" });
    expect(await rolesRoot({ runtime_id: "console-aggregator", ...withMobId("foresight-studio") }))
      .toEqual({ name: "Foresight studio team", title: "foresight-studio" });
  });

  it("reads Team when the experience names no mob, whatever its runtime id says", async () => {
    expect(await rolesRoot({ runtime_id: "ops-team" })).toEqual({ name: "Team", title: null });
    expect(await rolesRoot({
      runtime_id: "console-aggregator",
      panel_runtimes: [panelRuntime("foresight-studio")],
    })).toEqual({ name: "Team", title: null });
  });
});

describe("manual memory detail refresh", () => {
  beforeEach(() => window.localStorage.clear());
  afterEach(() => window.localStorage.clear());

  it("refreshes usage in the open record and does not reopen it after Back", async () => {
    const harness = transport();
    harness.loadExperience = async () => ({
      ...experience(),
      panel_runtimes: [
        { key: "alpha", label: "Alpha", namespace: "alpha", memory: true, workgraph: false },
        { key: "beta", label: "Beta", namespace: "beta", memory: true, workgraph: false },
      ],
      memory: { available: true, can_read: true },
    }) as never;
    let count = 0;
    let listQueries = 0;
    let detailError = false;
    let releaseDetail: (() => void) | undefined;
    let delayDetail = false;
    const detailParams: unknown[] = [];
    const record = () => ({
      id: "refresh-record",
      title: "Refresh fixture",
      scope: { scope: "realm", realm: "fixture-realm" },
      kind: "fact",
      trust: "operator",
      status: { status: "active" },
      usage: { injected_count: count, explicit_recall_count: count },
    });
    harness.executeCommand = async (input) => {
      let result = {};
      if (input.command === "listMemoryRecords") {
        listQueries += 1;
        result = { records: [record()], next_cursor: null, realms: ["fixture-realm"] };
      } else if (input.command === "getMemoryRecord") {
        detailParams.push(input.params);
        if (delayDetail) await new Promise<void>((resolve) => { releaseDetail = resolve; });
        if (detailError) throw new Error("record refresh unavailable");
        // Memory given counts the record's ledger rows (the server's wire
        // shape), so each refresh brings one more row as the counters grow.
        const injections = Array.from({ length: count }, (_, index) => ({
          record_id: "refresh-record",
          identity: "router",
          session_key: `sess-${index}`,
          surface: "turn",
          at_ms: Date.now() - (index + 1) * 60_000,
        }));
        result = { realm: "fixture-realm", record: { ...record(), body: "Synthetic fixture." }, chain: [], injections };
      }
      return { command: input.command, accepted: true, result } as never;
    };
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    try {
      fireEvent.click(await view.findByRole("button", { name: "Memory" }));
      fireEvent.click(await view.findByTestId("memory-tab:records"));
      fireEvent.click(await view.findByTestId("memory-record:refresh-record"));
      await waitFor(() => expect(view.getByTestId("memory-detail")).toHaveTextContent(/given to agents 0.*recalled 0/));
      expect(detailParams).toHaveLength(1);

      count = 1;
      fireEvent.click(view.getByTestId("memory-refresh"));
      await waitFor(() => expect(view.getByTestId("memory-detail")).toHaveTextContent(/given to agents 1.*recalled 1/));
      expect(detailParams).toHaveLength(2);
      expect(detailParams[1]).toMatchObject({ runtime_key: "alpha", realm: "fixture-realm", memory_id: "refresh-record" });

      fireEvent.click(view.getByTestId("memory-tab:holdings"));
      const beforeOverviewRefresh = listQueries;
      fireEvent.click(view.getByTestId("memory-refresh"));
      await waitFor(() => expect(listQueries).toBeGreaterThan(beforeOverviewRefresh));
      expect(detailParams).toHaveLength(2);
      fireEvent.click(view.getByTestId("memory-tab:records"));

      detailError = true;
      fireEvent.click(view.getByTestId("memory-refresh"));
      const failure = await view.findByTestId("memory-detail-error");
      expect(failure).toHaveTextContent("record refresh unavailable");
      expect(view.getByTestId("memory-detail")).toContainElement(failure);
      expect(view.queryByTestId("memory-error")).toBeNull();
      expect(view.getByTestId("memory-detail")).toHaveTextContent(/given to agents 1.*recalled 1/);
      expect(view.getByRole("combobox", { name: "Memory team" })).toHaveValue("alpha");

      detailError = false;
      count = 2;
      fireEvent.click(view.getByTestId("memory-refresh"));
      await waitFor(() => expect(view.getByTestId("memory-detail")).toHaveTextContent(/given to agents 2.*recalled 2/));
      expect(view.queryByTestId("memory-detail-error")).toBeNull();
      expect(view.queryByTestId("memory-error")).toBeNull();

      count = 3;
      delayDetail = true;
      const beforeDetail = detailParams.length;
      const refresh = view.getByTestId("memory-refresh");
      refresh.focus();
      fireEvent.click(refresh);
      await waitFor(() => expect(releaseDetail).toBeDefined());
      await act(async () => { fireEvent.click(refresh); });
      expect(detailParams).toHaveLength(beforeDetail + 1);
      expect(refresh).toHaveAttribute("aria-busy", "true");
      expect(refresh).toHaveFocus();
      expect(view.getByTestId("memory-detail")).toHaveTextContent(/given to agents 2.*recalled 2/);
      fireEvent.click(view.getByTestId("memory-tab:holdings"));
      expect(refresh).not.toHaveAttribute("aria-busy");
      await act(async () => releaseDetail?.());
      expect(view.getByTestId("memory-tab:holdings")).toHaveClass("is-active");
      fireEvent.click(view.getByTestId("memory-tab:records"));
      expect(view.getByTestId("memory-detail")).toHaveTextContent(/given to agents 3.*recalled 3/);

      releaseDetail = undefined;
      fireEvent.click(view.getByTestId("memory-refresh"));
      await waitFor(() => expect(releaseDetail).toBeDefined());
      fireEvent.click(view.getByTestId("memory-detail-back"));
      await act(async () => releaseDetail?.());
      expect(view.queryByTestId("memory-detail")).toBeNull();
      expect(view.queryByTestId("memory-detail-error")).toBeNull();
      const beforeListRefresh = listQueries;
      fireEvent.click(view.getByTestId("memory-refresh"));
      await waitFor(() => expect(listQueries).toBeGreaterThan(beforeListRefresh));
      expect(detailParams).toHaveLength(6);
      expect(view.queryByTestId("memory-detail")).toBeNull();

      delayDetail = false;
      fireEvent.click(await view.findByTestId("memory-record:refresh-record"));
      await waitFor(() => expect(view.getByTestId("memory-detail")).toHaveTextContent(/given to agents 3.*recalled 3/));
      delayDetail = true;
      releaseDetail = undefined;
      fireEvent.click(view.getByTestId("memory-refresh"));
      await waitFor(() => expect(releaseDetail).toBeDefined());
      fireEvent.change(view.getByRole("combobox", { name: "Memory team" }), { target: { value: "beta" } });
      expect(view.queryByTestId("memory-detail")).toBeNull();
      fireEvent.change(view.getByRole("combobox", { name: "Memory team" }), { target: { value: "alpha" } });
      await act(async () => releaseDetail?.());
      await view.findByTestId("memory-tab:holdings");
      expect(view.queryByTestId("memory-detail")).toBeNull();
      expect(view.getByRole("combobox", { name: "Memory team" })).toHaveValue("alpha");
    } finally {
      view.unmount();
    }
  });
});
