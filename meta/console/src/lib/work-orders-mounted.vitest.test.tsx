/**
 * The Work orders panel in the mounted app: it is offered where the
 * gateway's capabilities name the feature `work_orders.v1` (with the order
 * methods), listed beside WorkGraph in the nav, and its controls reach the
 * order doors of the chosen team with exactly the params the panel built:
 * a hosted team's request names its mob, the launch team's names none, and
 * on a shared console a request names the team's runtime.
 */
import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ConsoleApp } from "../ConsoleApp";
import { CONSOLE_RPC_METHODS } from "./contract";
import { ASLEEP_MOB, createTwoRootGateway, ensureAbortSignalAny, HOSTED_MOB, LAUNCH_MOB, UNAVAILABLE_MOB, type TwoRootGateway } from "./fixtures/two-root-gateway";
import { CONSOLE_COMMAND_NAMES, consoleCommandMethod, type ConsoleCommandRequest, type ConsoleWhoami, type MetaConsoleTransport } from "./headless";
import { WORK_ORDER_ANSWER_UNREADABLE } from "./work-orders";

vi.mock("./use-voice-controller", () => ({
  useVoiceController: vi.fn(() => ({ voice: null, state: { phase: "idle", target: null, microphoneMuted: false, speakerMuted: false, error: null, notice: null } })),
}));
vi.mock("../mcp-apps/native-host", () => ({
  createNativeMcpAppsHost: vi.fn(() => ({ sandboxProxyUrl: "https://sandbox.test/sandbox.html", resolve: async () => null })),
}));

// DOM assertions compare booleans and strings, never elements.

const NAMESPACE = "runtime/realm/work-orders-mounted";

const ORDER_METHODS = [
  CONSOLE_RPC_METHODS.workOrderGet,
  CONSOLE_RPC_METHODS.workOrderList,
  CONSOLE_RPC_METHODS.workOrderPending,
  CONSOLE_RPC_METHODS.workOrderOffer,
  CONSOLE_RPC_METHODS.workOrderWithdraw,
  CONSOLE_RPC_METHODS.workOrderAccept,
  CONSOLE_RPC_METHODS.workOrderDecline,
  CONSOLE_RPC_METHODS.workOrderClose,
  CONSOLE_RPC_METHODS.workOrderSever,
];

/** One order as the door's read writes it: new work a member asks of the signed-in person, still offered. */
const WAITING = {
  id: "order-1",
  realm_id: "realm",
  namespace: "team",
  protocol: 1,
  version: 3,
  kind: "assign",
  offerer: { kind: "local", key: { kind: "agent", id: "mob/team/agent/scout" }, seat: { mob_incarnation: "inc-1", member_generation: 2 } },
  acceptor: { kind: "local", key: { kind: "principal", id: "ops@example.test" } },
  subject: { proposed: { title: "Review the release notes" } },
  state: "offered",
  created_at: "2030-12-31T10:00:00Z",
  updated_at: "2030-12-31T10:00:00Z",
  standing: "current",
};

const REPO_B_TITLE = "Triage the backlog";

function gateway(options: { features?: string[]; methods?: string[]; panelRuntimes?: unknown; everyOrder?: unknown[] } = {}) {
  const commands: Array<{ command: string; params: Record<string, unknown>; launchDoor: unknown; target: unknown }> = [];
  const executeCommand = vi.fn(async (input: ConsoleCommandRequest) => {
    const params = input.params ?? {};
    commands.push({ command: input.command, params, launchDoor: (input as { launchDoor?: unknown }).launchDoor, target: (input.target as { kind?: unknown }).kind });
    // Each team runtime of a shared console has its own order: the title says whose.
    const waiting = params.runtime_key === "repo-b" ? { ...WAITING, subject: { proposed: { title: REPO_B_TITLE } } } : WAITING;
    switch (input.command) {
      case CONSOLE_COMMAND_NAMES.workOrderPending:
        return { command: input.command, accepted: true, result: { orders: [waiting], next_cursor: null } };
      case CONSOLE_COMMAND_NAMES.workOrderList:
        // The list of every order of the team is asked in so many words, and names no side.
        if (params.all === true) return { command: input.command, accepted: true, result: { orders: options.everyOrder ?? [], next_cursor: null } };
        return { command: input.command, accepted: true, result: { orders: params.mine === "acceptor" ? [waiting] : [], next_cursor: null } };
      case CONSOLE_COMMAND_NAMES.workOrderDecline:
        return { command: input.command, accepted: true, result: { outcome: "committed", receipt: { order_id: "order-1", step: "decision", order_version: 4, state: "declined" } } };
      default:
        return { command: input.command, accepted: true, result: {} };
    }
  });
  const transport: MetaConsoleTransport = {
    loadExperience: async () => ({
      runtime_id: "work-orders-mounted",
      workgraph: { available: true, can_view: true, can_manage: true },
      agent_sidebar: { live_snapshot: { agents: [{ identity: "scout", agent_id: "scout", member_id: "scout", label: "Scout, the reviewer", kind: "agent" }] } },
      activity_feed: { filter_presets: [], active_preset_id: "all" },
      ...(options.panelRuntimes !== undefined ? { panel_runtimes: options.panelRuntimes } : {}),
    }) as never,
    loadModules: async () => ({ modules: [] }) as never,
    capabilities: async () => ({
      version: "test",
      methods: ["meta/console/timeline", ...(options.methods ?? ORDER_METHODS)],
      ...(options.features ? { featureCapabilities: options.features } : {}),
    }) as never,
    queryTimeline: async () => ({ frames: [], available: true }),
    subscribeTimeline: () => () => {},
    send: vi.fn(),
    whoami: async () => ({ actorKind: "person", principal: "ops@example.test", approverIds: [], canAdminister: false }) as ConsoleWhoami,
    executeCommand: executeCommand as never,
    upload: async () => ({ blob_id: "blob" }) as never,
    blobUrl: (id) => `/blobs/${id}`,
  };
  return { transport, commands };
}

beforeEach(() => {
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
  cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals();
});

/** The nav entry itself (a pane of the view has a title button of the same name). */
const navEntry = () => screen.queryByTestId("nav:workorders");
/** The app has read its capabilities and drawn its nav: WorkGraph is there. */
const settled = () => screen.findByRole("button", { name: "WorkGraph" });

// A row waits for what the page shows, however long a loaded host takes to draw it.
const PAGE = { timeout: 20_000 };
// The two teams of the two-root gateway as the console names them, and their members as their own doors know them.
const TEAM_NAMES = { launch: "Ops team", hosted: "Support team", asleep: "Archive team", unavailable: "Billing team" };
const LAUNCH_TITLE = "Review the release notes";
const HOSTED_TITLE = "Answer the support queue";
const NO_LEDGER = "This host has no shared work ledger set up, so it keeps no work orders.";
const DECLINE = "meta/workgraph/orders/decline";
const ORDER_READS = ["meta/workgraph/orders/pending", "meta/workgraph/orders/list"];

/** The order `order-1` of one mob's door: new work that mob's `reviewer` asks of the signed-in person. */
const orderOf = (mob: string, title: string) => ({
  ...WAITING,
  namespace: mob,
  offerer: { ...WAITING.offerer, key: { kind: "agent", id: `mob/${mob}/agent/reviewer` } },
  acceptor: { kind: "local", key: { kind: "principal", id: "operator@example.test" } },
  subject: { proposed: { title } },
});

/** A gateway that hosts the team `support` beside its launch team, each with an order door, opened on the Work orders panel. */
async function startOnTwoTeams(
  workOrders: NonNullable<Parameters<typeof createTwoRootGateway>[0]>["workOrders"],
  more: Parameters<typeof createTwoRootGateway>[0] = {},
  /** What the roster shows once the page has listed the hosted team: its member, or (for a team that is not loaded) its state. */
  listed = "sidebar-agent:support/reviewer",
): Promise<TwoRootGateway> {
  ensureAbortSignalAny();
  // The app also reads its lists every fifteen seconds. That read is switched off here, so that a row which waits for
  // the picker to list a team anew is answered only by the read the row is about, not by one that comes with time.
  const everySoOften = window.setInterval.bind(window);
  vi.spyOn(window, "setInterval").mockImplementation(((handler: TimerHandler, timeout?: number, ...rest: unknown[]) =>
    timeout === 15_000 ? 0 : everySoOften(handler, timeout, ...rest)) as typeof window.setInterval);
  const twoRoot = createTwoRootGateway({
    methods: Object.values(CONSOLE_RPC_METHODS),
    features: ["work_orders.v1"],
    experience: { workgraph: { available: true, can_view: true, can_manage: true } },
    workOrders,
    ...more,
  });
  vi.stubGlobal("fetch", twoRoot.fetch);
  render(<ConsoleApp baseUrl="" />);
  await screen.findByTestId(listed, undefined, PAGE);
  await waitFor(() => expect(navEntry() !== null).toBe(true), PAGE);
  fireEvent.click(navEntry()!);
  await screen.findByTestId("work-orders-panel", undefined, PAGE);
  return twoRoot;
}

const TEAMS_ASLEEP_NOTE = "Work orders may wait in a team that is asleep. Choosing it wakes it.";
const SHOWN_TEAM_ASLEEP_NOTE = "This team is asleep. Reading its work orders again, or sending anything to it, wakes it.";
// A hosted team's key in the picker: its id and the marker of identity the gateway's list carries for it.
const SUPPORT_TEAM = "mob:support@support-incarnation-1";
const ARCHIVE_TEAM = "mob:archive@archive-incarnation-1";
const BILLING_TEAM = "mob:billing@billing-incarnation-1";
/** Whether each option of the team picker is disabled, in order. */
const teamsDisabled = () => [...teamPicker().querySelectorAll("option")].map((option) => option.disabled);
/** The requests that name one mob, in a param or in the query. */
const naming = (twoRoot: TwoRootGateway, mob: string) =>
  twoRoot.requests.filter((request) => request.params?.mob_id === mob || request.query.some(([name, value]) => name === "mob_id" && value === mob));
