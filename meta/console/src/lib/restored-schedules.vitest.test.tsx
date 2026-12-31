// @vitest-environment-options {"url":"http://127.0.0.1:8812/console"}
import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ConsoleApp } from "../ConsoleApp";
import type { ConsoleAgent } from "../types";
import type { MetaConsoleTransport, ConsoleCommandRequest, ConsoleCommandResult } from "./headless";
const baseUrl = "http://127.0.0.1:8812";
const identity = "lead:main";
const agent = { identity, member_id: "mk--lead_cmain", agent_id: identity, label: "Producer",
  kind: "member", state: "active", addressable: true, affordances: { can_send_message: true } } as ConsoleAgent;

function mount(n:number,readOnly = false, enabled = false) {
  const send = vi.fn<MetaConsoleTransport["send"]>().mockResolvedValue({ interaction_id: "accepted" } as never);
  const calls: ConsoleCommandRequest[] = [];
  const pending: ((deny: boolean) => void)[] = [];
  const executeCommand = async (input: ConsoleCommandRequest) => {
    if (input.command !== "listSchedules") throw new Error(input.command);
    calls.push(input);
    return new Promise<ConsoleCommandResult>((resolve, reject) => pending.push(deny => deny
      ? reject({rpcError: {data: {kind: "access_denied"}}})
      : resolve({command:input.command, accepted:true, result:{identity, schedules:[]}})));
  };
  const transport: MetaConsoleTransport = {
    loadExperience: async () => ({ runtime_id: "schedule-test", console_policy: { read_only: readOnly },
      console_config: { layout: { initial_agent: identity } }, topology: { live_snapshot: { mob_id: "studio" } },
      agent_sidebar: { live_snapshot: { agents: [agent] } }, activity_feed: { filter_presets: [], active_preset_id: "all" } }) as never,
    loadModules: async () => ({ modules: [] }) as never,
    capabilities: async () => ({ version: "test", methods: ["meta/console/send", "meta/console/timeline","meta/schedule/list"] }) as never,
    queryTimeline: async () => ({ frames: [], available: true }),
    subscribeTimeline: () => () => {}, send, executeCommand,
    upload: async () => ({ blob_id: "blob" }) as never, blobUrl: id => "/blobs/" + id,
  };
  const target = {id: "schedules", kind:"schedules", title:"Schedules"};
  const first={kind:"panel",panelId:"original"};
  const layout=n===1 ? first : {kind:"split",id:"sp",direction:"horizontal",ratio:0.5, first, second:{kind:"panel",panelId:"other"}};
  window.localStorage.setItem("meta-console-dock-state:runtime/realm/principal", JSON.stringify({
    tabs:[{id:"previous",presetId:n===1?"single":"two_columns",layout}],
    panels:["original","other"].slice(0,n).map(id=>({id,mode:"console",target})), activeTabId:"previous",focusedPanelId:"original",
  }));
  render(<ConsoleApp baseUrl={baseUrl} allowScheduleLinks={enabled} storageNamespace="runtime/realm/principal" transport={transport} />);
  return { calls, settle: async (deny: boolean) => act(async () => { pending.splice(0).forEach(f => f(deny)); }) };
}

beforeEach(() => {
  window.history.replaceState(null, "", "/console");
  window.localStorage.clear();
  window.sessionStorage.clear();
  Object.defineProperty(navigator, "locks", { configurable: true, value: {
    request: (_key: string, callback: () => unknown) => Promise.resolve().then(callback),
  } });
  HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  HTMLDialogElement.prototype.close = function () { this.open = false; };
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

it.each([1, 2])("restores %i schedules panes and retries after refusal", async count => {
  const {calls, settle} = mount(count);
  await waitFor(() => expect(screen.queryAllByTestId("schedules-loading")).toHaveLength(count));
  await waitFor(() => expect(calls.length).toBeGreaterThan(0));
  await act(async () => {});
  const initial = calls.length;
  console.log(JSON.stringify({count, initial, requests: calls}));
  expect(calls.every(c => c.automatic && c.params?.identity === identity)).toBe(true);
  await settle(true);
  await waitFor(() => expect(screen.queryAllByText("You may not view any agent's schedules here.")).toHaveLength(count));
  fireEvent.click(screen.getAllByTestId("schedules-refresh")[0]);
  await waitFor(() => expect(calls).toHaveLength(initial + 1));
  await settle(false);
  expect(screen.queryAllByText("You may not view any agent's schedules here.")).toHaveLength(count - 1);
  expect(initial).toBe(1);
});
