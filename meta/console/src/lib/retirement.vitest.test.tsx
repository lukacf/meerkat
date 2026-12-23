import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { ConsoleApp } from "../ConsoleApp";
import { CONSOLE_RPC_METHODS } from "./contract";
import { createTwoRootGateway, ensureAbortSignalAny } from "./fixtures/two-root-gateway";

let restoreAbortSignal = () => {};
beforeEach(() => {
  restoreAbortSignal = ensureAbortSignalAny();
  vi.stubGlobal("localStorage", window.localStorage);
  window.localStorage.clear();
  window.sessionStorage.clear();
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  restoreAbortSignal();
});

type Reply = { error: { code: number; message: string; data: unknown } } | { result: unknown };
const failure = (data: unknown, message = "opaque diagnostic", code = -32000): Reply =>
  ({ error: { code, message, data } });
const retirement = (kind: string) => failure({
  error: kind, kind, retryable: kind !== "mob_retirement_stuck",
  authority_retained: kind !== "mob_retirement_admission_pending",
});

// Exercise the real command, transport, notice and readback. Only the HTTP
// gateway is scripted. Both roots have a member named reviewer.
async function retire(reply: Reply, member = "reviewer", sideChat = false) {
  const gateway = createTwoRootGateway({
    methods: Object.values(CONSOLE_RPC_METHODS),
    affordances: { launch: { can_retire: true }, hosted: { can_retire: true } },
    initialAgent: member,
  });
  const inspection = { answer: { result: { identity: { identity: "reviewer", health: "ready" } } } as Reply | Promise<Reply> };
  vi.stubGlobal("fetch", async (url: RequestInfo | URL, init?: RequestInit) => {
    const response = await gateway.fetch(url, init);
    if (typeof init?.body === "string" && init.body.startsWith("{")) {
      const { id, method } = JSON.parse(init.body);
      if (method === "meta/retire") return Response.json({ jsonrpc: "2.0", id, ...reply });
      if (method === "meta/console/inspect_identity") return Response.json({ jsonrpc: "2.0", id, ...await inspection.answer });
    }
    if (String(url).includes("/console/experience")) {
      const experience = await response.json();
      // The roster says retiring even when the command will be refused.
      for (const row of experience.agent_sidebar.live_snapshot.agents) {
        if (row.identity === member) {
          row.state = "retiring";
          if (sideChat) row.side_chat_of = "planner";
        }
      }
      return Response.json(experience);
    }
    return response;
  });
  const namespace = JSON.stringify(["", "console-storage:v1:two-root"]);
  window.localStorage.setItem(`meta-console-dock-state:${namespace}`, JSON.stringify({
    tabs: [{ id: "tab-1", presetId: "single", layout: { kind: "panel", panelId: "chat" } }],
    panels: [{ id: "chat", target: { id: member, kind: "agent-chat", addressingMode: "identity", memberId: member, identity: member, title: member }, mode: "console" }],
    activeTabId: "tab-1", focusedPanelId: "chat",
  }));
  render(<ConsoleApp baseUrl="" />);
  await screen.findByTestId(`chat-composer:${member}`, undefined, { timeout: 5000 });
  if (sideChat) {
    fireEvent.click(await screen.findByTestId(`side-chat-close:${member}`));
  } else {
    const menu = await screen.findByTestId("conv-menu");
    await act(async () => {
      fireEvent.pointerDown(menu, { button: 0, pointerType: "mouse" });
      fireEvent.click(menu);
    });
    fireEvent.click(await screen.findByTestId("conv-action:retire"));
    fireEvent.click(await screen.findByTestId("conv-confirm-accept:retire"));
  }
  await waitFor(() => expect(gateway.calls("meta/retire")).toHaveLength(1));
  const afterRequest = () => gateway.requests.slice(gateway.requests.indexOf(gateway.calls("meta/retire")[0]) + 1);
  return { gateway, inspection, afterRequest };
}

it.each([
  ["mob_retirement_admission_pending", "didn’t confirm whether it accepted", "status"],
  ["mob_retirement_in_progress", "accepted the retirement request. Teardown was still in progress", "status"],
  ["mob_retirement_stuck", "stuck retirement", "alert"],
])("presents %s and checks the member without reissuing the command", async (kind, words, role) => {
  const { gateway, inspection, afterRequest } = await retire(retirement(kind));
  const notice = await screen.findByTestId("console-retirement-notice");
  expect(notice).toHaveAttribute("role", role);
  expect(notice).toHaveTextContent(words);
  expect(notice).toHaveTextContent("reviewer");
  expect(notice).not.toHaveTextContent("opaque");
  await waitFor(() => expect(notice).toHaveTextContent("last check reported “ready”"));
  expect(afterRequest().some(r => r.route === "GET /console/experience")).toBe(true);
  expect(afterRequest().find(r => r.method === "meta/console/inspect_identity")?.params?.identity).toBe("reviewer");
  expect(screen.queryByTestId("console-action-error")).toBeNull();

  // Unknown can mean hidden. Neither a missing agent nor the roster's
  // “retiring” state supplies settlement.
  inspection.answer = failure({}, "unknown", -32001);
  fireEvent.click(within(notice).getByRole("button", { name: "Check status" }));
  await waitFor(() => expect(notice).toHaveTextContent("couldn’t confirm the agent’s state"));
  expect(notice).toHaveTextContent(words);
  expect(screen.getByTestId("chat-composer:reviewer")).toBeInTheDocument();
  expect(gateway.calls("meta/retire")).toHaveLength(1);
  fireEvent.click(screen.getByTestId("console-retirement-dismiss"));
  expect(screen.queryByTestId("console-retirement-notice")).toBeNull();
}, 15000);