/** The requests that name any of the host's other mobs. */
const namingHosted = (twoRoot: TwoRootGateway) => [HOSTED_MOB, ASLEEP_MOB, UNAVAILABLE_MOB].flatMap((mob) => naming(twoRoot, mob));
/** The app reads its lists again, on its own: a member joins the launch team, a frame says something changed, and the roster shows the member. */
async function appRefreshes(twoRoot: TwoRootGateway, newcomer: string) {
  twoRoot.set({ moreLaunchMembers: [newcomer] });
  act(() => { twoRoot.push({ identity: "planner", kind: "state_changed", payload: {} }); });
  await screen.findByTestId(`sidebar-agent:${newcomer}`, undefined, PAGE);
}
/** The app reads its lists again after the hosted team's state was changed here, and the picker lists the team so. */
async function hostedListedAs(twoRoot: TwoRootGateway, option: [string, string]) {
  act(() => { twoRoot.push({ identity: "planner", kind: "state_changed", payload: {} }); });
  await waitFor(() => expect(optionsOf("work-orders-team")[1]).toEqual(option), PAGE);
}
/** The picker lists the hosted team so, with no frame pushed: whatever read of the lists shows it is the app's own. */
const hostedShownAs = (option: [string, string]) => waitFor(() => expect(optionsOf("work-orders-team")[1]).toEqual(option), PAGE);

const teamPicker = () => screen.getByTestId("work-orders-team") as HTMLSelectElement;
const optionsOf = (testId: string) => [...screen.getByTestId(testId).querySelectorAll("option")].map((option) => [option.getAttribute("value"), option.textContent]);
/** Choose a team in the panel's picker. */
const chooseTeam = (key: string) => { fireEvent.change(teamPicker(), { target: { value: key } }); };
/** The page shows the order that waits for the caller under this title. */
const waitingShown = (title: string) =>
  waitFor(() => expect(screen.queryByTestId("work-order:acceptor:order-1")?.querySelector(".work-orders__title")?.textContent).toBe(title), PAGE);
/** The requests of some methods as the gateway read them, without the caller scope the transport adds to every request. */
const sentTo = (twoRoot: TwoRootGateway, methods: string[]) =>
  twoRoot.requests.filter((request) => methods.includes(request.method ?? "")).map((request) => {
    const { expected_caller_scope: _scope, ...params } = request.params ?? {};
    return { method: request.method, params };
  });
/** Who offered an order and who took it, as its row says it. */
const partiesOf = (row: HTMLElement | null) => row?.querySelector("[data-testid='work-order-parties']")?.textContent;
/** The detail of the order that waits: its row is pressed where the detail is not open yet. */
async function openWaiting() {
  if (screen.queryByTestId("work-order-detail:order-1") === null) fireEvent.click(await screen.findByTestId("work-order:acceptor:order-1", undefined, PAGE));
  return screen.findByTestId("work-order-detail:order-1", undefined, PAGE);
}
/** Decline the order that waits, in its detail, with a note, and wait for the request. */
async function declineWaiting(note: string, sent: () => number) {
  const before = sent();
  await openWaiting();
  // No act is taken while the list is being read.
  await waitFor(() => expect((screen.getByTestId("work-order-action:acceptor:order-1:decline") as HTMLButtonElement).disabled).toBe(false), PAGE);
  fireEvent.click(await screen.findByTestId("work-order-action:acceptor:order-1:decline", undefined, PAGE));
  fireEvent.change(await screen.findByTestId("work-order-decline-note:acceptor:order-1", undefined, PAGE), { target: { value: note } });
  fireEvent.click(screen.getByTestId("work-order-decline-send:acceptor:order-1"));
  await waitFor(() => expect(sent()).toBe(before + 1), PAGE);
}

