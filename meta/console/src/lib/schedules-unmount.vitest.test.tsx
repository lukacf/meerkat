// @vitest-environment-options {"url":"http://127.0.0.1:8812/console"}
import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ConsoleApp } from "../ConsoleApp";
import { demoScheduleRows } from "../panels/schedule-fixtures";
import type { ConsoleAgent } from "../types";
import type { MetaConsoleTransport, ConsoleCommandRequest, ConsoleCommandResult } from "./headless";

const identity = "lead:main";
const agent = {
  identity, member_id: "mk--lead_cmain", agent_id: identity, label: "Producer",
  kind: "member", state: "active", addressable: true, affordances: { can_send_message: true },
} as ConsoleAgent;
const start = Date.parse("2026-08-03T12:00:00Z");

function mount() {
  const schedule = { ...demoScheduleRows(new Date(start))[0], identity, schedule_id: "test" };
  const calls: ConsoleCommandRequest[] = [];
  const lists: ((phase: string, name: string) => void)[] = [];
  let admin = true;
  let panelRuntime = "alpha";
  let acknowledge!: (accepted: boolean) => void;
  const executeCommand = async (input: ConsoleCommandRequest) => {
    const { command } = input;
    calls.push(input);
    return new Promise<ConsoleCommandResult>((resolve, reject) => {
      if (command === "pauseSchedule") {
        acknowledge = accepted => accepted
          ? resolve({ command, accepted: true, result: { identity } })
          : reject(new Error("Pause failed"));
      } else if (command === "listSchedules") {
        lists.push((phase, name) => resolve({
          command, accepted: true, result: { identity, schedules: [{ ...schedule, phase, name }] },
        }));
      } else throw new Error(command);
    });
  };
  const transport: MetaConsoleTransport = {
    loadExperience: async () => ({
      panel_runtimes: [{ key: panelRuntime, label: panelRuntime }],
      access: { subject: "operator", can_administer: admin },
      runtime_id: "schedule-test", console_policy: { read_only: false },
      console_config: { layout: { initial_agent: identity } }, topology: { live_snapshot: { mob_id: "studio" } },
      agent_sidebar: { live_snapshot: { agents: [agent] } }, activity_feed: { filter_presets: [], active_preset_id: "all" },
    }) as never,
    loadModules: async () => ({ modules: [] }) as never,
    capabilities: async () => ({ version: "test", methods: [
      "meta/console/send", "meta/console/timeline", "meta/schedule/list", "meta/schedule/pause",
      "meta/schedule/resume", "meta/schedule/delete", "meta/schedule/create", "meta/schedule/update",
    ] }) as never,
    queryTimeline: async () => ({ frames: [], available: true }),
    subscribeTimeline: () => () => {}, executeCommand,
    send: async () => ({ interaction_id: "accepted" }) as never,
    upload: async () => ({ blob_id: "blob" }) as never, blobUrl: id => "/blobs/" + id,
  };
  const target = { id: "schedules", kind: "schedules", title: "Schedules" };
  const layout = {
    kind: "split", id: "sp", direction: "horizontal", ratio: 0.5,
    first: { kind: "panel", panelId: "writer" }, second: { kind: "panel", panelId: "peer" },
  };
  window.localStorage.setItem("meta-console-dock-state:runtime/realm/principal", JSON.stringify({
    tabs: [{ id: "previous", presetId: "two_columns", layout }],
    panels: ["writer", "peer"].map(id => ({ id, mode: "console", target })),
    activeTabId: "previous", focusedPanelId: "writer",
  }));
  const app = () => <ConsoleApp baseUrl="http://127.0.0.1:8812" storageNamespace="runtime/realm/principal" transport={transport} />;
  const view = render(app());
  return {
    tick: () => view.rerender(app()),
    commands: () => calls.map(c => c.command),
    pause: (accepted = true) => act(async () => { acknowledge(accepted); }),
    changePanelRuntime: () => act(async () => {
      panelRuntime = "beta";
      await vi.advanceTimersByTimeAsync(15_000);
    }),
    revokeAdmin: () => act(async () => {
      admin = false;
      await vi.advanceTimersByTimeAsync(15_000);
    }),
    replyOldest: (name: string) => act(async () => { lists.shift()!("active", name); }),
    reply: (phase: string, name: string) => act(async () => { lists.splice(0).forEach(f => f(phase, name)); }),
  };
}

beforeEach(() => {
  window.history.replaceState(null, "", "/console");
  window.localStorage.clear();
  window.sessionStorage.clear();
  Object.defineProperty(navigator, "locks", { configurable: true, value: {
    request: (_key: string, callback: () => unknown) => Promise.resolve().then(callback),
  } });
});
afterEach(() => { cleanup(); vi.useRealTimers(); vi.restoreAllMocks(); });

