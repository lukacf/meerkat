import React from "react";
import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ConsoleApp } from "../ConsoleApp";
import type { ConsoleExperience } from "../types";
import { normalizeAgents } from "./agents";
import { createTwoRootGateway, ensureAbortSignalAny } from "./fixtures/two-root-gateway";
import type { MetaConsoleTransport } from "./headless";

const sidebar = { agent_sidebar: { live_snapshot: { agents: [{ identity: "planner", label: "Planner" }] } } };
const status = { identity: "steward", state: "idle", addressability: "addressable" as const, labels: {} };
const statuses = { identity_status: { rows: [status] } };

async function mountRoster(initial: ConsoleExperience) {
  vi.useFakeTimers();
  let roster = initial;
  const loadExperience = vi.fn(async () => roster);
  const loadModules = vi.fn(async () => ({ modules: ["fallback"] }));
  const transport: MetaConsoleTransport = {
    loadExperience,
    loadModules,
    capabilities: async () => ({ methods: [] }),
    queryTimeline: async () => ({ available: true, frames: [] }),
    subscribeTimeline: () => () => {},
    send: async () => { throw new Error("Unexpected send"); },
  };
  await act(async () => { render(<ConsoleApp baseUrl="" transport={transport} />); });
  expect(loadModules).toHaveBeenCalledTimes(1);
  return {
    loadModules,
    async poll(next: ConsoleExperience) {
      roster = next;
      const reads = loadExperience.mock.calls.length;
      await act(async () => { await vi.advanceTimersByTimeAsync(15_000); });
      expect(loadExperience).toHaveBeenCalledTimes(reads + 1);
    },
  };
}

afterEach(() => { vi.useRealTimers(); });

describe("roster refreshes", () => {
  it("updates a single-mob HTTP roster on a live change without another modules request", async () => {
    const restoreSignal = ensureAbortSignalAny();
    const gateway = createTwoRootGateway({ addressing: false });
    vi.stubGlobal("fetch", gateway.fetch);
    const view = render(<ConsoleApp baseUrl="" />);
    try {
      await screen.findByTestId("chat-composer:planner");
      gateway.set({ moreLaunchMembers: ["newcomer"] });
      act(() => { gateway.push({ identity: "planner", kind: "state_changed", payload: {} }); });
      await screen.findByTestId("sidebar-agent:newcomer", {}, { timeout: 3000 });
      expect(gateway.requests.filter(request => request.route === "GET /console/modules")).toHaveLength(1);
    } finally {
      view.unmount();
      vi.unstubAllGlobals();
      restoreSignal();
    }
  });

  it("refreshes sidebar and identity-only rosters without depending on the modules endpoint", async () => {
    const { loadModules, poll } = await mountRoster(sidebar);
    loadModules.mockRejectedValue(new Error("Modules unavailable"));
    await poll(statuses);
    expect(screen.getByTestId("sidebar-agent:identity-only:steward")).toBeInTheDocument();
    await poll(sidebar);
    expect(screen.getByTestId("sidebar-agent:planner")).toBeInTheDocument();
    expect(loadModules).toHaveBeenCalledTimes(1);
  });

  it("reads current modules when the roster empties and continues refreshing module-only rosters", async () => {
    const { loadModules, poll } = await mountRoster(sidebar);
    loadModules.mockResolvedValueOnce({ modules: ["new-module"] });
    await poll({});
    expect(screen.getByTestId("sidebar-agent:new-module")).toBeInTheDocument();
    await poll({});
    expect(screen.getByTestId("sidebar-agent:fallback")).toBeInTheDocument();
    expect(loadModules).toHaveBeenCalledTimes(3);
  });

  it("normalizes each status once while preserving first capabilities and last status for duplicate identities", () => {
    let reads = 0;
    const rows = Array.from({ length: 100 }, (_, i) => ({
      ...status,
      get identity() { reads++; return " member-" + i + " "; },
      model_capabilities: { image_input: true },
    }));
    rows.push({ ...status, identity: "member-1", state: "running", model_capabilities: { image_input: false } });
    const agents = Array.from({ length: 100 }, (_, i) => ({
      identity: "member-" + i,
      ...(i === 2 ? { model_capabilities: { image_input: false } } : {}),
    }));
    const roster = normalizeAgents({ identity_status: { rows }, agent_sidebar: { live_snapshot: { agents } } }, []);
    expect(reads).toBe(100);
    expect(roster[1]).toMatchObject({ state: "running", model_capabilities: { image_input: true } });
    expect(roster[2]?.model_capabilities?.image_input).toBe(false);
  });
});
