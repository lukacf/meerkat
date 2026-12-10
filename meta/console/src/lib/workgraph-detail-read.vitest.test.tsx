import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { __workGraphCardUiState } from "@console-components";

import { ConsoleApp } from "../ConsoleApp";
import { CONSOLE_RPC_METHODS } from "./contract";
import {
  createTwoRootGateway, ensureAbortSignalAny, HOSTED_MOB,
  type FakeWorkItem, type RecordedRequest, type TwoRootGateway,
} from "./fixtures/two-root-gateway";

// To an agent a WorkGraph write answers a receipt and a list answers short
// rows: neither carries an item's description, its whole label list or its
// evidence. A work card moved by them shows none of that text as the item's,
// and reads the item whole, through the door of the card's own member, when
// a person opens the row's detail.

vi.mock("./use-voice-controller", () => ({
  useVoiceController: vi.fn(() => ({ voice: null, state: { phase: "idle", target: null, microphoneMuted: false, speakerMuted: false, error: null, notice: null } })),
}));
vi.mock("../mcp-apps/native-host", () => ({
  createNativeMcpAppsHost: vi.fn(() => ({ sandboxProxyUrl: "https://sandbox.test/sandbox.html", resolve: async () => null })),
}));

const ITEM = "work-1";
const DESCRIPTION = "The description only a read of the whole item carries.";
const STORED: FakeWorkItem = { id: ITEM, title: "Track the rollout", status: "open", revision: 5, description: DESCRIPTION };
const ROW = `workgraph-item:${ITEM}`;
const OWED = `${ROW}:detail-owed`;

const settle = (ms = 300) => act(async () => { await new Promise((resolve) => window.setTimeout(resolve, ms)); });

/** A turn of `reviewer` behind `mob`'s door: it made the item (a receipt) and listed it later (a short row). */
function pushReceiptAndRow(gateway: TwoRootGateway, mob: string | undefined) {
  const turn = `turn-${mob ?? "launch"}`;
  const frame = (kind: string, payload: Record<string, unknown>) =>
    gateway.push({ ...(mob ? { mob } : {}), identity: "reviewer", kind, interactionId: turn, payload });
  frame("interaction_started", { content: "Track the work", prompt: "Track the work" });
  frame("tool_call_requested", { id: `${turn}-create`, name: "workgraph_create", args: { title: STORED.title } });
  frame("tool_execution_completed", {
    id: `${turn}-create`,
    name: "workgraph_create",
    result: JSON.stringify({
      receipt: {
        id: ITEM,
        revision: 1,
        status: "open",
        updated_at: "2026-07-08T09:00:00Z",
        changed: { kind: "created", title: STORED.title, priority: "medium" },
        seq: 1,
      },
    }),
  });
  frame("tool_call_requested", { id: `${turn}-list`, name: "workgraph_list", args: {} });
  frame("tool_execution_completed", {
    id: `${turn}-list`,
    name: "workgraph_list",
    result: JSON.stringify({
      rows: [{
        id: ITEM,
        title: STORED.title,
        status: STORED.status,
        priority: "medium",
        revision: STORED.revision,
        evidence_count: 0,
        created_at: "2026-07-08T09:00:00Z",
        updated_at: "2026-07-08T09:00:00Z",
      }],
      total_items: 1,
      truncated: false,
    }),
  });
  frame("interaction_complete", {});
}

function gatewayFor(canManage: boolean): TwoRootGateway {
  return createTwoRootGateway({
    methods: Object.values(CONSOLE_RPC_METHODS),
    sleepers: false,
    experience: { workgraph: { available: true, can_view: true, can_manage: canManage } },
    workGraph: { launch: [{ ...STORED }], hosted: [{ ...STORED }] },
  });
}

/** The console started, the chat of `identity` open, and then the card arrives: no read of the cards was due. */
async function startWithCard(gateway: TwoRootGateway, identity: string, mob: string | undefined) {
  vi.stubGlobal("fetch", gateway.fetch);
  render(<ConsoleApp baseUrl="" />);
  await screen.findByTestId("chat-composer:planner");
  await settle(500);
  await act(async () => { fireEvent.click(await screen.findByTestId(`sidebar-agent:${identity}`)); });
  await screen.findByTestId(`chat-composer:${identity}`);
  await settle(500);
  act(() => { pushReceiptAndRow(gateway, mob); });
  await screen.findByTestId(ROW);
  await settle(300);
}

const params = (request: RecordedRequest | undefined) => request?.params ?? {};
const named = (request: RecordedRequest) => ({ mob_id: params(request).mob_id, id: params(request).id });
const wholeReads = (gateway: TwoRootGateway) =>
  [...gateway.calls("meta/workgraph/get"), ...gateway.calls("meta/workgraph/snapshot")];

let restoreAbortSignal = () => {};
beforeEach(() => {
  restoreAbortSignal = ensureAbortSignalAny();
  // A row's open detail is remembered by its item's id: each case starts with it closed.
  __workGraphCardUiState.reset();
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

describe("a work card moved by a receipt and a short row", () => {
  it("shows no description until its detail is opened, and then reads the item whole from its own root", async () => {
    const gateway = gatewayFor(true);
    await startWithCard(gateway, "support/reviewer", HOSTED_MOB);
    // Nothing was read for the card, and it shows no text of the item.
    expect(wholeReads(gateway)).toEqual([]);
    expect(screen.queryAllByText(DESCRIPTION).length).toBe(0);

    await act(async () => { fireEvent.click(screen.getByTestId(ROW)); });
    await waitFor(() => expect(gateway.calls("meta/workgraph/get").length).toBe(1), { timeout: 4_000 });
    await waitFor(() => expect(screen.queryAllByText(DESCRIPTION).length > 0).toBe(true), { timeout: 4_000 });
    expect(gateway.calls("meta/workgraph/get").map(named)).toEqual([{ mob_id: HOSTED_MOB, id: ITEM }]);
    expect(screen.queryByTestId(OWED)).toBeNull();

    // The read settled the row: closing and opening it reads nothing more.
    await act(async () => { fireEvent.click(screen.getByTestId(ROW)); });
    await act(async () => { fireEvent.click(screen.getByTestId(ROW)); });
    await settle(400);
    expect(gateway.calls("meta/workgraph/get").length).toBe(1);
    // A read changes nothing in either work graph.
    expect(gateway.workItems("hosted")).toEqual([STORED]);
    expect(gateway.workItems("launch")).toEqual([STORED]);
  }, 15_000);

  it("is read whole for a person who may not change the work graph, and offers them no action", async () => {
    const gateway = gatewayFor(false);
    await startWithCard(gateway, "reviewer", undefined);
    expect(screen.queryByTestId(`workgraph-action:${ITEM}:claim`)).toBeNull();
    expect(wholeReads(gateway)).toEqual([]);

    await act(async () => { fireEvent.click(screen.getByTestId(ROW)); });
    await waitFor(() => expect(screen.queryAllByText(DESCRIPTION).length > 0).toBe(true), { timeout: 4_000 });
    expect(gateway.calls("meta/workgraph/get").map(named)).toEqual([{ mob_id: undefined, id: ITEM }]);
    expect(screen.queryByTestId(`workgraph-action:${ITEM}:claim`)).toBeNull();
  }, 15_000);
});
