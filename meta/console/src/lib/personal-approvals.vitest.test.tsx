import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ConsoleApp } from "../ConsoleApp";
import type { ConsoleWhoami, MetaConsoleTransport } from "./headless";

// Personal approval cards: the console says whether a request waits for the
// signed-in person, and a request decided elsewhere says who decided it.

const identity = "identity:approvals-agent";
const pendingRequest = (id: string, approver?: string) => ({
  pending_id: id, action_id: `action-${id}`, action: `Request ${id}`, origin: { identity }, risk_tier: "r2",
  ...(approver ? { requested_approver: approver } : {}),
});

function gateway(viewer: ConsoleWhoami) {
  let pending = [pendingRequest("p-owners", "team:owners"), pendingRequest("p-finance", "team:finance"), pendingRequest("p-open")];
  let audit: unknown[] = [];
  const fake: MetaConsoleTransport = {
    loadExperience: async () => ({
      runtime_id: "approvals-test", storage_scope: "console-storage:v1:approvals",
      console_config: { layout: { initial_agent: identity } },
      agent_sidebar: { live_snapshot: { agents: [{ identity, member_id: identity, agent_id: identity, label: "Approvals agent", kind: "member", state: "running", addressable: true, affordances: { can_send_message: true }, model_capabilities: { image_input: false } }] } },
      activity_feed: { filter_presets: [], active_preset_id: "all" },
    }) as never,
    loadModules: async () => ({ modules: [] }) as never,
    capabilities: async () => ({ version: "test", methods: ["meta/console/send", "meta/console/timeline", "meta/gating/pending", "meta/gating/decide", "meta/gating/audit"] }) as never,
    whoami: async () => viewer,
    queryTimeline: async () => ({ frames: [], available: true }),
    subscribeTimeline: () => () => {},
    send: vi.fn(),
    executeCommand: async (input) => {
      if (input.command === "listGatingPending") return { command: input.command, accepted: true, result: { pending } } as never;
      if (input.command === "listGatingAudit") return { command: input.command, accepted: true, result: { entries: audit } } as never;
      return { command: input.command, accepted: true, result: {} } as never;
    },
  };
  return {
    fake,
    decideElsewhere(id: string, decider: string) {
      pending = pending.filter((entry) => entry.pending_id !== id);
      audit = [{ audit_id: `audit-${id}`, pending_id: id, action_id: `action-${id}`, event_type: "approval_decided", outcome: "allowed", risk_tier: "r2", timestamp_ms: Date.now(), detail: { decision: "approve", approver_id: "team:owners", deciding_principal: decider } }, ...audit];
    },
  };
}

const person: ConsoleWhoami = { actorKind: "person", principal: "a@example.test", approverIds: ["team:owners"], canAdminister: false, callerScope: "caller-a" };

beforeEach(() => {
  vi.stubGlobal("localStorage", window.localStorage);
  window.localStorage.clear();
  window.sessionStorage.clear();
});
afterEach(async () => {
  await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 20)); });
  cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals();
});

