/**
 * An agent's inbox in the stock console: the details pane of an agent of
 * the console's own team reads it where the gateway advertises
 * `meta/member_inbox`, names the agent as `identity`, and shows what the
 * gateway answered. Where the gateway does not advertise the read, the pane
 * has no Inbox section and sends nothing.
 */
import React from "react";
import { act, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { ConsoleApp } from "../ConsoleApp";
import { CONSOLE_RPC_METHODS } from "./contract";
import { CONSOLE_COMMAND_NAMES, type MetaConsoleTransport } from "./headless";

const AGENT = "alpha";
const SCOPE = "inbox-principal";
const WAIT = { timeout: 5_000 };
const ROW_BOUND_MS = 30_000;

interface Harness extends MetaConsoleTransport {
  methods: string[];
  commands: Array<{ command: string; params: Record<string, unknown> }>;
}

function transport(): Harness {
  const harness: Harness = {
    methods: Object.values(CONSOLE_RPC_METHODS),
    commands: [],
    loadExperience: async () => ({
      contract_version: "test",
      runtime_id: "inbox-runtime",
      storage_scope: SCOPE,
      console_config: {},
      console_policy: {},
      runtime_capabilities: { can_spawn_members: false, can_send_messages: true, can_retire_members: true },
      agent_sidebar: {
        live_snapshot: {
          agents: [{
            identity: AGENT,
            member_id: AGENT,
            agent_id: AGENT,
            label: "Alpha",
            kind: "mob_agent",
            role: "worker",
            state: "active",
            addressable: true,
            affordances: { can_send_message: true, can_retire: true },
            model_capabilities: { image_input: false },
          }],
        },
      },
      activity_feed: { filter_presets: [], active_preset_id: "all" },
    }) as never,
    loadModules: async () => ({ modules: [] }) as never,
    capabilities: async () => ({ version: "test", methods: harness.methods }) as never,
    queryTimeline: async () => ({ frames: [], available: true }) as never,
    subscribeTimeline: () => () => undefined,
    send: async (input) => ({ interaction_id: "sent", identity: input.identity, cursor: "console:x" }) as never,
    executeCommand: async (input) => {
      const params = (input.params || {}) as Record<string, unknown>;
      harness.commands.push({ command: input.command, params });
      if (input.command === CONSOLE_COMMAND_NAMES.readMemberInbox) {
        const none = { state: "observed", value: [] };
        return {
          command: input.command,
          accepted: true,
          result: {
            mob_id: "launch",
            agent_identity: AGENT,
            completeness: "may_be_incomplete",
            queued: none,
            waiting: none,
            running: none,
            delivered: { state: "not_observed", cause: "no_comms_runtime" },
            ended: { state: "hidden" },
            senders: [],
          },
        } as never;
      }
      if (input.command === CONSOLE_COMMAND_NAMES.listSchedules) {
        return { command: input.command, accepted: true, result: { identity: AGENT, schedules: [] } } as never;
      }
      return { command: input.command, accepted: true, result: {} } as never;
    },
  };
  return harness;
}

function seedDock(): void {
  window.localStorage.setItem(`meta-console-dock-state:${JSON.stringify(["", SCOPE])}`, JSON.stringify({
    tabs: [{ id: "tab-1", presetId: "single", layout: { kind: "panel", panelId: "panel-1" } }],
    panels: [{
      id: "panel-1",
      mode: "console",
      target: { id: `inspect:${AGENT}`, kind: "identity-inspect", title: "Alpha Details", identity: AGENT, memberId: AGENT },
    }],
    activeTabId: "tab-1",
    focusedPanelId: "panel-1",
  }));
}

/** The words under a test id, once it is shown. */
async function wordsOf(view: ReturnType<typeof render>, testId: string): Promise<string> {
  let words = "";
  await waitFor(() => {
    const found = view.queryByTestId(testId);
    if (!found) throw new Error(`${testId} is not shown yet`);
    words = found.textContent ?? "";
  }, WAIT);
  return words;
}

describe("an agent's inbox in the console", () => {
  beforeEach(() => {
    window.localStorage.clear();
    seedDock();
  });
  afterEach(() => window.localStorage.clear());

  it("reads the inbox of an agent of the console's own team by identity and shows the answer", async () => {
    const harness = transport();
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    await wordsOf(view, `inspect-panel:${AGENT}`);
    expect(await wordsOf(view, `inspect-inbox-incomplete:${AGENT}`)).toContain("May be incomplete.");
    expect(await wordsOf(view, `inspect-inbox-queued:${AGENT}`)).toContain("Nothing is queued.");
    expect(await wordsOf(view, `inspect-inbox-delivered:${AGENT}`)).toContain("Not read: the agent has no message queue here.");
    expect(await wordsOf(view, `inspect-inbox-ended:${AGENT}`)).toContain("Not shown to you.");
    const reads = harness.commands.filter((entry) => entry.command === CONSOLE_COMMAND_NAMES.readMemberInbox);
    expect(reads.length > 0).toBe(true);
    // The pane names the agent and nothing else: no mob, and no word of
    // what the person may see.
    expect(reads.every((entry) => JSON.stringify(entry.params) === JSON.stringify({ identity: AGENT }))).toBe(true);
    view.unmount();
  }, ROW_BOUND_MS);

  it("has no Inbox section and sends no read where the gateway does not offer it", async () => {
    const harness = transport();
    harness.methods = Object.values(CONSOLE_RPC_METHODS).filter((method) => method !== CONSOLE_RPC_METHODS.memberInbox);
    const view = render(<ConsoleApp baseUrl="" transport={harness} />);
    await wordsOf(view, `inspect-panel:${AGENT}`);
    // The schedules of the same pane are read after the same capabilities
    // answer: once they show, the pane has decided what it offers.
    await wordsOf(view, `schedules:${AGENT}`);
    await act(async () => { await Promise.resolve(); });
    expect(view.queryByTestId(`inspect-inbox:${AGENT}`)).toBe(null);
    expect(harness.commands.some((entry) => entry.command === CONSOLE_COMMAND_NAMES.readMemberInbox)).toBe(false);
    view.unmount();
  }, ROW_BOUND_MS);
});