describe("the Work orders panel in the mounted app", () => {
  it("is in the nav where the gateway names the feature, lists an offer that waits for the caller, and sends its decline to the order door", async () => {
    const { transport, commands } = gateway({ features: ["mob_addressing", "work_orders.v1"] });
    render(<ConsoleApp baseUrl="" storageNamespace={NAMESPACE} transport={transport} />);
    await settled();
    await waitFor(() => expect(navEntry() !== null).toBe(true));
    // Beside WorkGraph in the nav, under its own name.
    expect(navEntry()?.getAttribute("aria-label") ?? navEntry()?.textContent).toBe("Work orders");
    const nav = [...document.querySelectorAll("[data-testid^='nav:']")].map((node) => node.getAttribute("data-testid"));
    expect(nav.indexOf("nav:workorders")).toBe(nav.indexOf("nav:workgraph") + 1);

    fireEvent.click(navEntry()!);
    const row = await screen.findByTestId("work-order:acceptor:order-1");
    expect(screen.getByTestId("work-orders-panel") !== null).toBe(true);
    // A console of one team offers no choice of a team.
    expect(screen.queryByTestId("work-orders-team") === null).toBe(true);
    // The caller's three lists were asked of the launch mob's door, each in so many words, with nothing added.
    // The gateway names no feature of the list of every order to this caller, so that list is not asked.
    const reads = commands.filter((entry) => entry.command === CONSOLE_COMMAND_NAMES.workOrderPending || entry.command === CONSOLE_COMMAND_NAMES.workOrderList);
    expect(reads.map((entry) => [entry.command, entry.params])).toEqual([
      [CONSOLE_COMMAND_NAMES.workOrderPending, { role: "acceptor" }],
      [CONSOLE_COMMAND_NAMES.workOrderList, { mine: "offerer" }],
      [CONSOLE_COMMAND_NAMES.workOrderList, { mine: "acceptor" }],
    ]);
    expect(reads.every((entry) => entry.launchDoor === true && entry.target === "meta/workgraph")).toBe(true);
    // The row leads with the work's title, and names the offerer by its title from the roster, never by its id.
    expect(row.querySelector(".work-orders__title")?.textContent).toBe("Review the release notes");
    expect(partiesOf(row)).toBe("Offered by Scout, the reviewer to you");
    expect(row.textContent?.includes("mob/team/agent")).toBe(false);
    // One list under the panel's one heading; the caller's own orders are all of it, so no filter for them is offered.
    expect([...screen.getByTestId("work-orders-panel").querySelectorAll("h2, h3")].map((heading) => heading.textContent)).toEqual(["Work orders"]);
    expect(screen.queryByTestId("work-orders-filter:mine") === null).toBe(true);
    // The offer that waits is shown once, where it waits.
    expect(document.querySelectorAll("[data-testid='work-order:acceptor:order-1']").length).toBe(1);
    // The console offers no work, though the gateway lists the method an agent's client offers with: no form, and no control of one.
    expect(screen.queryByTestId("work-order-offer") === null).toBe(true);
    expect(document.querySelectorAll("[data-testid^='work-order-offer']").length).toBe(0);
    expect(screen.getByTestId("work-orders-panel").querySelector("form[data-testid='work-order-offer']") === null).toBe(true);
    // The row opens the order's detail beside the list: who, how it stands, and what the caller may do.
    const detail = await openWaiting();
    expect(detail.querySelector("[data-testid='work-order-detail-parties']")?.textContent).toBe("Offered by Scout, the reviewer to you");
    expect([...detail.querySelectorAll("[data-testid^='work-order-action:']")].map((button) => button.textContent)).toEqual(["Accept", "Decline"]);
    // Decline: the first click sends nothing, the form's button sends the decline.
    fireEvent.click(screen.getByTestId("work-order-action:acceptor:order-1:decline"));
    expect(commands.some((entry) => entry.command === CONSOLE_COMMAND_NAMES.workOrderDecline)).toBe(false);
    fireEvent.change(screen.getByTestId("work-order-decline-note:acceptor:order-1"), { target: { value: "Not this week." } });
    fireEvent.click(screen.getByTestId("work-order-decline-send:acceptor:order-1"));
    await waitFor(() => expect(commands.some((entry) => entry.command === CONSOLE_COMMAND_NAMES.workOrderDecline)).toBe(true));
    const declines = commands.filter((entry) => entry.command === CONSOLE_COMMAND_NAMES.workOrderDecline);
    expect(declines).toHaveLength(1);
    expect(consoleCommandMethod(CONSOLE_COMMAND_NAMES.workOrderDecline)).toBe("meta/workgraph/orders/decline");
    // Exactly the panel's request: the order, the version that was shown, the act's key, the reason. No team runtime, no mob, no member.
    expect(Object.keys(declines[0]!.params).sort()).toEqual(["expected_version", "operation_key", "order_id", "reason"]);
    expect(declines[0]!.params).toEqual({ order_id: "order-1", expected_version: 3, operation_key: declines[0]!.params.operation_key, reason: { code: "unspecified", note: "Not this week." } });
    expect(typeof declines[0]!.params.operation_key === "string" && (declines[0]!.params.operation_key as string).length > 0).toBe(true);
    expect(declines[0]!.launchDoor).toBe(true);
    expect((await screen.findByTestId("work-order-said-text:acceptor:order-1")).textContent).toBe("Declined.");
  }, 20_000);

  it("lists every order of the team beside the caller's own where the gateway names that feature to the caller, and shows who offered and who took each", async () => {
    // An order between two agents: the signed-in person is no party of it.
    const between = {
      ...WAITING,
      id: "order-9",
      version: 6,
      state: "accepted",
      acceptor: { kind: "local", key: { kind: "agent", id: "mob/team/agent/clerk" }, seat: { mob_incarnation: "inc-1", member_generation: 4 } },
      subject: { proposed: { title: "Count the vault", description: "Before the audit." } },
      decisions: [
        { step: "offer", input: "offer", actor: { party: WAITING.offerer, source: "mob_member" }, at: "2030-12-31T10:00:00Z" },
        { step: "decision", input: "accept", actor: { party: { kind: "local", key: { kind: "agent", id: "mob/team/agent/clerk" } }, source: "mob_member" }, at: "2030-12-31T10:05:00Z" },
      ],
    };
    const { transport, commands } = gateway({ features: ["work_orders.v1", "work_orders.all.v1"], everyOrder: [WAITING, between] });
    render(<ConsoleApp baseUrl="" storageNamespace={`${NAMESPACE}/every-order`} transport={transport} />);
    await settled();
    await waitFor(() => expect(navEntry() !== null).toBe(true));
    fireEvent.click(navEntry()!);
    const row = await screen.findByTestId("work-order:operator:order-9");
    // The caller's lists, then every order of the team: that read says `all`, names no side, and goes to the launch mob's door.
    const reads = commands.filter((entry) => entry.command === CONSOLE_COMMAND_NAMES.workOrderPending || entry.command === CONSOLE_COMMAND_NAMES.workOrderList);
    expect(reads.map((entry) => entry.params)).toEqual([{ role: "acceptor" }, { mine: "offerer" }, { mine: "acceptor" }, { all: true }]);
    expect(reads.every((entry) => entry.launchDoor === true && entry.target === "meta/workgraph")).toBe(true);
    // One list. The caller's own order is listed once, as its own; the agents' order names both agents, the names first.
    expect([...document.querySelectorAll("[data-testid^='work-order:']")].map((listed) => listed.getAttribute("data-testid"))).toEqual(["work-order:acceptor:order-1", "work-order:operator:order-9"]);
    expect(partiesOf(row)).toBe("Offered by Scout, the reviewer, taken by Clerk");
    expect(row.querySelector(".work-orders__title")?.textContent).toBe("Count the vault");
    expect(row.querySelector("[data-testid='work-order-state']")?.textContent).toBe("Accepted");
    expect(row.textContent?.includes("mob/team/agent")).toBe(false);
    // The caller's own orders are a part of the list: the filter for them is offered, and shows them alone.
    fireEvent.click(screen.getByTestId("work-orders-filter:mine"));
    expect([...document.querySelectorAll("[data-testid^='work-order:']")].map((listed) => listed.getAttribute("data-testid"))).toEqual(["work-order:acceptor:order-1"]);
    fireEvent.click(screen.getByTestId("work-orders-filter:mine"));
    // The detail of the agents' order: who, how it stands, the work and its history; the order's ids are technical details.
    fireEvent.click(screen.getByTestId("work-order:operator:order-9"));
    const detail = await screen.findByTestId("work-order-detail:order-9");
    const valueOf = (testId: string) => detail.querySelector(`[data-testid='${testId}'] dd`)?.textContent;
    expect([valueOf("work-order-detail-offerer"), valueOf("work-order-detail-acceptor")]).toEqual(["Scout, the reviewer", "Clerk"]);
    expect(detail.querySelector("[data-testid='work-order-detail-work']")?.textContent?.includes("Before the audit.")).toBe(true);
    expect([...detail.querySelectorAll("[data-testid='work-order-step'] .work-orders__step")].map((step) => step.textContent)).toEqual(["Scout, the reviewer offered the work", "Clerk accepted it"]);
    // An operator answers no offer and closes nothing: the one act is the end of an accepted order whose holder may be gone, behind its second step.
    expect([...detail.querySelectorAll("[data-testid^='work-order-action:']")].map((button) => button.textContent)).toEqual(["End it if the holder is gone"]);
    // Opening and reading sent nothing but reads.
    expect(commands.filter((entry) => entry.command.startsWith("workOrder")).every((entry) => entry.command === CONSOLE_COMMAND_NAMES.workOrderPending || entry.command === CONSOLE_COMMAND_NAMES.workOrderList)).toBe(true);
  }, 20_000);

  it("shows nothing of work orders in a pane kept from an earlier visit where the gateway no longer names the feature", async () => {
    const storage = `${NAMESPACE}/kept-pane`;
    const first = gateway({ features: ["work_orders.v1"] });
    const visit = render(<ConsoleApp baseUrl="" storageNamespace={storage} transport={first.transport} />);
    await settled();
    await waitFor(() => expect(navEntry() !== null).toBe(true));
    fireEvent.click(navEntry()!);
    await screen.findByTestId("work-order:acceptor:order-1");
    // The layout with the Work orders pane is kept.
    await waitFor(() => expect(Object.keys(window.localStorage).some((key) => (window.localStorage.getItem(key) ?? "").includes('"kind":"workorders"'))).toBe(true));
    await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 20)); });
    visit.unmount();

    // The same person comes back to a gateway that lists the methods and does not name the feature.
    const second = gateway({ features: ["mob_addressing"] });
    render(<ConsoleApp baseUrl="" storageNamespace={storage} transport={second.transport} />);
    await settled();
    await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 80)); });
    expect(navEntry() === null).toBe(true);
    expect(screen.queryByTestId("work-orders-panel") === null).toBe(true);
    expect(screen.queryByTestId("work-orders") === null).toBe(true);
    expect(document.body.textContent?.includes("This panel isn't available in this console")).toBe(true);
    // No order door was asked anything.
    expect(second.commands.some((entry) => entry.command.startsWith("workOrder"))).toBe(false);
  }, 20_000);

  it("is not in the nav where the gateway does not name the feature, whatever methods it lists", async () => {
    for (const options of [
      { features: undefined },
      { features: ["mob_addressing"] },
      { features: ["work_orders.launch_declaration.v1"] },
      // The feature without the list reads opens nothing the panel could read.
      { features: ["work_orders.v1"], methods: [CONSOLE_RPC_METHODS.workOrderGet] },
      // A shared console is no different: its capabilities decide.
      { features: ["mob_addressing"], panelRuntimes: [{ key: "repo-a", label: "Repo A", memory: false, workgraph: true }] },
    ]) {
      const { transport, commands } = gateway(options);
      const view = render(<ConsoleApp baseUrl="" storageNamespace={`${NAMESPACE}/${JSON.stringify(options)}`} transport={transport} />);
      await settled();
      await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 50)); });
      expect(navEntry() === null, JSON.stringify(options)).toBe(true);
      expect(commands.some((entry) => entry.command.startsWith("workOrder")), JSON.stringify(options)).toBe(false);
      view.unmount();
    }
  }, 30_000);

  it("asks the order doors of the chosen team: a hosted team's reads and its decline name its mob, the launch team's name none, and each team has its own titles and keys", async () => {
    const twoRoot = await startOnTwoTeams(
      { launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)] },
      // The hosted team's door answers no write: the console does not learn what came of one.
      { hostedWorkOrderWritesLost: true },
    );
    const declines = () => sentTo(twoRoot, [DECLINE]);
    // The launch team first: its order, asked with no mob.
    await waitingShown(LAUNCH_TITLE);
    // The teams to choose from are the launch team and every hosted team, by their names:
    // the host's other mobs (one asleep, one unavailable) are listed so, and nothing is asked of them.
    expect(optionsOf("work-orders-team")).toEqual([["", TEAM_NAMES.launch], [SUPPORT_TEAM, TEAM_NAMES.hosted], [ARCHIVE_TEAM, `${TEAM_NAMES.asleep} (asleep)`], [BILLING_TEAM, `${TEAM_NAMES.unavailable} (unavailable)`]]);
    expect(teamPicker().value).toBe("");
    await waitFor(() => expect(sentTo(twoRoot, ORDER_READS)).toHaveLength(3), PAGE);
    expect(sentTo(twoRoot, ORDER_READS)).toEqual([
      { method: "meta/workgraph/orders/pending", params: { role: "acceptor" } },
      { method: "meta/workgraph/orders/list", params: { mine: "offerer" } },
      { method: "meta/workgraph/orders/list", params: { mine: "acceptor" } },
    ]);
    // The offerer is the launch team's reviewer, by its title there.
    expect(partiesOf(screen.getByTestId("work-order:acceptor:order-1"))).toBe("Offered by Launch reviewer to you");

    // The hosted team: every read names its mob.
    twoRoot.clear();
    teamPicker().focus();
    chooseTeam(SUPPORT_TEAM);
    await waitingShown(HOSTED_TITLE);
    expect(document.activeElement === teamPicker()).toBe(true);
    expect(teamPicker().value).toBe(SUPPORT_TEAM);
    await waitFor(() => expect(sentTo(twoRoot, ORDER_READS)).toHaveLength(3), PAGE);
    expect(sentTo(twoRoot, ORDER_READS)).toEqual([
      { method: "meta/workgraph/orders/pending", params: { role: "acceptor", mob_id: HOSTED_MOB } },
      { method: "meta/workgraph/orders/list", params: { mine: "offerer", mob_id: HOSTED_MOB } },
      { method: "meta/workgraph/orders/list", params: { mine: "acceptor", mob_id: HOSTED_MOB } },
    ]);
    // Its own reviewer, by the title the hosted team's roster has for it.
    expect(partiesOf(screen.getByTestId("work-order:acceptor:order-1"))).toBe("Offered by Support reviewer to you");
    // Its decline names its mob. The answer is lost: the console says that it does not know, and keeps the act's key.
    await declineWaiting("Not this week.", () => declines().length);
    const hostedDecline = declines()[0]!.params;
    expect(hostedDecline).toEqual({ order_id: "order-1", expected_version: 3, operation_key: hostedDecline.operation_key, reason: { code: "unspecified", note: "Not this week." }, mob_id: HOSTED_MOB });
    expect(typeof hostedDecline.operation_key === "string" && (hostedDecline.operation_key as string).length > 0).toBe(true);
    await waitFor(() => expect(screen.queryByTestId("work-order-said-text:acceptor:order-1")?.textContent).toBe(WORK_ORDER_ANSWER_UNREADABLE), PAGE);

    // Back on the launch team: the same act on its order of the same id names no mob, and has a key of its own.
    chooseTeam("");
    await waitingShown(LAUNCH_TITLE);
    await declineWaiting("Not this week.", () => declines().length);
    const launchDecline = declines()[1]!.params;
    expect(launchDecline).toEqual({ order_id: "order-1", expected_version: 3, operation_key: launchDecline.operation_key, reason: { code: "unspecified", note: "Not this week." } });
    expect(typeof launchDecline.operation_key === "string" && (launchDecline.operation_key as string).length > 0).toBe(true);
    expect(launchDecline.operation_key === hostedDecline.operation_key).toBe(false);
    await waitFor(() => expect(screen.queryByTestId("work-order-said-text:acceptor:order-1")?.textContent).toBe("Declined."), PAGE);

    // The hosted team again: its unanswered act is sent again under the key it was given there.
    chooseTeam(SUPPORT_TEAM);
    await waitingShown(HOSTED_TITLE);
    await declineWaiting("Not this week.", () => declines().length);
    expect(declines()[2]!.params).toEqual(hostedDecline);
    // The mobs that were only listed were asked nothing.
    expect([ASLEEP_MOB, UNAVAILABLE_MOB].flatMap((mob) => naming(twoRoot, mob))).toEqual([]);
    // No request of an order door named any other mob, or a member, a row or a team runtime.
    const all = sentTo(twoRoot, twoRoot.requests.map((request) => request.method ?? "").filter((method) => method.startsWith("meta/workgraph/orders/")));
    expect(all.every(({ params }) => params.mob_id === undefined || params.mob_id === HOSTED_MOB)).toBe(true);
    expect(all.some(({ params }) => "runtime_key" in params || "identity" in params || "about" in params)).toBe(false);
  }, 120_000);

  it("lists a hosted team that is asleep, marked so, and asks nothing of it until the person chooses it in the picker", async () => {
    const twoRoot = await startOnTwoTeams(
      { launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)] },
      { hostedState: "dormant" },
      "sidebar-mob-state:support",
    );
    const orderReads = () => sentTo(twoRoot, ORDER_READS);
    // The view opens on the launch team. The sleeping teams are ordinary options, marked; the line under the picker says what choosing one does.
    await waitingShown(LAUNCH_TITLE);
    expect(optionsOf("work-orders-team")).toEqual([
      ["", TEAM_NAMES.launch],
      [SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`],
      [ARCHIVE_TEAM, `${TEAM_NAMES.asleep} (asleep)`],
      [BILLING_TEAM, `${TEAM_NAMES.unavailable} (unavailable)`],
    ]);
    expect(teamsDisabled()).toEqual([false, false, false, true]);
    expect(teamPicker().value).toBe("");
    expect(screen.getByTestId("work-orders-team-note").textContent).toBe(TEAMS_ASLEEP_NOTE);
    await waitFor(() => expect(orderReads()).toHaveLength(3), PAGE);
    // Since the page was opened, nothing named a hosted mob: listing the teams asked nothing of them.
    expect(namingHosted(twoRoot)).toEqual([]);
    expect(twoRoot.wakes()).toBe(0);

    // The app reads its lists again on its own: still nothing names a hosted mob, and no order list is read again.
    await appRefreshes(twoRoot, "newcomer");
    expect(namingHosted(twoRoot)).toEqual([]);
    expect(twoRoot.wakes()).toBe(0);
    expect(orderReads()).toHaveLength(3);
    expect(teamPicker().value).toBe("");

    // The person chooses the sleeping team: that is the act. Its lists are read, naming it, and that wakes it.
    chooseTeam(SUPPORT_TEAM);
    await waitingShown(HOSTED_TITLE);
    expect(teamPicker().value).toBe(SUPPORT_TEAM);
    await waitFor(() => expect(orderReads()).toHaveLength(6), PAGE);
    expect(orderReads().slice(3)).toEqual([
      { method: "meta/workgraph/orders/pending", params: { role: "acceptor", mob_id: HOSTED_MOB } },
      { method: "meta/workgraph/orders/list", params: { mine: "offerer", mob_id: HOSTED_MOB } },
      { method: "meta/workgraph/orders/list", params: { mine: "acceptor", mob_id: HOSTED_MOB } },
    ]);
    expect(ORDER_READS.includes(naming(twoRoot, HOSTED_MOB)[0]?.method ?? "")).toBe(true);
    expect(twoRoot.wakes()).toBe(1);

    // The team answered: the app reads its lists again by itself, once, and lists the team as loaded.
    // The panel stays as it is, and reads nothing because the list changed.
    await hostedShownAs([SUPPORT_TEAM, TEAM_NAMES.hosted]);
    expect(teamPicker().value).toBe(SUPPORT_TEAM);
    expect(orderReads()).toHaveLength(6);

    // The team goes to sleep again while its orders are shown: they stay shown, and nothing is read on its own.
    twoRoot.set({ hostedState: "dormant" });
    await hostedListedAs(twoRoot, [SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);
    expect(teamPicker().value).toBe(SUPPORT_TEAM);
    expect(screen.getByTestId("work-order:acceptor:order-1").querySelector(".work-orders__title")?.textContent).toBe(HOSTED_TITLE);
    expect(orderReads()).toHaveLength(6);
    expect(twoRoot.wakes()).toBe(1);
    // The line now speaks of the team that is shown: the picker cannot choose the option that is already chosen,
    // so it names the person's acts that wake this team (and still says of the other sleeping team that choosing it wakes it).
    expect(screen.getByTestId("work-orders-team-note").textContent).toBe(`${SHOWN_TEAM_ASLEEP_NOTE} ${TEAMS_ASLEEP_NOTE}`);

    // The person leaves the view and comes back: the choice of a team that is asleep is only remembered now, so the launch team is shown and nobody is woken.
    fireEvent.click(screen.getByTestId("nav:workgraph"));
    await waitFor(() => expect(screen.queryByTestId("work-orders-panel") === null).toBe(true), PAGE);
    fireEvent.click(navEntry()!);
    await waitingShown(LAUNCH_TITLE);
    expect(teamPicker().value).toBe("");
    expect(optionsOf("work-orders-team")[1]).toEqual([SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);
    await waitFor(() => expect(orderReads()).toHaveLength(9), PAGE);
    expect(orderReads().slice(6).every(({ params }) => params.mob_id === undefined)).toBe(true);
    expect(twoRoot.wakes()).toBe(1);
    // The other mobs were never asked anything.
    expect([ASLEEP_MOB, UNAVAILABLE_MOB].flatMap((mob) => naming(twoRoot, mob))).toEqual([]);
  }, 120_000);

  it("lists a hosted team that is unavailable as an option that cannot be chosen, and never asks it", async () => {
    const twoRoot = await startOnTwoTeams(
      { launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)] },
      { hostedState: "unavailable" },
      "sidebar-mob-state:support",
    );
    const orderReads = () => sentTo(twoRoot, ORDER_READS);
    await waitingShown(LAUNCH_TITLE);
    // The list says only that the team is unavailable, and so does its option; it is disabled.
    expect(optionsOf("work-orders-team")).toEqual([
      ["", TEAM_NAMES.launch],
      [SUPPORT_TEAM, `${TEAM_NAMES.hosted} (unavailable)`],
      [ARCHIVE_TEAM, `${TEAM_NAMES.asleep} (asleep)`],
      [BILLING_TEAM, `${TEAM_NAMES.unavailable} (unavailable)`],
    ]);
    expect(teamsDisabled()).toEqual([false, true, false, true]);
    await waitFor(() => expect(orderReads()).toHaveLength(3), PAGE);

    // A choice of it that reaches the app anyway (a browser lets nobody choose a disabled option) is no choice.
    // The change did carry the disabled option's value to the picker's handler: a listener on the picker read it.
    const delivered: string[] = [];
    teamPicker().addEventListener("change", (event) => { delivered.push((event.target as HTMLSelectElement).value); });
    chooseTeam(SUPPORT_TEAM);
    expect(delivered).toEqual([SUPPORT_TEAM]);
    expect(teamPicker().value).toBe("");
    expect(screen.getByTestId("work-order:acceptor:order-1").querySelector(".work-orders__title")?.textContent).toBe(LAUNCH_TITLE);
    await appRefreshes(twoRoot, "newcomer");
    expect(teamPicker().value).toBe("");
    // Nothing was read again, and nothing ever named a hosted mob.
    expect(orderReads()).toHaveLength(3);
    expect(namingHosted(twoRoot)).toEqual([]);
    expect(twoRoot.wakes()).toBe(0);

    // Nothing was kept of that value: when the team is listed as loaded later, it is not shown on its own, and nothing is read for it.
    twoRoot.set({ hostedState: "running" });
    await hostedListedAs(twoRoot, [SUPPORT_TEAM, TEAM_NAMES.hosted]);
    await appRefreshes(twoRoot, "latecomer");
    expect(teamPicker().value).toBe("");
    expect(screen.getByTestId("work-order:acceptor:order-1").querySelector(".work-orders__title")?.textContent).toBe(LAUNCH_TITLE);
    expect(orderReads()).toHaveLength(3);
    expect(namingHosted(twoRoot)).toEqual([]);
    expect(twoRoot.wakes()).toBe(0);
  }, 120_000);

  it("wakes a team that went to sleep while its orders are shown only when the person reads them again, once, and says so beside the picker", async () => {
    const twoRoot = await startOnTwoTeams({ launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)] }, { sleepers: false });
    const readsOfHosted = () => sentTo(twoRoot, ORDER_READS).filter(({ params }) => params.mob_id === HOSTED_MOB);
    await waitingShown(LAUNCH_TITLE);
    // No team is asleep: no line.
    expect(screen.queryByTestId("work-orders-team-note") === null).toBe(true);
    // The person chooses a team that is loaded: its orders are read, and the app's list of teams is not read for it.
    const listReads = () => twoRoot.requests.filter((request) => request.route === "GET /console/experience").length;
    const listReadsBefore = listReads();
    chooseTeam(SUPPORT_TEAM);
    await waitingShown(HOSTED_TITLE);
    await waitFor(() => expect(readsOfHosted()).toHaveLength(3), PAGE);
    expect(listReads()).toBe(listReadsBefore);
    // The team goes to sleep while its orders are shown.
    twoRoot.set({ hostedState: "dormant" });
    await hostedListedAs(twoRoot, [SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);
    // The line says that this team is asleep and which acts of the person wake it; it does not speak of choosing it.
    expect(screen.getByTestId("work-orders-team-note").textContent).toBe(SHOWN_TEAM_ASLEEP_NOTE);
    // The app's own refresh reads nothing for it: it stays asleep.
    await appRefreshes(twoRoot, "newcomer");
    expect(readsOfHosted()).toHaveLength(3);
    expect(twoRoot.wakes()).toBe(0);

    // The person reads its work orders again: that is their act, and it wakes the team, once.
    fireEvent.click(screen.getByTestId("work-orders-reread"));
    await waitFor(() => expect(readsOfHosted()).toHaveLength(6), PAGE);
    await waitingShown(HOSTED_TITLE);
    expect(twoRoot.wakes()).toBe(1);
    expect(teamPicker().value).toBe(SUPPORT_TEAM);
  }, 120_000);

  it("reads its lists again by itself once a chosen sleeping team has answered, and a view opened in the meantime shows the team the person chose", async () => {
    const twoRoot = await startOnTwoTeams(
      { launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)] },
      // The hosted team's door holds every order request until the row lets it through: the team stays asleep meanwhile.
      { hostedState: "dormant", sleepers: false, hostedWorkOrdersHeld: true },
      "sidebar-mob-state:support",
    );
    const readsOfHosted = () => sentTo(twoRoot, ORDER_READS).filter(({ params }) => params.mob_id === HOSTED_MOB);
    const experienceReads = () => twoRoot.requests.filter((request) => request.route === "GET /console/experience").length;
    const pickers = () => screen.getAllByTestId("work-orders-team") as HTMLSelectElement[];
    const titlesShown = () => screen.queryAllByTestId("work-order:acceptor:order-1").map((row) => row.querySelector(".work-orders__title")?.textContent);
    await waitingShown(LAUNCH_TITLE);
    // The person chooses the sleeping team. Its reads are on their way and not answered yet.
    chooseTeam(SUPPORT_TEAM);
    await waitFor(() => expect(readsOfHosted()).toHaveLength(3), PAGE);
    expect(twoRoot.wakes()).toBe(0);
    expect(teamPicker().value).toBe(SUPPORT_TEAM);
    // In the meantime the person splits the pane and opens Work orders in the new one. The choice is waking the team:
    // it is not forgotten, and the new pane shows the team the person chose.
    fireEvent.click(document.querySelector("[data-testid^='pane-split-right:']")!);
    fireEvent.click(navEntry()!);
    await waitFor(() => expect(pickers().map((picker) => picker.value)).toEqual([SUPPORT_TEAM, SUPPORT_TEAM]), PAGE);
    // Each pane's panel has asked for its three lists (a split may mount the first pane's panel anew, which asks again).
    await waitFor(() => expect(readsOfHosted().length).toBeGreaterThanOrEqual(6), PAGE);
    expect(titlesShown()).toEqual([]);
    expect(twoRoot.wakes()).toBe(0);
    const readsBefore = experienceReads();

    // The door answers. No frame is pushed: the app reads its own lists again, and the picker stops calling the team asleep.
    await act(async () => { twoRoot.releaseWorkOrders(); });
    await waitFor(() => expect(titlesShown()).toEqual([HOSTED_TITLE, HOSTED_TITLE]), PAGE);
    await waitFor(() => expect([...pickers()[0]!.querySelectorAll("option")].map((option) => option.textContent)).toEqual([TEAM_NAMES.launch, TEAM_NAMES.hosted]), PAGE);
    // The lists were read again once for it, though every held read was answered.
    expect(experienceReads() - readsBefore).toBe(1);
    expect(twoRoot.wakes()).toBe(1);
    expect(pickers().map((picker) => picker.value)).toEqual([SUPPORT_TEAM, SUPPORT_TEAM]);
    expect(screen.queryByTestId("work-orders-team-note") === null).toBe(true);
    // The order lists are not read again because the list of teams changed.
    const readsOfOrders = readsOfHosted().length;
    await appRefreshes(twoRoot, "newcomer");
    expect(readsOfHosted()).toHaveLength(readsOfOrders);
    expect(twoRoot.wakes()).toBe(1);
  }, 120_000);

  it("counts a refusal of a chosen sleeping team as its answer: the app reads its lists once, and the picker lists the team as loaded", async () => {
    // The hosted team is asleep and has no work ledger: it wakes for the read and refuses it.
    const twoRoot = await startOnTwoTeams(
      { launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: "unavailable" },
      { hostedState: "dormant", sleepers: false },
      "sidebar-mob-state:support",
    );
    const listReads = () => twoRoot.requests.filter((request) => request.route === "GET /console/experience").length;
    await waitingShown(LAUNCH_TITLE);
    const listReadsBefore = listReads();
    chooseTeam(SUPPORT_TEAM);
    await waitFor(() => expect(screen.queryByTestId("work-orders-refused-text")?.textContent).toBe(NO_LEDGER), PAGE);
    expect(twoRoot.wakes()).toBe(1);
    // No frame is pushed: the refusal said that the team is awake, and the app read its lists for it.
    await hostedShownAs([SUPPORT_TEAM, TEAM_NAMES.hosted]);
    expect(teamPicker().value).toBe(SUPPORT_TEAM);
    expect(screen.queryByTestId("work-orders-team-note") === null).toBe(true);
    // Once: the next read of the lists is the one this row asks for.
    await appRefreshes(twoRoot, "newcomer");
    expect(listReads() - listReadsBefore).toBe(2);
  }, 120_000);

  it("ends the waking of a chosen sleeping team that gives no answer at all: no list is read for it, and a pane opened afterwards asks it nothing", async () => {
    // The answers of the hosted team's reads are lost: the console does not learn whether the team woke.
    const twoRoot = await startOnTwoTeams(
      { launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)] },
      { hostedState: "dormant", sleepers: false, hostedWorkOrderReadsLost: true },
      "sidebar-mob-state:support",
    );
    const readsOfHosted = () => sentTo(twoRoot, ORDER_READS).filter(({ params }) => params.mob_id === HOSTED_MOB);
    const listReads = () => twoRoot.requests.filter((request) => request.route === "GET /console/experience").length;
    const titlesShown = () => screen.queryAllByTestId("work-order:acceptor:order-1").map((row) => row.querySelector(".work-orders__title")?.textContent);
    await waitingShown(LAUNCH_TITLE);
    const listReadsBefore = listReads();
    chooseTeam(SUPPORT_TEAM);
    // Its three lists were asked and none was answered: the panel says so once, in the list's place.
    await waitFor(() => expect(screen.queryAllByText("These work orders could not be read.")).toHaveLength(1), PAGE);
    expect(screen.queryByTestId("work-orders-error") !== null).toBe(true);
    expect(readsOfHosted()).toHaveLength(3);
    expect(teamPicker().value).toBe(SUPPORT_TEAM);
    // Nothing says that the team woke: the picker still calls it asleep, and the app read no list for it.
    // (The next read of the lists is the one this row asks for; the list still says asleep, as the row sets it.)
    twoRoot.set({ hostedState: "dormant" });
    await appRefreshes(twoRoot, "newcomer");
    expect(listReads() - listReadsBefore).toBe(1);
    expect(optionsOf("work-orders-team")[1]).toEqual([SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);
    const wakes = twoRoot.wakes();
    // A second pane is opened: it is no choice of that team, and the choice is no longer waking it.
    // The choice is forgotten, and the team is asked nothing more.
    fireEvent.click(document.querySelector("[data-testid^='pane-split-right:']")!);
    fireEvent.click(navEntry()!);
    await waitFor(() => expect(titlesShown()).toEqual([LAUNCH_TITLE, LAUNCH_TITLE]), PAGE);
    expect((screen.getAllByTestId("work-orders-team") as HTMLSelectElement[]).map((picker) => picker.value)).toEqual(["", ""]);
    expect(readsOfHosted()).toHaveLength(3);
    expect(twoRoot.wakes()).toBe(wakes);
  }, 120_000);

  it("keeps nothing of a choice that the next render does not show: a click judged by an older list is not an act later, when the team is listed asleep", async () => {
    const twoRoot = await startOnTwoTeams(
      { launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)] },
      { hostedState: "dormant", sleepers: false },
      "sidebar-mob-state:support",
    );
    const listReads = () => twoRoot.requests.filter((request) => request.route === "GET /console/experience").length;
    const moduleReads = () => twoRoot.requests.filter((request) => request.route === "GET /console/modules").length;
    const launchReads = () => sentTo(twoRoot, ORDER_READS).filter(({ params }) => params.mob_id === undefined);
    await waitingShown(LAUNCH_TITLE);
    await waitFor(() => expect(launchReads()).toHaveLength(3), PAGE);
    expect(optionsOf("work-orders-team")).toEqual([["", TEAM_NAMES.launch], [SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]]);

    // The gateway now lists the team as unavailable, and the app reads its lists. The read of the modules beside it is
    // held: the connection has taken the newer list, and the page, which waits for both reads, has drawn nothing of it.
    const lists = listReads();
    const modules = moduleReads();
    twoRoot.set({ hostedState: "unavailable", modulesHeld: true });
    act(() => { twoRoot.push({ identity: "planner", kind: "state_changed", payload: {} }); });
    await waitFor(() => expect([listReads() - lists, moduleReads() - modules]).toEqual([1, 1]), PAGE);
    // The answer of the lists is taken by the connection in the turn it arrives in; the page is still the older one.
    await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 0)); });
    expect(optionsOf("work-orders-team")[1]).toEqual([SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);

    // The person clicks the team in that page: the click is judged by the list that page drew (asleep, a team to choose),
    // and the render that follows reads the connection's newer list, where the team is unavailable. It is not shown.
    chooseTeam(SUPPORT_TEAM);
    expect(optionsOf("work-orders-team")[1]).toEqual([SUPPORT_TEAM, `${TEAM_NAMES.hosted} (unavailable)`]);
    expect(teamPicker().value).toBe("");
    expect(naming(twoRoot, HOSTED_MOB)).toEqual([]);

    // The page takes the list. Later the team is listed asleep again: that click is no act at this time, and nothing is asked of it.
    await act(async () => { twoRoot.releaseModules(); });
    twoRoot.set({ hostedState: "dormant" });
    await hostedListedAs(twoRoot, [SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);
    await appRefreshes(twoRoot, "newcomer");
    expect(teamPicker().value).toBe("");
    expect(screen.getByTestId("work-order:acceptor:order-1").querySelector(".work-orders__title")?.textContent).toBe(LAUNCH_TITLE);
    expect(naming(twoRoot, HOSTED_MOB)).toEqual([]);
    expect(twoRoot.wakes()).toBe(0);

    // Nothing is waking either: the launch team's orders, read again, are an ordinary read, and no list of teams is read for it.
    const listsBefore = listReads();
    fireEvent.click(screen.getByTestId("work-orders-reread"));
    await waitFor(() => expect(launchReads()).toHaveLength(6), PAGE);
    await waitingShown(LAUNCH_TITLE);
    await appRefreshes(twoRoot, "latecomer");
    expect(listReads() - listsBefore).toBe(1);
    expect(naming(twoRoot, HOSTED_MOB)).toEqual([]);
    expect(twoRoot.wakes()).toBe(0);
  }, 120_000);

  it("takes a team created again under the same id for another team: the choice, the shown orders and the kept keys of the former one are not its own", async () => {
    const twoRoot = await startOnTwoTeams(
      { launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)] },
      // The hosted team's door answers no write: the console keeps the key of the act.
      { hostedWorkOrderWritesLost: true },
    );
    const declines = () => sentTo(twoRoot, [DECLINE]);
    const AGAIN = "mob:support@support-incarnation-2";
    await waitingShown(LAUNCH_TITLE);
    chooseTeam(SUPPORT_TEAM);
    await waitingShown(HOSTED_TITLE);
    await declineWaiting("Not this week.", () => declines().length);
    await waitFor(() => expect(screen.queryByTestId("work-order-said-text:acceptor:order-1")?.textContent).toBe(WORK_ORDER_ANSWER_UNREADABLE), PAGE);

    // The host creates the team again under its id: the list carries another marker of identity for it.
    twoRoot.set({ hostedIncarnation: "support-incarnation-2" });
    await hostedListedAs(twoRoot, [AGAIN, TEAM_NAMES.hosted]);
    // It is another team: the former choice is not a choice of it, and the launch team is shown.
    await waitingShown(LAUNCH_TITLE);
    expect(teamPicker().value).toBe("");
    expect(optionsOf("work-orders-team").map(([value]) => value)).toEqual(["", AGAIN, ARCHIVE_TEAM, BILLING_TEAM]);

    // The person chooses the new team and declines its order of the same id, in the same words: the act has a key of its own.
    chooseTeam(AGAIN);
    await waitingShown(HOSTED_TITLE);
    expect(screen.queryByTestId("work-order-said-text:acceptor:order-1") === null).toBe(true);
    await declineWaiting("Not this week.", () => declines().length);
    expect(declines()).toHaveLength(2);
    expect(declines()[1]!.params.mob_id).toBe(HOSTED_MOB);
    expect(declines()[1]!.params.operation_key === declines()[0]!.params.operation_key).toBe(false);
  }, 120_000);

  it("forgets the person's choice of a team once the view does not show that team, so that no later listing of it as asleep wakes it", async () => {
    const WITH_ORDERS = { workgraph: { available: true, can_view: true, can_manage: true } };
    const twoRoot = await startOnTwoTeams({ launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)] });
    const readsOfHosted = () => sentTo(twoRoot, ORDER_READS).filter(({ params }) => params.mob_id === HOSTED_MOB);
    await waitingShown(LAUNCH_TITLE);
    // The person chooses the hosted team while it is loaded.
    chooseTeam(SUPPORT_TEAM);
    await waitingShown(HOSTED_TITLE);
    await waitFor(() => expect(readsOfHosted()).toHaveLength(3), PAGE);

    // It becomes unavailable: it cannot be the team, and the launch team is shown.
    twoRoot.set({ hostedState: "unavailable" });
    await hostedListedAs(twoRoot, [SUPPORT_TEAM, `${TEAM_NAMES.hosted} (unavailable)`]);
    await waitingShown(LAUNCH_TITLE);
    expect(teamPicker().value).toBe("");
    // Then it is listed as asleep. The view stopped showing it, so the earlier choice is no act: it stays unasked and asleep.
    twoRoot.set({ hostedState: "dormant" });
    await hostedListedAs(twoRoot, [SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);
    await appRefreshes(twoRoot, "newcomer");
    expect(teamPicker().value).toBe("");
    expect(screen.getByTestId("work-order:acceptor:order-1").querySelector(".work-orders__title")?.textContent).toBe(LAUNCH_TITLE);
    expect(readsOfHosted()).toHaveLength(3);
    expect(twoRoot.wakes()).toBe(0);

    // The person chooses it again, asleep: that wakes it. It is listed as loaded, then goes to sleep again while its orders are shown.
    chooseTeam(SUPPORT_TEAM);
    await waitingShown(HOSTED_TITLE);
    await waitFor(() => expect(readsOfHosted()).toHaveLength(6), PAGE);
    expect(twoRoot.wakes()).toBe(1);
    await hostedShownAs([SUPPORT_TEAM, TEAM_NAMES.hosted]);
    twoRoot.set({ hostedState: "dormant" });
    await hostedListedAs(twoRoot, [SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);
    expect(teamPicker().value).toBe(SUPPORT_TEAM);

    // The gateway stops naming the feature: the panel is not offered, and the view shows nothing of work orders.
    twoRoot.set({ features: [], experience: { ...WITH_ORDERS, runtime_capabilities: { can_spawn_members: true } } });
    act(() => { twoRoot.push({ identity: "planner", kind: "state_changed", payload: {} }); });
    await waitFor(() => expect(navEntry() === null && screen.queryByTestId("work-orders-panel") === null).toBe(true), PAGE);
    // It names the feature again: the panel is back in the pane that was kept, on the launch team. The sleeping team is not asked.
    twoRoot.set({ features: ["work_orders.v1"], experience: { ...WITH_ORDERS, runtime_capabilities: { can_spawn_members: false } } });
    act(() => { twoRoot.push({ identity: "planner", kind: "state_changed", payload: {} }); });
    await waitFor(() => expect(navEntry() !== null).toBe(true), PAGE);
    await waitingShown(LAUNCH_TITLE);
    expect(teamPicker().value).toBe("");
    expect(optionsOf("work-orders-team")[1]).toEqual([SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);
    expect(readsOfHosted()).toHaveLength(6);
    expect(twoRoot.wakes()).toBe(1);
  }, 120_000);

  it("forgets the choice of a team that is asleep at a mount of the panel that is not that choice: a second pane sends nothing to the sleeping team", async () => {
    const twoRoot = await startOnTwoTeams(
      { launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)] },
      { hostedState: "dormant" },
      "sidebar-mob-state:support",
    );
    const readsOfHosted = () => sentTo(twoRoot, ORDER_READS).filter(({ params }) => params.mob_id === HOSTED_MOB);
    const pickers = () => screen.getAllByTestId("work-orders-team") as HTMLSelectElement[];
    const hostedOption = () => [...pickers()[0]!.querySelectorAll("option")].map((option) => [option.getAttribute("value"), option.textContent])[1];
    const titlesShown = () => screen.queryAllByTestId("work-order:acceptor:order-1").map((row) => row.querySelector(".work-orders__title")?.textContent);
    await waitingShown(LAUNCH_TITLE);
    // The person chooses the sleeping team, which wakes it. It is listed as loaded, and then goes to sleep again while its orders are shown.
    chooseTeam(SUPPORT_TEAM);
    await waitingShown(HOSTED_TITLE);
    await waitFor(() => expect(readsOfHosted()).toHaveLength(3), PAGE);
    expect(twoRoot.wakes()).toBe(1);
    await hostedShownAs([SUPPORT_TEAM, TEAM_NAMES.hosted]);
    twoRoot.set({ hostedState: "dormant" });
    await hostedListedAs(twoRoot, [SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);
    expect(teamPicker().value).toBe(SUPPORT_TEAM);
    expect(titlesShown()).toEqual([HOSTED_TITLE]);

    // The person splits the pane and opens Work orders in the new one: a mount of the panel that is no choice of a team.
    fireEvent.click(document.querySelector("[data-testid^='pane-split-right:']")!);
    fireEvent.click(navEntry()!);
    // The choice is forgotten: both panes show the launch team, and nothing was read for the team that is asleep.
    await waitFor(() => expect(titlesShown()).toEqual([LAUNCH_TITLE, LAUNCH_TITLE]), PAGE);
    expect(pickers().map((picker) => picker.value)).toEqual(["", ""]);
    expect(hostedOption()).toEqual([SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);
    expect(readsOfHosted()).toHaveLength(3);
    expect(twoRoot.wakes()).toBe(1);

    // The choice was forgotten whole: when the team is listed as loaded later, it is not shown again on its own.
    twoRoot.set({ hostedState: "running" });
    act(() => { twoRoot.push({ identity: "planner", kind: "state_changed", payload: {} }); });
    await waitFor(() => expect(hostedOption()).toEqual([SUPPORT_TEAM, TEAM_NAMES.hosted]), PAGE);
    await appRefreshes(twoRoot, "newcomer");
    expect(pickers().map((picker) => picker.value)).toEqual(["", ""]);
    expect(titlesShown()).toEqual([LAUNCH_TITLE, LAUNCH_TITLE]);
    expect(readsOfHosted()).toHaveLength(3);
    expect(twoRoot.wakes()).toBe(1);

    // A team that is listed as loaded is not affected: the person chooses it, and another pane opened then shows it too.
    fireEvent.change(pickers()[0]!, { target: { value: SUPPORT_TEAM } });
    await waitFor(() => expect(titlesShown()).toEqual([HOSTED_TITLE, HOSTED_TITLE]), PAGE);
    fireEvent.click(document.querySelector("[data-testid^='pane-split-right:']")!);
    fireEvent.click(navEntry()!);
    await waitFor(() => expect(titlesShown()).toEqual([HOSTED_TITLE, HOSTED_TITLE, HOSTED_TITLE]), PAGE);
    expect(pickers().map((picker) => picker.value)).toEqual([SUPPORT_TEAM, SUPPORT_TEAM, SUPPORT_TEAM]);
    expect(twoRoot.wakes()).toBe(1);
  }, 120_000);

  it("says of a hosted team without a work ledger what its reads answered, and offers no write there", async () => {
    const twoRoot = await startOnTwoTeams({ launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: "unavailable" });
    await waitingShown(LAUNCH_TITLE);
    // The launch team has a ledger: its order is listed, and can be answered.
    await openWaiting();
    expect(document.querySelectorAll("[data-testid^='work-order-action:']").length).toBe(2);

    twoRoot.clear();
    chooseTeam(SUPPORT_TEAM);
    // In the list's place, once: what the team's reads answered.
    await waitFor(() => expect(screen.queryByTestId("work-orders-refused-text")?.textContent).toBe(NO_LEDGER), PAGE);
    expect(screen.queryByTestId("work-orders-unavailable") !== null).toBe(true);
    // The feature is the gateway's; this team's door has no ledger: nothing is listed, and nothing can be sent.
    expect(document.querySelectorAll("[data-testid^='work-order:']").length).toBe(0);
    expect(document.querySelectorAll("[data-testid^='work-order-action:']").length).toBe(0);
    const asked = sentTo(twoRoot, twoRoot.requests.map((request) => request.method ?? "").filter((method) => method.startsWith("meta/workgraph/orders/")));
    expect(asked.map(({ method }) => method).sort()).toEqual(["meta/workgraph/orders/list", "meta/workgraph/orders/list", "meta/workgraph/orders/pending"]);
    expect(asked.every(({ params }) => params.mob_id === HOSTED_MOB)).toBe(true);

    // The launch team is as it was.
    chooseTeam("");
    await waitingShown(LAUNCH_TITLE);
    expect(screen.queryByTestId("work-orders-unavailable") === null).toBe(true);
  }, 120_000);

  it("keeps team standing and explicit handoff checks on the selected team", async () => {
    const standing = "meta/mobs/standing";
    const read = "meta/workgraph/snapshot";
    const twoRoot = await startOnTwoTeams({
      launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)],
    }, {
      methods: [...Object.values(CONSOLE_RPC_METHODS), standing],
      features: ["work_orders.v1", "mob_standing"],
      workGraph: { launch: [], hosted: [] },
    });
    const line = () => screen.getByTestId("handoff-standing").textContent ?? "";
    await waitingShown(LAUNCH_TITLE);
    await waitFor(() => expect(line()).toContain("Team idle"), PAGE);
    expect(line()).toContain("1 awaiting acceptance");
    expect(sentTo(twoRoot, [read])).toEqual([]);
    fireEvent.click(screen.getByTestId("handoff-check"));
    await waitFor(() => expect(line()).toContain("Visible work"), PAGE);
    expect(sentTo(twoRoot, [read]).map(row => row.params.mob_id)).toEqual([undefined]);

    chooseTeam(SUPPORT_TEAM);
    await waitingShown(HOSTED_TITLE);
    await waitFor(() => expect(line()).toContain("Team busy"), PAGE);
    expect(line()).not.toContain("Visible work");
    expect(sentTo(twoRoot, [standing]).at(-1)?.params.mob_id).toBe(HOSTED_MOB);
    fireEvent.click(screen.getByTestId("handoff-check"));
    await waitFor(() => expect(line()).toContain("Visible work"), PAGE);
    expect(sentTo(twoRoot, [read]).map(row => row.params.mob_id)).toEqual([undefined, HOSTED_MOB]);
  }, 120_000);

  it("titles an order's item from the chosen team's own door: an item the app does not hold is read there by its id, once, and the launch team's items are not a hosted team's", async () => {
    // Each team's work graph holds an item of the same id: an item id can be the same in both teams.
    const held = { id: "goal-1", title: "Ship the release", status: "in_progress", revision: 4, claim: { owner: { key: { kind: "principal", id: "operator@example.test" } } } };
    const hostedHeld = { ...held, title: "Restock the support desk" };
    const handover = (mob: string) => ({ ...orderOf(mob, "unused"), kind: "transfer", subject: { item: { item_id: held.id, item_revision: held.revision } } });
    const twoRoot = await startOnTwoTeams({ launch: [handover(LAUNCH_MOB)], hosted: [handover(HOSTED_MOB)] }, { workGraph: { launch: [held], hosted: [hostedHeld] } });
    const ITEM_READ = "meta/workgraph/get";
    // The app has not read a work graph: it holds no title of the item. The panel reads that one item at the launch
    // team's door, by its id, and names the order by its title; the item's id is no name.
    await waitingShown("Ship the release");
    expect(sentTo(twoRoot, [ITEM_READ])).toEqual([{ method: ITEM_READ, params: { id: held.id } }]);
    // No list of items was read for it.
    expect(sentTo(twoRoot, ["meta/workgraph/snapshot", "meta/workgraph/list"])).toEqual([]);

    // The hosted team's order names an item of the same id. The app never holds a hosted team's items: the read
    // names the team's mob, and the order is titled by that team's item, not by the launch team's.
    chooseTeam(SUPPORT_TEAM);
    await waitingShown("Restock the support desk");
    expect(sentTo(twoRoot, [ITEM_READ])).toEqual([
      { method: ITEM_READ, params: { id: held.id } },
      { method: ITEM_READ, params: { id: held.id, mob_id: HOSTED_MOB } },
    ]);
    expect(screen.getByTestId("work-orders-panel").textContent?.includes("Ship the release")).toBe(false);

    // Back on the launch team, and on the hosted team again: what was read of each team's item is kept for the
    // session of the page, each for its own team, and is not read again.
    chooseTeam("");
    await waitingShown("Ship the release");
    chooseTeam(SUPPORT_TEAM);
    await waitingShown("Restock the support desk");
    await waitFor(() => expect(screen.getByTestId("work-orders").getAttribute("aria-busy")).toBe("false"), PAGE);
    expect(sentTo(twoRoot, [ITEM_READ])).toHaveLength(2);
  }, 120_000);

  it("reads the items of every listed order right behind a read of the lists, so that a filter and an opened detail send nothing to a team that went to sleep while its orders are shown", async () => {
    const held = { id: "goal-1", title: "Ship the release", status: "in_progress", revision: 4 };
    const ended = {
      ...orderOf(HOSTED_MOB, "unused"),
      id: "order-2",
      kind: "transfer",
      state: "withdrawn",
      terminal_at: "2030-12-31T12:00:00Z",
      subject: { item: { item_id: held.id, item_revision: held.revision } },
    };
    const twoRoot = await startOnTwoTeams(
      { launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE)] },
      { sleepers: false, workGraph: { launch: [], hosted: [held] } },
    );
    const ITEM_READ = "meta/workgraph/get";
    const readsOfHosted = () => sentTo(twoRoot, ORDER_READS).filter(({ params }) => params.mob_id === HOSTED_MOB);
    const rowsNow = () => [...document.querySelectorAll("[data-testid^='work-order:']")].map((node) => node.getAttribute("data-testid"));
    await waitingShown(LAUNCH_TITLE);
    chooseTeam(SUPPORT_TEAM);
    await waitingShown(HOSTED_TITLE);
    await waitFor(() => expect(readsOfHosted()).toHaveLength(3), PAGE);

    // The person narrows the list to what waits for an answer and reads the lists again: an ended order about a
    // work item comes with that read, and the filter hides it. Its item is read right then, behind the person's
    // own read, though the order is not shown.
    fireEvent.click(screen.getByTestId("work-orders-filter:waiting"));
    twoRoot.set({ workOrders: { launch: [orderOf(LAUNCH_MOB, LAUNCH_TITLE)], hosted: [orderOf(HOSTED_MOB, HOSTED_TITLE), ended] } });
    fireEvent.click(screen.getByTestId("work-orders-reread"));
    await waitFor(() => expect(readsOfHosted()).toHaveLength(6), PAGE);
    await waitFor(() => expect(sentTo(twoRoot, [ITEM_READ])).toEqual([{ method: ITEM_READ, params: { id: held.id, mob_id: HOSTED_MOB } }]), PAGE);
    await waitFor(() => expect(screen.getByTestId("work-orders").getAttribute("aria-busy")).toBe("false"), PAGE);
    expect(rowsNow()).toEqual(["work-order:acceptor:order-1"]);

    // The team goes to sleep while its orders are shown.
    twoRoot.set({ hostedState: "dormant" });
    await hostedListedAs(twoRoot, [SUPPORT_TEAM, `${TEAM_NAMES.hosted} (asleep)`]);
    expect(screen.getByTestId("work-orders-team-note").textContent).toBe(SHOWN_TEAM_ASLEEP_NOTE);
    expect(twoRoot.wakes()).toBe(0);
    const sentToHosted = naming(twoRoot, HOSTED_MOB).length;

    // The person takes the filter off: the ended order is shown, named by its item, and nothing was sent for it.
    fireEvent.click(screen.getByTestId("work-orders-filter:waiting"));
    await waitFor(() => expect(screen.queryByTestId("work-order:acceptor:order-2")?.querySelector(".work-orders__title")?.textContent).toBe("Ship the release"), PAGE);
    // The person opens its detail: nothing is sent for that either.
    fireEvent.click(screen.getByTestId("work-order:acceptor:order-2"));
    await screen.findByTestId("work-order-detail:order-2", undefined, PAGE);
    await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 600)); });
    // No request named the sleeping team's mob since it went to sleep: no order read, no item read, no wake.
    expect(naming(twoRoot, HOSTED_MOB)).toHaveLength(sentToHosted);
    expect(readsOfHosted()).toHaveLength(6);
    expect(sentTo(twoRoot, [ITEM_READ])).toHaveLength(1);
    expect(twoRoot.wakes()).toBe(0);
  }, 120_000);

  it("asks again, behind the next read of the lists, for an item whose read failed, and keeps the door's own refusal of an item for the session of the page", async () => {
    const held = { id: "goal-1", title: "Ship the release", status: "in_progress", revision: 4 };
    const about = (id: string, itemId: string) => ({ ...orderOf(LAUNCH_MOB, "unused"), id, kind: "transfer", subject: { item: { item_id: itemId, item_revision: 1 } } });
    // Two orders about work items. The launch team's work graph holds the item of the first and none of the
    // second's id. At first every read of one item fails, with an answered error that says nothing of the item.
    const twoRoot = await startOnTwoTeams(
      { launch: [about("order-1", held.id), about("order-2", "goal-2")], hosted: [] },
      { workGraph: { launch: [held], hosted: [] }, workGraphItemReadFault: { code: -32603, message: "internal error" } },
    );
    const ITEM_READ = "meta/workgraph/get";
    const itemReads = () => sentTo(twoRoot, [ITEM_READ]).map(({ params }) => String(params.id)).sort();
    const orderReads = () => sentTo(twoRoot, ORDER_READS).length;
    const titles = () => ["order-1", "order-2"].map((id) => screen.queryByTestId(`work-order:acceptor:${id}`)?.querySelector(".work-orders__title")?.textContent);
    const readAgain = async () => {
      const before = orderReads();
      fireEvent.click(screen.getByTestId("work-orders-reread"));
      await waitFor(() => expect(orderReads()).toBe(before + 3), PAGE);
      await waitFor(() => expect(screen.getByTestId("work-orders").getAttribute("aria-busy")).toBe("false"), PAGE);
    };
    await waitFor(() => expect(itemReads()).toEqual(["goal-1", "goal-2"]), PAGE);
    await waitFor(() => expect(titles()).toEqual(["A work item", "A work item"]), PAGE);

    // Nothing is kept of a read that failed: both items are asked for again, behind the next read of the lists
    // and not before it.
    await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 300)); });
    expect(itemReads()).toHaveLength(2);
    await readAgain();
    await waitFor(() => expect(itemReads()).toEqual(["goal-1", "goal-1", "goal-2", "goal-2"]), PAGE);
    expect(titles()).toEqual(["A work item", "A work item"]);

    // The door answers again. It gives the item it holds, and refuses the other as the real door refuses an id no
    // item holds and an item the caller is not shown: the work graph's own refusal, by its code and kind.
    twoRoot.set({ workGraphItemReadFault: null });
    await readAgain();
    await waitFor(() => expect(titles()).toEqual(["Ship the release", "A work item"]), PAGE);
    await waitFor(() => expect(itemReads()).toHaveLength(6), PAGE);

    // Both answers are kept for the session of the page: a later read of the lists asks for neither item, and
    // the refused one is still named by no id.
    await readAgain();
    await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 300)); });
    expect(itemReads()).toHaveLength(6);
    expect(titles()).toEqual(["Ship the release", "A work item"]);
    expect(screen.getByTestId("work-orders-panel").textContent?.includes("goal-2")).toBe(false);
  }, 120_000);

  it("is offered on a shared console over several team runtimes: every request names the runtime of the chosen team", async () => {
    const runtimes = [{ key: "repo-a", label: "Repo A", memory: false, workgraph: true }, { key: "repo-b", label: "Repo B", memory: false, workgraph: true }];
    const { transport, commands } = gateway({ features: ["work_orders.v1"], panelRuntimes: runtimes });
    const view = render(<ConsoleApp baseUrl="" storageNamespace={`${NAMESPACE}/shared`} transport={transport} />);
    await settled();
    await waitFor(() => expect(navEntry() !== null).toBe(true), PAGE);
    fireEvent.click(navEntry()!);
    await waitingShown(LAUNCH_TITLE);
    const orders = () => commands.filter((entry) => entry.command.startsWith("workOrder"));
    // The teams are the registry's runtimes, by their names; the first is asked until a person chooses.
    expect(optionsOf("work-orders-team")).toEqual([["runtime:repo-a", "Repo A"], ["runtime:repo-b", "Repo B"]]);
    expect(teamPicker().value).toBe("runtime:repo-a");
    await waitFor(() => expect(orders()).toHaveLength(3), PAGE);
    expect(orders().map((entry) => [entry.command, entry.params])).toEqual([
      [CONSOLE_COMMAND_NAMES.workOrderPending, { role: "acceptor", runtime_key: "repo-a" }],
      [CONSOLE_COMMAND_NAMES.workOrderList, { mine: "offerer", runtime_key: "repo-a" }],
      [CONSOLE_COMMAND_NAMES.workOrderList, { mine: "acceptor", runtime_key: "repo-a" }],
    ]);

    commands.length = 0;
    chooseTeam("runtime:repo-b");
    await waitingShown(REPO_B_TITLE);
    expect(teamPicker().value).toBe("runtime:repo-b");
    await declineWaiting("Not this week.", () => orders().filter((entry) => entry.command === CONSOLE_COMMAND_NAMES.workOrderDecline).length);
    expect(orders().slice(0, 3).map((entry) => entry.params)).toEqual([
      { role: "acceptor", runtime_key: "repo-b" },
      { mine: "offerer", runtime_key: "repo-b" },
      { mine: "acceptor", runtime_key: "repo-b" },
    ]);
    const decline = orders().find((entry) => entry.command === CONSOLE_COMMAND_NAMES.workOrderDecline)!;
    expect(decline.params).toEqual({ order_id: "order-1", expected_version: 3, operation_key: decline.params.operation_key, reason: { code: "unspecified", note: "Not this week." }, runtime_key: "repo-b" });
    // A request that names no mob is sent as the launch door's, with the runtime it names.
    expect(orders().every((entry) => entry.launchDoor === true && entry.params.mob_id === undefined)).toBe(true);
    // The choice is the one of the team panels: it is kept as theirs is.
    await waitFor(() => expect(Object.keys(window.localStorage).some((key) => window.localStorage.getItem(key) === "repo-b" || (window.localStorage.getItem(key) ?? "").includes('"repo-b"'))).toBe(true), PAGE);
    await waitFor(() => expect(screen.queryByTestId("work-order-said-text:acceptor:order-1")?.textContent).toBe("Declined."), PAGE);
    await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 20)); });
    view.unmount();

    // A shared console whose registry lists no team runtime has no team to ask: the panel says so, and asks no order door.
    const none = gateway({ features: ["work_orders.v1"], panelRuntimes: [] });
    render(<ConsoleApp baseUrl="" storageNamespace={`${NAMESPACE}/shared-none`} transport={none.transport} />);
    await settled();
    await waitFor(() => expect(navEntry() !== null).toBe(true), PAGE);
    fireEvent.click(navEntry()!);
    const panel = await screen.findByTestId("work-orders-panel", undefined, PAGE);
    await waitFor(() => expect(panel.textContent?.includes("No teams are running.")).toBe(true), PAGE);
    expect(screen.queryByTestId("work-orders") === null).toBe(true);
    expect(screen.queryByTestId("work-orders-team") === null).toBe(true);
    expect(none.commands.some((entry) => entry.command.startsWith("workOrder"))).toBe(false);
  }, 60_000);
});
