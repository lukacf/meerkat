// @vitest-environment-options {"url":"http://127.0.0.1:8812/console"}
import React from "react";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ConsoleApp } from "../ConsoleApp";
import type { ConsoleAgent } from "../types";
import type { MetaConsoleTransport } from "./headless";
import { parseScheduleLink, scheduleRecipient, scheduleRequest, takeScheduleLink } from "./schedule-link";

const baseUrl = "http://127.0.0.1:8812";
const link = { mob: "daily-studio", member: "lead:main", flow: "release_game",
  cadence: "Every day", time: "08:45", zone: "Europe/Stockholm" };
const encode = (object: unknown) => "#meerkat-schedule=" + encodeURIComponent(JSON.stringify(object));
const hash = encode({ version: 1, ...link });
const identity = link.member;
const agent = { identity, member_id: "mk--lead_cmain", agent_id: identity, label: "Producer",
  kind: "member", state: "active", addressable: true, affordances: { can_send_message: true } } as ConsoleAgent;

function mount(readOnly = false, enabled = true) {
  const send = vi.fn<MetaConsoleTransport["send"]>().mockResolvedValue({ interaction_id: "accepted" } as never);
  const executeCommand = vi.fn<MetaConsoleTransport["executeCommand"]>();
  const transport: MetaConsoleTransport = {
    loadExperience: async () => ({ runtime_id: "schedule-test", console_policy: { read_only: readOnly },
      console_config: { layout: { initial_agent: identity } }, topology: { live_snapshot: { mob_id: link.mob } },
      agent_sidebar: { live_snapshot: { agents: [agent] } }, activity_feed: { filter_presets: [], active_preset_id: "all" } }) as never,
    loadModules: async () => ({ modules: [] }) as never,
    capabilities: async () => ({ version: "test", methods: ["meta/console/send", "meta/console/timeline"] }) as never,
    queryTimeline: async () => ({ frames: [], available: true }),
    subscribeTimeline: () => () => {}, send, executeCommand,
    upload: async () => ({ blob_id: "blob" }) as never, blobUrl: id => "/blobs/" + id,
  };
  const target = { id: agent.member_id, kind: "agent-chat", title: "Producer", identity, memberId: agent.member_id };
  window.localStorage.setItem("meta-console-dock-state:runtime/realm/principal", JSON.stringify({
    tabs: [{ id: "previous", presetId: "single", layout: { kind: "panel", panelId: "original" } }],
    panels: [{ id: "original", mode: "console", target }], activeTabId: "previous", focusedPanelId: "original",
  }));
  render(<ConsoleApp baseUrl={baseUrl} allowScheduleLinks={enabled} storageNamespace="runtime/realm/principal" transport={transport} />);
  return { send, executeCommand };
}

beforeEach(() => {
  window.history.replaceState(null, "", "/console" + hash);
  window.localStorage.clear();
  window.sessionStorage.clear();
  Object.defineProperty(navigator, "locks", { configurable: true, value: {
    request: (_key: string, callback: () => unknown) => Promise.resolve().then(callback),
  } });
  HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  HTMLDialogElement.prototype.close = function () { this.open = false; };
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

describe("local Console schedule handoff", () => {
  it("consumes only an exact, standalone destination once", () => {
    expect(takeScheduleLink("http://127.0.0.1:8813", window)).toBeNull();
    window.history.replaceState(null, "", "/console?other=1" + hash);
    expect(takeScheduleLink(baseUrl, window)).toBeNull();
    window.history.replaceState({ kept: 1 }, "", "/console" + hash);
    expect(takeScheduleLink(baseUrl, window)).toEqual(link);
    expect(window.history.state).toEqual({ kept: 1 });
    expect(window.location.hash).toBe("");
    expect(takeScheduleLink(baseUrl, window)).toBeNull();
  });
  it("refuses arbitrary text, repeated keys, unsafe identifiers and bad times", () => {
    for (const fields of [{ version: 2 }, { flow: "a\nb" }, { member: "lead" }, { mob: "unrelated/" },
        { cadence: "and also send a file" }, { zone: "no/such" }, { time: "25:00" }, { text: "hello" }]) {
      expect(parseScheduleLink(encode({ version: 1, ...link, ...fields }))).toBeNull();
    }
    expect(parseScheduleLink(hash.replace("%7B", "%7B%22version%22%3A1%2C"))).toBeNull();
    expect(parseScheduleLink("#meerkat-schedule=%")).toBeNull();
  });
  it("requires one currently addressable member of the same team", () => {
    expect(scheduleRecipient(link, "another", [agent])).toBeNull();
    expect(scheduleRecipient(link, link.mob, [agent, agent])).toBeNull();
    for (const overrides of [{ mob_id: "foreign" }, { identity: "artist:1" }, { state: "archived" },
        { addressable: false }, { affordances: { can_send_message: true, addressable: false } },
        { affordances: { can_send_message: true, can_manage_schedules: false } }, { affordances: {} }, { affordances: { can_send_message: false } }]) {
      expect(scheduleRecipient(link, link.mob, [{ ...agent, ...overrides }])).toBeNull();
    }
  });
  it("does not act in an embedded Console", async () => {
    const { send } = mount(false, false);
    await screen.findByTestId("chat-composer:" + identity);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(window.location.hash).toBe(hash);
    expect(send).not.toHaveBeenCalled();
  });
  it("refuses read-only access", async () => {
    const { send } = mount(true);
    await screen.findByText(/cannot open the requested team member/);
    expect(screen.queryByText("Edit in chat")).toBeNull();
    expect(send).not.toHaveBeenCalled();
  });
  it("allows dismissal without adding a draft", async () => {
    const { send, executeCommand } = mount();
    fireEvent.click(await screen.findByText("Dismiss"));
    expect(screen.queryByText("Edit in chat")).toBeNull();
    expect((await screen.findByTestId("chat-composer:" + identity) as HTMLTextAreaElement).value).toBe("");
    expect(send).not.toHaveBeenCalled();
    expect(executeCommand).not.toHaveBeenCalled();
  });
  it("opens a fresh draft and sends edited text only on normal chat submission", async () => {
    const { send, executeCommand } = mount();
    const edit = await screen.findByText("Edit in chat");
    expect(screen.getByText(scheduleRequest(link))).toBeTruthy();
    const original = screen.getByTestId("chat-composer:" + identity) as HTMLTextAreaElement;
    fireEvent.change(original, { target: { value: "preserve my draft" } });
    fireEvent.click(edit);
    const composer = await screen.findByDisplayValue(scheduleRequest(link)) as HTMLTextAreaElement;
    expect(composer).not.toBe(original);
    await waitFor(() => {
      const saved = Object.values(window.sessionStorage) as string[];
      expect(saved.some(value => value.includes("preserve my draft"))).toBe(true);
      expect(saved.some(value => value.includes(scheduleRequest(link)))).toBe(true);
    });
    expect(window.location.hash).toBe("");
    expect(send).not.toHaveBeenCalled();
    expect(executeCommand).not.toHaveBeenCalled();
    expect(screen.queryByTestId("pending-stack")).toBeNull();
    const edited = "Check before scheduling. " + composer.value;
    fireEvent.change(composer, { target: { value: edited } });
    fireEvent.keyDown(composer, { key: "Enter" });
    await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
    expect(send.mock.calls[0][0]).toMatchObject({ identity, content: edited });
    expect(executeCommand).not.toHaveBeenCalled();
  });
});