it.each([
  [failure({ error: "internal_error" }, "member retirement remains in progress"), "member retirement remains in progress"],
  [failure({ kind: "mob_retirement_in_progress", authority_retained: false }), "opaque diagnostic"],
  [failure({ kind: "identity_wake_retryable", retryable: true }), "refused to release reviewer"],
])("keeps a refusal or ordinary error separate from retirement", async (reply, words) => {
  const { gateway, afterRequest } = await retire(reply);
  const error = await screen.findByTestId("console-action-error");
  expect(error).toHaveAttribute("role", "alert");
  expect(error).toHaveTextContent(words);
  expect(screen.queryByTestId("console-retirement-notice")).toBeNull();
  expect(afterRequest().some(r => r.method === "meta/console/inspect_identity")).toBe(false);
  expect(gateway.calls("meta/retire")).toHaveLength(1);
}, 15000);

it("reports cleanup trouble after success and refreshes the roster", async () => {
  const { afterRequest } = await retire({ result: {
    identity: "reviewer",
    cleanup_warning: { kind: "stale_member_cleanup_failed_after_identity_retire", message: "cleanup detail" },
  } });
  const notice = await screen.findByTestId("console-retirement-notice");
  expect(notice).toHaveAttribute("role", "status");
  expect(notice).toHaveTextContent("succeeded, but cleanup needs attention. cleanup detail");
  expect(screen.queryByTestId("console-action-error")).toBeNull();
  expect(within(notice).queryByRole("button", { name: "Check status" })).toBeNull();
  expect(afterRequest().some(r => r.route === "GET /console/experience")).toBe(true);
}, 15000);

it("checks the same hosted member and separates the original reply from later settlement", async () => {
  const { gateway, inspection, afterRequest } = await retire(retirement("mob_retirement_admission_pending"), "support/reviewer");
  const notice = await screen.findByTestId("console-retirement-notice");
  const check = within(notice).getByRole("button", { name: "Check status" });
  await waitFor(() => expect(check).toBeEnabled());
  inspection.answer = { result: { identity: { identity: "reviewer", retirement_settlement: "in_progress" } } };
  fireEvent.click(check);
  await waitFor(() => expect(notice).toHaveTextContent("last check found retirement in progress"));
  expect(notice).toHaveAttribute("role", "status");
  inspection.answer = { result: { identity: { identity: "reviewer", retirement_settlement: "stuck" } } };
  fireEvent.click(check);
  await waitFor(() => expect(notice).toHaveTextContent("last check found retirement stuck"));
  expect(notice).toHaveAttribute("role", "alert");
  expect(notice).toHaveTextContent("didn’t confirm whether it accepted");
  inspection.answer = { result: { identity: { identity: "triage", retirement_settlement: "stuck" } } };
  fireEvent.click(check);
  await waitFor(() => expect(notice).toHaveTextContent("couldn’t confirm the agent’s state"));
  expect(notice).toHaveAttribute("role", "status");
  const reads = afterRequest().filter(r => r.method === "meta/console/inspect_identity");
  expect(reads).toHaveLength(4);
  for (const request of [...gateway.calls("meta/retire"), ...reads]) {
    expect(request.params).toMatchObject({ identity: "reviewer", mob_id: "support" });
  }
  expect(gateway.calls("meta/retire")).toHaveLength(1);
}, 15000);

it("leaves a side chat open and keeps a dismissed notice closed when a late check returns", async () => {
  const { gateway, inspection, afterRequest } = await retire(retirement("mob_retirement_in_progress"), "reviewer", true);
  const notice = await screen.findByTestId("console-retirement-notice");
  const check = within(notice).getByRole("button", { name: "Check status" });
  await waitFor(() => expect(check).toBeEnabled());
  let finish!: (value: Reply) => void;
  inspection.answer = new Promise<Reply>(resolve => { finish = resolve; });
  fireEvent.click(check);
  await waitFor(() => expect(afterRequest().filter(r => r.method === "meta/console/inspect_identity")).toHaveLength(2));
  expect(check).toBeDisabled();
  fireEvent.click(screen.getByTestId("console-retirement-dismiss"));
  await act(async () => {
    finish({ result: { identity: "reviewer", retirement_settlement: "stuck" } });
  });
  expect(screen.queryByTestId("console-retirement-notice")).toBeNull();
  expect(screen.getByTestId("chat-pane:reviewer")).toBeInTheDocument();
  expect(gateway.calls("meta/retire")).toHaveLength(1);
}, 15000);
