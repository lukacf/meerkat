import { act, fireEvent, render, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { IdentityInspectViewState } from "@console-core";
import type { ConsoleAgent } from "../types";
import { parseAgentTools } from "../lib/agent-tools";
import { parseAgentRecord } from "../lib/identity-changes";
import { sessionModels, sessionTools } from "../lib/agent-observations";
import { useIdentityChanges, type IdentityChangesApi } from "../lib/use-identity-changes";
import { AgentDetailsPanel, type AgentWorkItem } from "./AgentDetailsPanel";

const identity = "desk/reviewer";
const session = { identity, sessionId: "session-A" };
const owner = { identity, session_id: session.sessionId };
const routing = {
  ...owner, baseline_model: "base", effective_model: "custom-image",
  active_turn_override: { target_model: "fast" },
  active_operation_override: { target_model: "custom-image" },
  pending_switch_turn: {
    target_model: "review", phase: { phase: "pending_for_boundary" },
    duration: { duration_type: "finite", duration: { duration: "turns", turns: 3 } },
  },
};
const live = { ...owner, tools_source: "live", tools: ["search", "shell", "private_plugin"] };
const agent: ConsoleAgent = { ...owner, member_id: identity, agent_id: identity, label: "Reviewer", kind: "identity" };
const view: IdentityInspectViewState = {
  identity, state: "active", addressability: "addressable", labels: {},
  continuity: { session_id: session.sessionId, generation: 1 },
};
const spec = { profile: "reader", spec_digest: "digest" };
const record = parseAgentRecord({ ...spec, name: identity, model: "configured", model_override: "configured" })!;

function families(digest = spec.spec_digest) {
  const active = { source: "live", state: "on" };
  return {
    kind: "tools" as const,
    tools: parseAgentTools({ ...spec, spec_digest: digest, units: [
      { kind: "family", id: "search", active, tools: ["search"], usable: { state: "yes" } },
      { kind: "family", id: "shell", active, tools: ["shell"], usable: { state: "no", reason: "profile_denies" } },
      { kind: "family", id: "other", active, tools: ["yesterday"], usable: { state: "yes" } },
      { kind: "family", id: "plugin", active: { ...active, source: "recorded" }, tools: ["private_plugin"], usable: { state: "yes" } },
    ] }, { name: identity })!,
  };
}

function reads(overrides: Partial<IdentityChangesApi> = {}) {
  return {
    flags: { available: false, canCreate: false, canChange: false, canRemove: false },
    revision: 0, pending: [], ended: [],
    loadObservedRecord: vi.fn(async () => record),
    loadRoutingStatus: vi.fn(async () => routing),
    loadResolvedTools: vi.fn(async () => live),
    loadObservedTools: vi.fn(async () => families()),
    loadRecord: vi.fn(), loadTools: vi.fn(), change: vi.fn(), plan: vi.fn(),
    ...overrides,
  } as IdentityChangesApi;
}

function pane(api: IdentityChangesApi, inspect = view, roster = agent, asleepTeam?: string, work?: AgentWorkItem[]) {
  return <AgentDetailsPanel identity={identity} agent={roster} inspect={inspect} stateLabel="active" actions={{}}
    identityChanges={{ api, controls: { edit: false, archive: false, remove: false } }} asleepTeam={asleepTeam} work={work} />;
}

function facts(root: HTMLElement) {
  const panel = within(root).getByTestId(`inspect-model-tools:${identity}`);
  return {
    check: () => fireEvent.click(within(panel).getByRole("button", { name: "Check model and tools" })),
    value: (label: string) => within(panel).getByText(label, { selector: "dt" }).nextElementSibling?.textContent,
    ready: () => within(panel).findByText(/Each result reflects/),
  };
}

describe("checking a session in Agent Details", () => {
  it("uses the requested team and no-wake mode for all four reads with a read-only caller", async () => {
    const run = vi.fn(async (command: string) => {
      if (command === "getAgentRecord") return { ...spec, name: identity, instructions: [], model: "profile-default" };
      if (command === "getRoutingStatus") return routing;
      if (command === "getResolvedTools") return live;
      return { ...spec, units: [] };
    });
    function Details() {
      const api = useIdentityChanges({
        flags: { available: false, canCreate: false, canChange: false, canRemove: false },
        readable: true, toolsReadable: true, routingReadable: true, resolvedReadable: true,
        onChanged: vi.fn(), run,
      });
      return api ? pane(api) : null;
    }
    const page = render(<Details />);
    const ui = facts(page.container);
    expect(run).not.toHaveBeenCalled();
    ui.check();
    await ui.ready();
    expect(ui.value("Configured model")).toBe("profile-default (Profile default)");
    expect(run).toHaveBeenCalledTimes(4);
    for (const method of ["getRoutingStatus", "getResolvedTools"]) {
      expect(run).toHaveBeenCalledWith(method, { identity }, identity, { automatic: true });
    }
    for (const method of ["getAgentRecord", "getAgentTools"]) {
      expect(run).toHaveBeenCalledWith(method, { name: identity }, identity, { automatic: true });
    }
  });

  it("works with session-only reads without offering changes or inventing a configured model", async () => {
    const page = render(
      <AgentDetailsPanel identity={identity} agent={agent} inspect={view} stateLabel="active" actions={{}}
        identityChanges={null} observationApi={{ loadRoutingStatus: async () => routing, loadResolvedTools: async () => live }}
      />,
    );
    const ui = facts(page.container);
    ui.check();
    await ui.ready();
    expect(ui.value("Configured model")).toBe("Unknown");
    expect(ui.value("Effective model")).toBe("custom-image");
    expect(ui.value("Live tools")).toContain("private_plugin");
    expect(ui.value("Usable tools")).toBe("Unknown");
    fireEvent.click(page.getByTestId(`inspect-menu:${identity}`));
    expect(page.getByTestId("inspect-menu:technical-ids")).toBeTruthy();
    for (const action of ["edit", "archive", "remove", "respawn", "reset", "retire"]) {
      expect(page.queryByTestId(`inspect-action:${identity}:${action}`)).toBeNull();
    }
  });

  it("reads only on request, keeps model sources distinct and checks family usability independently", async () => {
    const api = reads();
    const page = render(pane(api));
    const ui = facts(page.container);
    const checks = [api.loadObservedRecord, api.loadRoutingStatus, api.loadResolvedTools, api.loadObservedTools];
    for (const check of checks) expect(check).not.toHaveBeenCalled();
    ui.check();
    await ui.ready();
    for (const check of checks) expect(check).toHaveBeenCalledExactlyOnceWith(identity);
    expect(ui.value("Configured model")).toBe("configured (Agent override)");
    expect(ui.value("Session baseline")).toBe("base");
    expect(ui.value("Effective model")).toBe("custom-image");
    expect(ui.value("Session provider")).toBe("Unknown");
    expect(ui.value("Turn override")).toBe("fast");
    expect(ui.value("Operation override")).toBe("custom-image");
    expect(ui.value("Pending switch")).toBe("review · pending for boundary · 3 turns");
    expect(ui.value("Live tools")).toBe("search, shell, private_plugin");
    expect(ui.value("Search")).toBe("Usable");
    expect(page.container.textContent).toContain("Not usable · the profile denies it");
    expect(ui.value("Other")).toBe("Unknown");
    expect(ui.value("Plugin")).toBe("Unknown");
    page.rerender(pane(api, { ...view }));
    for (const check of checks) expect(check).toHaveBeenCalledTimes(1);
    for (const unsafe of [api.loadRecord, api.loadTools, api.change, api.plan]) expect(unsafe).not.toHaveBeenCalled();
  });

  it("distinguishes a recorded build, an unbuilt member and a live empty list", async () => {
    const loadResolvedTools = vi.fn()
      .mockResolvedValueOnce({ ...live, tools_source: "recorded", record_revision: 9, published_at_ms: Date.now() - 3000 })
      .mockResolvedValueOnce({ ...owner, tools_source: "no_build_recorded", tools: [] })
      .mockResolvedValueOnce({ ...live, tools: [] });
    const page = render(pane(reads({ loadResolvedTools })));
    const ui = facts(page.container);
    ui.check();
    await ui.ready();
    expect(ui.value("Live tools")).toBe("Unknown");
    expect(ui.value("Last recorded build")).toBe("search, shell, private_plugin");
    expect(ui.value("Tool record revision")).toBe("9");
    expect(ui.value("Usable tools")).toBe("Unknown");
    ui.check();
    await ui.ready();
    expect(ui.value("Last recorded build")).toBe("No build recorded");
    expect(ui.value("Live tools")).toBe("Unknown");
    expect(page.container.textContent).not.toContain("private_plugin");
    ui.check();
    await ui.ready();
    expect(ui.value("Live tools")).toBe("None");
    expect(page.container.textContent).not.toContain("No build recorded");
  });

  it("withholds mismatched observations and recovers after an unavailable read", async () => {
    const api = reads({
      loadObservedRecord: vi.fn().mockResolvedValueOnce({ ...record, name: "reviewer" }).mockResolvedValue(record),
      loadObservedTools: async () => families("other-digest"),
      loadRoutingStatus: vi.fn().mockRejectedValueOnce(new Error("internal")).mockResolvedValue({ ...routing, session_provider: "self_hosted" }),
      loadResolvedTools: vi.fn().mockResolvedValueOnce({ ...live, session_id: "other" }).mockResolvedValue(live),
    });
    const page = render(pane(api));
    const ui = facts(page.container);
    ui.check();
    await ui.ready();
    for (const label of ["Configured model", "Session baseline", "Live tools", "Usable tools", "Turn override"]) {
      expect(ui.value(label)).toBe("Unknown");
    }
    expect(page.container.textContent).not.toContain("private_plugin");
    expect(page.container.textContent).not.toContain("internal");
    ui.check();
    await ui.ready();
    expect(ui.value("Session provider")).toBe("self_hosted");
    expect(ui.value("Live tools")).toContain("private_plugin");
    expect(ui.value("Usable tools")).toBe("Unknown");
  });

  it("does not use a roster alone, a moved binding or an unobserved session", () => {
    const api = reads();
    const page = render(pane(api, { ...view, continuity: {} }));
    const check = () => page.queryByRole("button", { name: "Check model and tools" });
    expect(check()).toBeNull();
    page.rerender(pane(api, { ...view, identity: "reviewer" }));
    expect(check()).toBeNull();
    page.rerender(pane(api, view, { ...agent, session_id: "moved" }));
    expect(check()).toBeNull();
    page.rerender(pane(api, view, { ...agent, generation: 2 }));
    expect(check()).toBeNull();
    page.rerender(pane(api, { ...view, unobserved: { fields: [], reason: "refresh_pending" } }));
    expect(check()).toBeNull();
    page.rerender(pane(api, view, agent, "Desk"));
    expect(check()).toBeNull();
    expect(api.loadResolvedTools).not.toHaveBeenCalled();
  });

  it("discards old session results, including a tool list still in flight, and invalidates on revision change", async () => {
    let resolve!: (value: unknown) => void;
    const slow = new Promise(done => { resolve = done; });
    const api = reads({ loadResolvedTools: () => slow });
    const page = render(pane(api));
    const ui = facts(page.container);
    ui.check();
    await waitFor(() => expect(ui.value("Effective model")).toBe("custom-image"));
    page.rerender(pane(api, { ...view, continuity: { session_id: "B" } }, { ...agent, session_id: "B" }));
    await act(async () => resolve(live));
    expect(page.container.textContent).not.toContain("custom-image");
    expect(page.container.textContent).not.toContain("private_plugin");
    page.rerender(pane(api));
    ui.check();
    await ui.ready();
    expect(ui.value("Live tools")).toContain("private_plugin");
    page.rerender(pane({ ...api, revision: 1 }));
    expect(page.container.textContent).not.toContain("private_plugin");
  });

  it("invalidates on moved work without automatically repeating any read", async () => {
    const api = reads();
    const work = [{ id: "item", status: "in_progress", title: "Review" }];
    const page = render(pane(api, view, agent, undefined, work));
    const ui = facts(page.container);
    ui.check();
    await ui.ready();
    expect(ui.value("Live tools")).toContain("private_plugin");
    page.rerender(pane(api, view, agent, undefined, []));
    expect(page.container.textContent).not.toContain("private_plugin");
    expect(page.container.textContent).toContain("Unknown until checked");
    expect(api.loadResolvedTools).toHaveBeenCalledTimes(1);
  });

  it("never promotes stale or malformed observations to a live answer", () => {
    for (const mismatch of [{ identity: "reviewer" }, { session_id: "stale" }, { session_id: undefined }]) {
      expect(sessionModels({ ...routing, ...mismatch }, session)).toBeNull();
      expect(sessionTools({ ...live, ...mismatch }, session)).toBeNull();
    }
    for (const invalid of [{ tools_source: "future" }, { tools_source: undefined }, { tools: [5] }, { record_revision: 1 }]) {
      expect(sessionTools({ ...live, ...invalid }, session)).toBeNull();
    }
    expect(sessionModels({ ...routing, effective_model: null }, session)).toBeNull();
    expect(sessionModels({ ...owner, baseline_model: "base", effective_model: "gpt-5.5" }, session)).toMatchObject({
      effective: "gpt-5.5", provider: "Unknown", turn: "None", operation: "None", pending: "None",
    });
  });
});
