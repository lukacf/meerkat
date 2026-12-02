import React from "react";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ConsoleApp } from "../ConsoleApp";
import { createTwoRootGateway, ensureAbortSignalAny, HOSTED_MOB, type TwoRootGateway } from "./fixtures/two-root-gateway";

// An agent's Inbox section on a gateway that hosts a team beside the
// console's own. The gateway serves the read for the agents of a door's own
// mob and for the agents of a team nested under the launch mob: the Details
// pane of a hosted team's agent has the section and its read names that
// agent's door; the pane of an agent of a team nested under the launch mob
// has it too, and its read names the agent by its team and its name there;
// the pane of an agent of a team nested under a hosted team has no section
// and sends no read.

vi.mock("./use-voice-controller", () => ({
  useVoiceController: vi.fn(() => ({ voice: null, state: { phase: "idle", target: null, microphoneMuted: false, speakerMuted: false, error: null, notice: null } })),
}));
vi.mock("../mcp-apps/native-host", () => ({
  createNativeMcpAppsHost: vi.fn(() => ({ sandboxProxyUrl: "https://sandbox.test/sandbox.html", resolve: async () => null })),
}));

const HOSTED_MEMBER = "support/reviewer";
const NESTED_MEMBER = "research/scout";
const HOSTED_NESTED_MEMBER = "support/support-lab/tester";
const DOCK_KEY = 'meta-console-dock-state:["","console-storage:v1:two-root"]';
const INBOX = "meta/member_inbox";
const METHODS = ["meta/console/send", "meta/console/query_timeline", "meta/console/whoami", "meta/console/inspect_identity", INBOX];
const WAIT = { timeout: 5_000 };
const ROW_BOUND_MS = 30_000;

const settle = (ms = 300) => act(async () => { await new Promise((resolve) => window.setTimeout(resolve, ms)); });

/** The layout the browser saved: one pane, the Details of `member`. */
function saveDetailsPane(member: string) {
  window.localStorage.setItem(DOCK_KEY, JSON.stringify({
    tabs: [{ id: "tab-1", presetId: "single", layout: { kind: "panel", panelId: "panel-details" } }],
    panels: [{
      id: "panel-details",
      target: { id: `inspect:${member}`, kind: "identity-inspect", identity: member, memberId: member, title: "Details", subtitle: member, iconName: "i-terminal" },
      mode: "console",
    }],
    activeTabId: "tab-1",
    focusedPanelId: "panel-details",
  }));
}

async function start(gateway: TwoRootGateway) {
  vi.stubGlobal("fetch", gateway.fetch);
  render(<ConsoleApp baseUrl="" />);
  await screen.findByTestId("sidebar-mob-state:archive");
  await settle(900);
}

let restoreAbortSignal = () => {};
beforeEach(() => {
  restoreAbortSignal = ensureAbortSignalAny();
  vi.stubGlobal("localStorage", window.localStorage);
  window.localStorage.clear();
  window.sessionStorage.clear();
  let pending = Promise.resolve();
  Object.defineProperty(navigator, "locks", { configurable: true, value: { request: (_key: string, callback: () => unknown) => {
    const next = pending.then(callback); pending = next.then(() => {}, () => {}); return next;
  } } });
});
afterEach(async () => {
  await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 20)); });
  cleanup(); vi.unstubAllGlobals(); restoreAbortSignal();
});

describe("the Inbox section on a gateway that hosts a team beside the console's own", () => {
  it("is there for a hosted team's agent, and its read names that agent's door", async () => {
    const gateway = createTwoRootGateway({ methods: METHODS });
    saveDetailsPane(HOSTED_MEMBER);
    await start(gateway);
    await waitFor(() => {
      if (!screen.queryByTestId(`inspect-inbox:${HOSTED_MEMBER}`)) throw new Error("the Inbox section is not shown yet");
      if (gateway.calls(INBOX).length === 0) throw new Error("the inbox is not read yet");
    }, WAIT);
    const reads = gateway.calls(INBOX).map((request) => ({ identity: request.params?.identity, mob_id: request.params?.mob_id }));
    expect(reads.every((read) => read.identity === "reviewer" && read.mob_id === HOSTED_MOB)).toBe(true);
  }, ROW_BOUND_MS);

  it("is there for an agent of a team nested under the launch mob, and its read names the agent by its team and name", async () => {
    const gateway = createTwoRootGateway({ methods: METHODS });
    saveDetailsPane(NESTED_MEMBER);
    await start(gateway);
    await waitFor(() => {
      if (!screen.queryByTestId(`inspect-inbox:${NESTED_MEMBER}`)) throw new Error("the Inbox section is not shown yet");
      if (gateway.calls(INBOX).length === 0) throw new Error("the inbox is not read yet");
    }, WAIT);
    const reads = gateway.calls(INBOX).map((request) => ({ identity: request.params?.identity, mob_id: request.params?.mob_id }));
    expect(reads.every((read) => read.identity === NESTED_MEMBER && read.mob_id === undefined)).toBe(true);
  }, ROW_BOUND_MS);

  it("is not there for an agent of a team nested under a hosted team, and no read is sent", async () => {
    const gateway = createTwoRootGateway({ methods: METHODS });
    saveDetailsPane(HOSTED_NESTED_MEMBER);
    await start(gateway);
    await waitFor(() => {
      if (!screen.queryByTestId(`inspect-panel:${HOSTED_NESTED_MEMBER}`)) throw new Error("the Details pane is not shown yet");
    }, WAIT);
    await settle(600);
    expect(screen.queryByTestId(`inspect-inbox:${HOSTED_NESTED_MEMBER}`)).toBe(null);
    expect(gateway.calls(INBOX)).toEqual([]);
  }, ROW_BOUND_MS);

  it("is not there for an agent of a team the list shows not loaded, and no read is sent to wake it", async () => {
    const gateway = createTwoRootGateway({ methods: METHODS, hostedState: "dormant" });
    saveDetailsPane(HOSTED_MEMBER);
    await start(gateway);
    await waitFor(() => {
      if (!screen.queryByTestId(`inspect-panel:${HOSTED_MEMBER}`)) throw new Error("the Details pane is not shown yet");
    }, WAIT);
    await settle(600);
    expect(screen.queryByTestId(`inspect-inbox:${HOSTED_MEMBER}`)).toBe(null);
    expect(gateway.calls(INBOX)).toEqual([]);
  }, ROW_BOUND_MS);
});
