import { act, fireEvent, render, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { IdentityInspectViewState } from "@console-core";
import type { ConsoleAgent } from "../types";
import { parseAgentTools } from "../lib/agent-tools";
import { parseAgentRecord } from "../lib/identity-changes";
import { sessionModels, sessionTools } from "../lib/agent-observations";
import { useIdentityChanges, type IdentityChangesApi } from "../lib/use-identity-changes";
import { AgentDetailsPanel, type AgentWorkItem } from "./AgentDetailsPanel";
import { AgentModelAndTools } from "./AgentModelAndTools";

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

describe("checking an edit against this session", () => {
  const member = { ...agent, mob_id: "desk", role: "reader" };
  const saved = { name: "reviewer", specDigest: "digest", specRevision: 7, state: "committed" };
  const slot = {
    ...spec, identity: "reviewer", mob_id: "desk", session_id: session.sessionId, spec_revision: 7,
    state: "pending", revision: 3, recorded_revision: 3, effective_revision: 2, reason: "awaiting_run_start",
  };
  function fresh(changes = {}, instructions: unknown = slot) {
    return parseAgentRecord({
      ...spec, name: identity, readiness: "live", spec_revision: 7, model: "review",
      instructions: ["Review evidence."], instruction_status: instructions,
      tool_overrides: { tools: ["search"] }, ...changes,
    })!;
  }
  function catalogue(changes = {}, details = {}) {
    const active = { source: "live", state: "on" };
    return { kind: "tools" as const, tools: parseAgentTools({
      ...spec, spec_revision: 7, session_id: session.sessionId, units: [
        { kind: "family", id: "builtins", active, usable: { state: "yes" }, tools: ["search"],
          entries: [{ name: "search", stored: "add", active, usable: { state: "yes" }, ...details }] },
      ], ...changes,
    }, { name: identity })! };
  }
  function detail(api: IdentityChangesApi, expected = saved, roster = member) {
    return <AgentModelAndTools api={api} agent={roster} view={view} identity={identity} expected={expected} />;
  }

  it("compares the three settings independently and never equates a receipt, family or live name with use", async () => {
    const api = reads({
      loadObservedRecord: vi.fn().mockResolvedValueOnce(fresh()).mockResolvedValue(fresh({}, {
        ...slot, state: "effective", effective_revision: 3, reason: undefined,
      })),
      loadRoutingStatus: vi.fn().mockResolvedValueOnce(routing).mockResolvedValue({
        ...owner, baseline_model: "review", effective_model: "review",
      }),
      loadObservedTools: vi.fn().mockResolvedValueOnce(catalogue({}, {
        usable: { state: "no", reason: "grant_required" },
      })).mockResolvedValue(catalogue()),
    });
    const page = render(detail(api));
    const ui = facts(page.container);
    expect(api.loadObservedTools).not.toHaveBeenCalled();
    const row = (name: string) => page.getByTestId(`inspect-${name}:${identity}`);
    ui.check();
    await ui.ready();
    expect(row("model").dataset.state).toBe("pending");
    expect(row("charter").dataset.state).toBe("pending");
    expect(row("charter").textContent).toContain("next run");
    expect(ui.value("Saved instructions")).toBe("Revision 3");
    expect(ui.value("In effect")).toBe("Revision 2");
    expect(row("tools").dataset.state).toBe("blocked");
    expect(ui.value("search")).toContain("Not usable · it needs a grant");
    ui.check();
    await ui.ready();
    for (const name of ["model", "tools", "charter"]) expect(row(name).dataset.state).toBe("in-use");
    expect(ui.value("search")).toBe("Usable");
    expect(ui.value("In effect")).toBe("Revision 3");
    expect(api.change).not.toHaveBeenCalled();
  });

  it("rejects stale settings and delayed answers across profile, work and receipt changes", async () => {
    let finish!: (record: unknown) => void;
    const api = reads({
      loadObservedRecord: vi.fn().mockReturnValueOnce(new Promise(done => { finish = done; }))
        .mockResolvedValueOnce(fresh({ spec_revision: 6 })).mockResolvedValue(fresh()),
    });
    const page = render(detail(api));
    const ui = facts(page.container);
    ui.check();
    page.rerender(detail(api, saved, { ...member, role: "editor" }));
    await act(async () => finish(fresh()));
    expect(page.container.textContent).not.toContain("custom-image");
    page.rerender(detail(api));
    ui.check();
    await ui.ready();
    expect(page.container.textContent).toContain("could not be matched");
    expect(page.container.textContent).not.toContain("Review evidence.");
    ui.check();
    await ui.ready();
    expect(page.container.textContent).toContain("Review evidence.");
    page.rerender(detail(api, { ...saved, specDigest: "another" }));
    expect(page.container.textContent).not.toContain("Review evidence.");
    expect(api.loadObservedRecord).toHaveBeenCalledTimes(3);
  });

  it("does not promise a pending switch for a difference or infer a charter from another session", async () => {
    const api = reads({
      loadObservedRecord: vi.fn().mockResolvedValueOnce(fresh({ model: "base" }, {
        ...slot, state: "blocked", reason: "durability_unavailable",
      })).mockResolvedValue(fresh({}, { ...slot, session_id: "old" })),
    });
    const page = render(detail(api));
    const ui = facts(page.container);
    ui.check();
    await ui.ready();
    expect(page.getByTestId(`inspect-model:${identity}`).dataset.state).toBe("different");
    expect(page.getByTestId(`inspect-charter:${identity}`).dataset.state).toBe("blocked");
    ui.check();
    await ui.ready();
    expect(page.getByTestId(`inspect-charter:${identity}`).dataset.state).toBe("unknown");
  });

  it("requires matching per-tool evidence even for a usable family", async () => {
    const loadObservedTools = vi.fn();
    const page = render(detail(reads({ loadObservedRecord: async () => fresh(), loadObservedTools })));
    const ui = facts(page.container);
    for (const tools of [
      catalogue({ session_id: "old" }), catalogue({ spec_revision: 6 }), catalogue({ spec_revision: null }),
      catalogue({ profile: "elsewhere" }), catalogue({ spec_digest: "old" }), catalogue({ session_id: undefined }),
      catalogue({}, { stored: undefined }), catalogue({}, { active: { source: "recorded", state: "on" } }),
      catalogue({}, { usable: { state: "yes", reason: "grant_required" } }),
      catalogue({}, { usable: { state: "yes", reason: false } }),
      catalogue({}, { active: { source: "live", state: "off" }, usable: { state: "no" } }),
    ]) {
      loadObservedTools.mockResolvedValueOnce(tools);
      ui.check();
      await ui.ready();
      expect(ui.value("search")).toBe("Unknown");
    }
  });

  it("uses only an exact record to report an outstanding runtime switch", async () => {
    const api = reads({
      loadObservedRecord: vi.fn().mockResolvedValueOnce(fresh({ build_release_owed: true }))
        .mockResolvedValueOnce(fresh({ build_release_owed: false }))
        .mockResolvedValueOnce(fresh({ build_release_owed: true, spec_revision: 8 })),
      loadRoutingStatus: async () => ({ ...owner, baseline_model: "old", effective_model: "old" }),
    });
    const page = render(detail(api));
    const ui = facts(page.container);
    ui.check();
    await ui.ready();
    expect(page.getByTestId("inspect-build-pending").textContent).toContain("Switch pending");
    ui.check();
    await ui.ready();
    expect(page.queryByTestId("inspect-build-pending")).toBeNull();
    expect(page.getByTestId(`inspect-model:${identity}`).dataset.state).toBe("different");
    ui.check();
    await ui.ready();
    expect(page.queryByTestId("inspect-build-pending")).toBeNull();
    expect(ui.value("Effective model")).toBe("old");
    expect(ui.value("Configured model")).toBe("Unknown");
  });

  it("keeps an explicitly deferred charter separate from a successful save and a live model", async () => {
    const api = reads({
      loadObservedRecord: async () => fresh({}, { ...slot, state: "effective", reason: undefined, effective_revision: 3 }),
      loadRoutingStatus: async () => ({ ...owner, baseline_model: "review", effective_model: "review" }),
    });
    const receipt = { ...saved, instructions: { kind: "applies_at_next_session" } };
    const page = render(detail(api, receipt));
    const ui = facts(page.container);
    ui.check();
    await ui.ready();
    expect(page.getByTestId(`inspect-model:${identity}`).dataset.state).toBe("in-use");
    expect(page.getByTestId(`inspect-charter:${identity}`).dataset.state).toBe("pending");
    expect(page.container.textContent).toContain("new conversation");
    expect(ui.value("In effect")).toBe("Unknown");
  });

  it("shows an addition missing from the live catalog without assigning a pending grant or a revoked grant", async () => {
    const off = { source: "live", state: "off" };
    const no = { state: "no" };
    const api = reads({
      loadObservedRecord: async () => fresh(),
      loadResolvedTools: async () => ({ ...live, tools: [] }),
      loadObservedTools: async () => catalogue({ units: [{
        kind: "family", id: "builtins", active: off, usable: no, tools: [],
        entries: [{ name: "search", stored: "add", active: off, usable: no }],
      }] }),
    });
    const page = render(detail(api));
    const ui = facts(page.container);
    ui.check();
    await ui.ready();
    expect(ui.value("search")).toBe("Not visible now");
    const tools = page.getByTestId(`inspect-tools:${identity}`);
    expect(tools.dataset.state).toBe("different");
    expect(tools.textContent).not.toMatch(/pending|revoked/i);
  });

  it("rejects conflicting presence, generations and unobserved profile facts", () => {
    const api = reads();
    for (const inspect of [
      { ...view, role: "editor" },
      { ...view, unobserved: { fields: ["role"], reason: "not_observed" } },
      { ...view, generation: 3 },
    ]) {
      const page = render(pane(api, inspect, member));
      expect(page.queryByTestId(`inspect-check:${identity}`)).toBeNull();
      page.unmount();
    }
    expect(api.loadObservedRecord).not.toHaveBeenCalled();
  });
});