it.each([
  { close: "writer", refresh: "routine" },
  { close: "peer", refresh: "routine" },
  { close: "writer", refresh: "manual" },
])("discards a late $refresh response when the $close closes before Pause settles", async ({ close, refresh }) => {
  const now = vi.spyOn(Date, "now").mockReturnValue(start);
  const { commands, reply, pause, tick } = mount();
  const routine = ["listSchedules"];
  await waitFor(() => expect(commands()).toEqual(routine));
  await reply("active", "Initial report");
  fireEvent.click(screen.getAllByTestId("schedules-view:list")[0]);
  const phases = () => screen.queryAllByTestId("schedules-phase:test").map(e => e.textContent);
  expect(phases()).toEqual(["Active", "Active"]);
  fireEvent.click(screen.getAllByTestId("schedules-pause:test")[0]);
  await waitFor(() => expect(commands()).toEqual([...routine, "pauseSchedule"]));

  if (refresh === "routine") {
    now.mockReturnValue(start + 60_000);
    tick();
  } else {
    fireEvent.click(screen.getAllByTestId("schedules-refresh")[1]);
  }
  await act(async () => {});
  const busy = screen.getAllByTestId("schedules-refresh").map(el => el.getAttribute("aria-busy"));
  expect(busy).toEqual(refresh === "routine" ? ["true", "true"] : [null, "true"]);
  const requests = [...routine, "pauseSchedule", ...(refresh === "routine" ? routine : ["listSchedules"])];
  expect(commands()).toEqual(requests);
  fireEvent.click(screen.getByTestId("pane-close:" + close));
  expect(phases()).toEqual(["Active"]);

  await pause();
  await reply("active", "Delayed pre-pause snapshot");
  expect(screen.queryAllByText("Delayed pre-pause snapshot").length).toBe(0);
  expect(commands()).toEqual([...requests, "listSchedules"]);
  await reply("paused", "Fresh report");
  expect(phases()).toEqual(["Paused"]);
  expect(commands()).toEqual([...requests, "listSchedules"]);
});

it("starts a new read after an access change and ignores the previous visit's reply", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  vi.spyOn(Date, "now").mockReturnValue(start);
  const { commands, reply, replyOldest, revokeAdmin } = mount();
  await waitFor(() => expect(commands()).toEqual(["listSchedules"]));
  await reply("active", "Original");
  fireEvent.click(screen.getAllByTestId("schedules-view:list")[0]);
  expect(screen.getAllByTestId("schedules-phase:test")).toHaveLength(2);
  // Flush async command dispatch before checking the mock. The interval
  // clock is frozen and starting this read need not mutate the DOM.
  await act(async () => { fireEvent.click(screen.getAllByTestId("schedules-refresh")[1]); });
  expect(commands()).toHaveLength(2);
  await revokeAdmin();
  expect(screen.queryAllByTestId("schedules-phase:test")).toHaveLength(0);
  expect(commands()).toEqual(["listSchedules", "listSchedules", "listSchedules"]);
  await replyOldest("Late report from original visit");
  expect(screen.queryAllByText("Late report from original visit")).toHaveLength(0);
  await reply("paused", "New report");
  expect(screen.getAllByTestId("schedules-phase:test").map(e => e.textContent)).toEqual(["Paused", "Paused"]);
});

it("a rejected Pause leaves the peer's independent read valid", async () => {
  vi.spyOn(Date, "now").mockReturnValue(start);
  const { commands, reply, pause } = mount();
  await waitFor(() => expect(commands()).toEqual(["listSchedules"]));
  await reply("active", "Original");
  fireEvent.click(screen.getAllByTestId("schedules-view:list")[0]);
  fireEvent.click(screen.getAllByTestId("schedules-pause:test")[0]);
  await waitFor(() => expect(commands()).toHaveLength(2));
  fireEvent.click(screen.getAllByTestId("schedules-refresh")[1]);
  await waitFor(() => expect(commands()).toHaveLength(3));
  fireEvent.click(screen.getByTestId("pane-close:writer"));
  await pause(false);
  await reply("active", "Peer report");
  expect(screen.getAllByText("Peer report")).toHaveLength(1);
  expect(commands()).toEqual(["listSchedules", "pauseSchedule", "listSchedules"]);
});

it("keeps a schedule draft when only the Memory and WorkGraph runtime changes", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  vi.spyOn(Date, "now").mockReturnValue(start);
  const { commands, reply, changePanelRuntime } = mount();
  await waitFor(() => expect(commands()).toEqual(["listSchedules"]));
  await reply("active", "Original");
  fireEvent.click(screen.getAllByTestId("schedules-new-tool")[0]);
  fireEvent.change(screen.getByTestId("schedule-form-content"), { target: { value: "Keep this draft" } });
  await changePanelRuntime();
  expect(screen.getByDisplayValue("Keep this draft")).toBeTruthy();
  expect(commands()).toEqual(["listSchedules"]);
});