describe("personal approval cards", () => {
  it("keeps a previous runtime’s audit out of a new runtime during a delayed read", async () => {
    const { fake } = gateway(person);
    const load = fake.loadExperience;
    const execute = fake.executeCommand;
    let runtime = "first";
    let reads = 0;
    let holdFirst = false;
    let releaseFirst!: () => void;
    let releaseSecond!: () => void;
    fake.loadExperience = async (...args) => ({ ...await load(...args), runtime_id: runtime });
    fake.executeCommand = async input => {
      if (input.command !== "listGatingAudit") return execute(input);
      const current = runtime;
      reads++;
      if (current === "second") await new Promise<void>(resolve => { releaseSecond = resolve; });
      else if (holdFirst) await new Promise<void>(resolve => { releaseFirst = resolve; });
      return { command: input.command, accepted: true, result: { entries: [{
        audit_id: current, action_id: "deploy", action: `Release in ${current}`, actor_id: identity,
        timestamp_ms: Date.now(), decision: "approve", outcome: "approved",
      }] } } as never;
    };
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    try {
      render(<ConsoleApp baseUrl="" transport={fake} />);
      fireEvent.click(await screen.findByTestId("nav:gating"));
      fireEvent.click(await screen.findByTestId("gating-tab:audit"));
      const panel = screen.getByTestId("gating-panel");
      await waitFor(() => expect(panel.textContent).toContain("Release in first"));
      holdFirst = true;
      expect(screen.getByTestId("gating-tab:audit")).toHaveAttribute("aria-selected", "true");
      await act(async () => { fireEvent.click(screen.getByTestId("gating-refresh")); });
      expect(screen.getByTestId("gating-refresh")).toHaveAttribute("aria-busy", "true");
      expect(releaseFirst).toBeDefined();
      const before = reads;
      runtime = "second";
      await act(async () => { vi.advanceTimersByTime(15_000); });
      await waitFor(() => expect(screen.getByTestId("gating-panel").textContent).not.toContain("Release in first"));
      expect(reads).toBeGreaterThan(before);
      expect(releaseSecond).toBeDefined();
      expect(screen.getByTestId("gating-panel").textContent).not.toContain("No audit items");
      expect(screen.getByTestId("gating-panel").textContent).not.toContain("0 allowed automatically");
      await act(async () => releaseSecond());
      await waitFor(() => expect(screen.getByTestId("gating-panel").textContent).toContain("Release in second"));
      await act(async () => releaseFirst());
      expect(screen.getByTestId("gating-panel").textContent).not.toContain("Release in first");
      expect(screen.getByTestId("gating-panel").textContent).toContain("Release in second");
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps an audit on a temporary failure and removes it when access is denied", async () => {
    const { fake } = gateway(person);
    const execute = fake.executeCommand;
    let mode: "ready" | "failed" | "denied" = "ready";
    fake.executeCommand = async input => {
      if (input.command !== "listGatingAudit") return execute(input);
      if (mode === "failed") throw new Error("temporarily unavailable");
      if (mode === "denied") throw Object.assign(new Error("not allowed"), { rpcError: { code: -32030 } });
      return { command: input.command, accepted: true, result: { entries: [{
        audit_id: "one", action_id: "update", action: "Publish plan", actor_id: identity,
        timestamp_ms: Date.now(), decision: "approve", outcome: "approved",
      }] } } as never;
    };
    render(<ConsoleApp baseUrl="" transport={fake} />);
    fireEvent.click(await screen.findByTestId("nav:gating"));
    fireEvent.click(await screen.findByTestId("gating-tab:audit"));
    const panel = screen.getByTestId("gating-panel");
    await waitFor(() => expect(panel.textContent).toContain("Publish plan"));
    mode = "failed";
    fireEvent.click(screen.getByTestId("gating-refresh"));
    await waitFor(() => expect(screen.getByTestId("gating-audit-error").textContent).toContain("temporarily unavailable"));
    expect(panel.textContent).toContain("Publish plan");
    mode = "denied";
    fireEvent.click(screen.getByTestId("gating-refresh"));
    await waitFor(() => expect(screen.getByTestId("gating-audit-error").textContent).toContain("access"));
    expect(panel.textContent).not.toContain("Publish plan");
    expect(panel.textContent).not.toContain("Showing the ones loaded before");
    expect(panel.textContent).not.toContain("0 allowed automatically");
    expect(panel.textContent).not.toContain("No audit items");
    mode = "ready";
    fireEvent.click(within(screen.getByTestId("gating-audit-error")).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(panel.textContent).toContain("Publish plan"));
    expect(screen.queryByTestId("gating-audit-error")).toBeNull();
  });

  it("needs_you_counts_only_requests_for_you", async () => {
    const { fake } = gateway(person);
    render(<ConsoleApp baseUrl="" transport={fake} />);
    // The request routed to another approver waits for them, not for you.
    expect(await screen.findByRole("button", { name: "Needs you, 2 pending approvals" })).toBeTruthy();
  });

  it("the sidebar's Approvals count is the Needs you count", async () => {
    const { fake } = gateway(person);
    render(<ConsoleApp baseUrl="" transport={fake} />);
    expect(await screen.findByRole("button", { name: "Needs you, 2 pending approvals" })).toBeTruthy();
    await waitFor(() => expect(screen.getByTestId("nav-badge:gating").textContent).toBe("2"));
  });

  it("card_marks_for_you_and_decided_by", async () => {
    const { fake, decideElsewhere } = gateway(person);
    render(<ConsoleApp baseUrl="" transport={fake} />);
    fireEvent.click(await screen.findByRole("button", { name: /^Needs you/ }));
    const routedToYou = await screen.findByTestId("gating-pending:p-owners");
    expect(within(routedToYou).getByText("For you")).toBeVisible();
    await waitFor(() => expect((within(routedToYou).getByTestId("gating-action:p-owners:approve") as HTMLButtonElement).disabled).toBe(false));
    const unrouted = screen.getByTestId("gating-pending:p-open");
    expect(within(unrouted).getByText("For you")).toBeVisible();
    const elsewhere = screen.getByTestId("gating-pending:p-finance");
    expect(within(elsewhere).getByText("Waiting for team:finance")).toBeVisible();
    expect(within(elsewhere).queryByTestId("gating-action:p-finance:approve")).toBeNull();
    // Someone else decides the request routed to you: its card stays, saying who.
    decideElsewhere("p-owners", "b@example.test");
    fireEvent.click(screen.getByTestId("gating-refresh"));
    const tombstone = await screen.findByTestId("gating-departed:p-owners");
    expect(tombstone).toHaveTextContent("Approved by b@example.test");
    expect(within(tombstone).queryByRole("button", { name: "Approve" })).toBeNull();
  });

  it("marks nothing for a caller who cannot decide, and still says whom a routed request waits for", async () => {
    const { fake } = gateway({ actorKind: "anonymous", approverIds: [], canAdminister: false, callerScope: "caller-open" });
    render(<ConsoleApp baseUrl="" transport={fake} />);
    // Only the request routed to no one may need this caller (through the host).
    fireEvent.click(await screen.findByRole("button", { name: "Needs you, 1 pending approval" }));
    const unrouted = await screen.findByTestId("gating-pending:p-open");
    expect(within(unrouted).queryByText("For you")).toBeNull();
    expect(within(screen.getByTestId("gating-pending:p-finance")).getByText("Waiting for team:finance")).toBeVisible();
  });
});
