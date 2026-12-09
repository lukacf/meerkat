/**
 * The Work orders panel's door in the Console app: what the gateway's
 * capabilities offer, the door value, the panel's api over the console's
 * commands, and the values the panel is handed.
 */
import { describe, expect, it } from "vitest";

import { CONSOLE_RPC_METHODS } from "./contract";
import { CONSOLE_COMMAND_NAMES, ConsoleCapabilityUnavailableError } from "./headless";
import { workOrderRefusalOf, workOrderRefusalWords } from "./work-orders";
import {
  NO_CONSOLE_WORK_ORDERS,
  WORK_ORDERS_ALL_FEATURE,
  WORK_ORDERS_FEATURE,
  consoleWorkOrderDoor,
  consoleWorkOrdersApi,
  consoleWorkOrdersOffer,
  workOrderCommandError,
  workOrderItemReadRefused,
  workOrderItemTitles,
  workOrderOwnerTitle,
  workOrderTeamItems,
  workOrderTeamOption,
  workOrderTeamParams,
  workOrderTeams,
  workOrderTeamsNote,
  workOrderRunTelling,
  choosableWorkOrderTeam,
  SHOWN_TEAM_ASLEEP_NOTE,
  chosenWorkOrderTeam,
  TEAMS_ASLEEP_NOTE,
  LAUNCH_TEAM_LABEL,
  UNNAMED_TEAM_LABEL,
  type ConsoleWorkOrdersOffer,
} from "./work-orders-door";
import { createAgentDirectory } from "../../../packages/console-components/src/panel-kit/agents";
import { mobDoorTable } from "../../../packages/console-core/src/mob-door";

const READS = [CONSOLE_RPC_METHODS.workOrderList, CONSOLE_RPC_METHODS.workOrderPending];
const GET = CONSOLE_RPC_METHODS.workOrderGet;
const WRITES = [
  CONSOLE_RPC_METHODS.workOrderWithdraw,
  CONSOLE_RPC_METHODS.workOrderAccept,
  CONSOLE_RPC_METHODS.workOrderDecline,
  CONSOLE_RPC_METHODS.workOrderClose,
  CONSOLE_RPC_METHODS.workOrderSever,
];
/** What a gateway offers a person who may write and is no operator of the host, and what it offers an operator. */
const PERSON: ConsoleWorkOrdersOffer = { panel: true, writes: true, all: false };
const EVERYTHING: ConsoleWorkOrdersOffer = { panel: true, writes: true, all: true };

describe("what the gateway's capabilities offer of work orders", () => {
  it("names the features the gateway names, and the door's own methods", () => {
    expect(WORK_ORDERS_FEATURE).toBe("work_orders.v1");
    expect(WORK_ORDERS_ALL_FEATURE).toBe("work_orders.all.v1");
    expect([GET, ...READS, ...WRITES]).toEqual([
      "meta/workgraph/orders/get", "meta/workgraph/orders/list", "meta/workgraph/orders/pending",
      "meta/workgraph/orders/withdraw", "meta/workgraph/orders/accept",
      "meta/workgraph/orders/decline", "meta/workgraph/orders/close", "meta/workgraph/orders/sever",
    ]);
  });

  it("offers the panel only where the answer names the feature and lists the two list reads", () => {
    const all = [GET, ...READS, ...WRITES];
    expect(consoleWorkOrdersOffer({ methods: all, featureCapabilities: ["mob_addressing", "work_orders.v1"] })).toEqual(PERSON);
    // The methods without the feature: nothing. The gateway names the feature where its door serves work orders to this caller.
    expect(consoleWorkOrdersOffer({ methods: all, featureCapabilities: ["mob_addressing"] })).toEqual(NO_CONSOLE_WORK_ORDERS);
    expect(consoleWorkOrdersOffer({ methods: all })).toEqual(NO_CONSOLE_WORK_ORDERS);
    // The feature without a list read: nothing the panel could read.
    for (const missing of READS) {
      expect(consoleWorkOrdersOffer({ methods: all.filter((method) => method !== missing), featureCapabilities: [WORK_ORDERS_FEATURE] }), missing).toEqual(NO_CONSOLE_WORK_ORDERS);
    }
    // Another feature of the family, a name that only resembles it, and members that are no lists: nothing.
    for (const featureCapabilities of [["work_orders.launch_declaration.v1"], ["work_orders.v2"], ["WORK_ORDERS.V1"], "work_orders.v1", { "work_orders.v1": true }, null]) {
      expect(consoleWorkOrdersOffer({ methods: all, featureCapabilities }), JSON.stringify(featureCapabilities)).toEqual(NO_CONSOLE_WORK_ORDERS);
    }
    expect(consoleWorkOrdersOffer({ methods: "meta/workgraph/orders/list", featureCapabilities: [WORK_ORDERS_FEATURE] })).toEqual(NO_CONSOLE_WORK_ORDERS);
    for (const none of [null, undefined, {}]) expect(consoleWorkOrdersOffer(none), String(none)).toEqual(NO_CONSOLE_WORK_ORDERS);
    expect(NO_CONSOLE_WORK_ORDERS).toEqual({ panel: false, writes: false, all: false });
  });

  it("offers the writes only where every write is listed, whatever else is", () => {
    const featureCapabilities = [WORK_ORDERS_FEATURE];
    // The console sends no offer, so whether the gateway lists that method says nothing of its writes.
    expect(WRITES).not.toContain(CONSOLE_RPC_METHODS.workOrderOffer);
    expect(consoleWorkOrdersOffer({ methods: [...READS, ...WRITES, CONSOLE_RPC_METHODS.workOrderOffer], featureCapabilities }).writes).toBe(true);
    expect(consoleWorkOrdersOffer({ methods: [...READS, CONSOLE_RPC_METHODS.workOrderOffer], featureCapabilities }).writes).toBe(false);
    expect(consoleWorkOrdersOffer({ methods: READS, featureCapabilities })).toEqual({ panel: true, writes: false, all: false });
    // The panel reads no order by its id: whether the gateway lists that read says nothing here.
    expect(consoleWorkOrdersOffer({ methods: [...READS, GET], featureCapabilities })).toEqual({ panel: true, writes: false, all: false });
    expect(consoleWorkOrdersOffer({ methods: [...READS, ...WRITES], featureCapabilities })).toEqual(PERSON);
    for (const missing of WRITES) {
      expect(consoleWorkOrdersOffer({ methods: [...READS, GET, ...WRITES.filter((method) => method !== missing)], featureCapabilities }), missing)
        .toEqual({ panel: true, writes: false, all: false });
    }
  });

  it("offers the list of every order only where the answer names its feature beside the panel's", () => {
    const all = [GET, ...READS, ...WRITES];
    expect(consoleWorkOrdersOffer({ methods: all, featureCapabilities: [WORK_ORDERS_FEATURE, WORK_ORDERS_ALL_FEATURE] })).toEqual(EVERYTHING);
    // A caller that may read and not write is still told that it is an operator.
    expect(consoleWorkOrdersOffer({ methods: READS, featureCapabilities: [WORK_ORDERS_ALL_FEATURE, WORK_ORDERS_FEATURE] })).toEqual({ panel: true, writes: false, all: true });
    // Its feature alone opens no panel, and a name that only resembles it opens no list.
    expect(consoleWorkOrdersOffer({ methods: all, featureCapabilities: [WORK_ORDERS_ALL_FEATURE] })).toEqual(NO_CONSOLE_WORK_ORDERS);
    for (const other of ["work_orders.all", "work_orders.all.v2", "WORK_ORDERS.ALL.V1", "work_orders.all.v10", " work_orders.all.v1"]) {
      expect(consoleWorkOrdersOffer({ methods: all, featureCapabilities: [WORK_ORDERS_FEATURE, other] }), other).toEqual(PERSON);
    }
  });
});

describe("the door value the panel is handed", () => {
  it("says read-only as the console says it, and writes as the gateway lists them", () => {
    expect(consoleWorkOrderDoor({ readOnly: false, offer: PERSON })).toEqual({ readOnly: false, writes: true, operator: false });
    expect(consoleWorkOrderDoor({ readOnly: true, offer: PERSON }).readOnly).toBe(true);
    expect(consoleWorkOrderDoor({ readOnly: false, offer: { panel: true, writes: false, all: false } }).writes).toBe(false);
    // Only `true` says the writes are listed.
    expect(consoleWorkOrderDoor({ readOnly: false, offer: { panel: true, writes: "yes" as unknown as boolean, all: false } }).writes).toBe(false);
  });

  it("says the caller is an operator only where the gateway names the feature of the list of every order to it", () => {
    const operator = (offer: ConsoleWorkOrdersOffer, readOnly = false) => consoleWorkOrderDoor({ readOnly, offer }).operator;
    expect(operator(EVERYTHING)).toBe(true);
    // The gateway says who is one: a read-only console, and a caller that may not write, are told as any other.
    expect(operator(EVERYTHING, true)).toBe(true);
    expect(operator({ panel: true, writes: false, all: true })).toBe(true);
    // A caller the feature is not named to is none, whatever else the console knows of it; only `true` counts.
    expect(operator(PERSON)).toBe(false);
    expect(operator({ panel: true, writes: true, all: "yes" as unknown as boolean })).toBe(false);
    expect(operator(NO_CONSOLE_WORK_ORDERS)).toBe(false);
  });
});

describe("the panel's api over the console's commands", () => {
  const recorded = () => {
    const calls: Array<{ command: string; params: Record<string, unknown> }> = [];
    const run = async (command: string, params: Record<string, unknown>) => { calls.push({ command, params }); return { answered: command }; };
    return { calls, run };
  };
  const DOOR = { readOnly: false, writes: true, operator: true };

  it("asks the lists in so many words, and continues a list from its cursor", async () => {
    const { calls, run } = recorded();
    const api = consoleWorkOrdersApi({ door: DOOR, run });
    expect(api.door).toBe(DOOR);
    expect(await api.read({ list: "pending", side: "acceptor" })).toEqual({ answered: CONSOLE_COMMAND_NAMES.workOrderPending });
    await api.read({ list: "mine", side: "offerer" });
    await api.read({ list: "mine", side: "acceptor" });
    await api.read({ list: "all" });
    await api.read({ list: "pending", side: "acceptor" }, "cursor-2");
    await api.read({ list: "mine", side: "offerer" }, "cursor-3");
    await api.read({ list: "mine", side: "acceptor" }, "");
    await api.read({ list: "all" }, "cursor-4");
    expect(calls).toEqual([
      // The door's default part of a pending read is the offerer's: the offers that wait for the caller name the acceptor.
      { command: CONSOLE_COMMAND_NAMES.workOrderPending, params: { role: "acceptor" } },
      { command: CONSOLE_COMMAND_NAMES.workOrderList, params: { mine: "offerer" } },
      { command: CONSOLE_COMMAND_NAMES.workOrderList, params: { mine: "acceptor" } },
      // Every order of the team: the word, and no side.
      { command: CONSOLE_COMMAND_NAMES.workOrderList, params: { all: true } },
      { command: CONSOLE_COMMAND_NAMES.workOrderPending, params: { role: "acceptor", cursor: "cursor-2" } },
      { command: CONSOLE_COMMAND_NAMES.workOrderList, params: { mine: "offerer", cursor: "cursor-3" } },
      { command: CONSOLE_COMMAND_NAMES.workOrderList, params: { mine: "acceptor" } },
      { command: CONSOLE_COMMAND_NAMES.workOrderList, params: { all: true, cursor: "cursor-4" } },
    ]);
  });

  it("sends a write as the door's method of that name, with the params as given and nothing added", async () => {
    const { calls, run } = recorded();
    const api = consoleWorkOrdersApi({ door: DOOR, run });
    const params = { order_id: "order-1", expected_version: 3, operation_key: "key-1" };
    for (const write of ["withdraw", "accept", "decline", "close", "sever"] as const) await api.send(write, params);
    expect(calls.map((call) => call.command)).toEqual([
      CONSOLE_COMMAND_NAMES.workOrderWithdraw, CONSOLE_COMMAND_NAMES.workOrderAccept,
      CONSOLE_COMMAND_NAMES.workOrderDecline, CONSOLE_COMMAND_NAMES.workOrderClose, CONSOLE_COMMAND_NAMES.workOrderSever,
    ]);
    for (const call of calls) expect(call.params).toBe(params);
  });

  it("is the lists, the writes and the read of one work item, and nothing else: no read of one order by its id, and no offer", async () => {
    const { calls, run } = recorded();
    const api = consoleWorkOrdersApi({ door: DOOR, run });
    expect(Object.keys(api).sort()).toEqual(["door", "read", "readItem", "send"]);
    expect(calls).toEqual([]);
  });

  it("reads one work item by its id, at the team's door, and says what the gateway answered of its title and description", async () => {
    const calls: Array<{ command: string; params: Record<string, unknown> }> = [];
    const answers: Record<string, unknown> = {
      "item-1": { item: { id: "item-1", title: " Count the vault ", description: "Before the audit.", status: "completed" } },
      "item-2": { item: { id: "item-2", title: "" } },
      "item-3": {},
    };
    const run = async (command: string, params: Record<string, unknown>) => { calls.push({ command, params }); return answers[params.id as string]; };
    const api = consoleWorkOrdersApi({ door: DOOR, run });
    expect(await api.readItem?.("item-1")).toEqual({ title: "Count the vault", description: "Before the audit." });
    // An answer that holds no words gives none.
    expect(await api.readItem?.("item-2")).toEqual({ title: null, description: null });
    expect(await api.readItem?.("item-3")).toEqual({ title: null, description: null });
    // One item by its id: the gateway's read of one item, and no list of items.
    expect(calls).toEqual([
      { command: CONSOLE_COMMAND_NAMES.workgraphGet, params: { id: "item-1" } },
      { command: CONSOLE_COMMAND_NAMES.workgraphGet, params: { id: "item-2" } },
      { command: CONSOLE_COMMAND_NAMES.workgraphGet, params: { id: "item-3" } },
    ]);
    // A hosted team's item is read at that team's door.
    calls.length = 0;
    const hosted = consoleWorkOrdersApi({ door: DOOR, run, team: { key: "k", label: "L", mobId: "support", runtimeKey: null, standing: "loaded" } });
    await hosted.readItem?.("item-1");
    expect(calls).toEqual([{ command: CONSOLE_COMMAND_NAMES.workgraphGet, params: { id: "item-1", mob_id: "support" } }]);
  });

  it("takes the work graph's refusal of an item, the console's refusal of access and a request that was not sent as no item; any other error stays an error", async () => {
    const itemFrom = (error: unknown) => consoleWorkOrdersApi({ door: DOOR, run: async () => { throw error; } }).readItem?.("item-1").then((item) => ({ item }), (thrown: unknown) => ({ thrown }));
    // The work graph holds no item of that id, or none this caller may read: one answer for both, the door's general
    // refusal with a text. It is told by its code and kind; the text is not read.
    const hidden = Object.assign(new Error("workgraph error"), { rpcError: { code: -32000, message: "work item item-1 not found in realm 'mob.ops' namespace 'default'", data: { kind: "workgraph_error", detail: "work item item-1 not found" } } });
    const denied = Object.assign(new Error("403"), { httpStatus: 403, responseRpcError: { code: -32030, message: "access denied: workgraph.view", data: { kind: "access_denied" } } });
    // The console sent nothing: the method is not listed for this caller.
    const notListed = new ConsoleCapabilityUnavailableError("meta/workgraph/get", { methods: [] });
    for (const error of [hidden, denied, notListed]) {
      // The api reads the error as the command path's reading of it: that marks a request that was not sent.
      expect(workOrderItemReadRefused(workOrderCommandError(error))).toBe(true);
      expect(await itemFrom(error)).toEqual({ item: null });
    }
    // An answer that is about something else says nothing of the item: the team's mob is not served, the team has no
    // work graph, the gateway failed, the request was malformed, a code under another kind.
    const answeredOtherwise = [
      { code: -32602, message: "the mob support is not served here", data: { kind: "foreign_mob_target", requested_mob_id: "support" } },
      { code: -32041, message: "workgraph is not configured on this runtime", data: { kind: "workgraph_unavailable" } },
      { code: -32603, message: "internal error" },
      { code: -32000, message: "something else", data: { kind: "server_error" } },
      { code: -32042, message: "workgraph conflict", data: { kind: "workgraph_error" } },
    ].map((rpcError) => Object.assign(new Error(rpcError.message), { rpcError }));
    // No answer at all.
    const lost = Object.assign(new Error("timed out"), { transportFailure: "timeout" });
    const failed = new Error("connection failed");
    for (const error of [...answeredOtherwise, lost, failed, "text", null]) {
      expect(workOrderItemReadRefused(workOrderCommandError(error))).toBe(false);
      expect(await itemFrom(error)).toEqual({ thrown: error });
    }
  });

  it("passes an answered error on unchanged, so the panel tells the refusal by its code", async () => {
    // What the command path throws for an answered JSON-RPC error: an Error that carries the error object as `rpcError`.
    const refused = Object.assign(new Error("meta/workgraph/orders/accept RPC error: stale work order version"), {
      rpcError: { code: -32061, message: "stale work order version", data: { kind: "stale_order_version", order_id: "order-1", expected: 3, current: 4 } },
    });
    // ... and for a refused response of another status: `responseRpcError`.
    const unauthenticated = Object.assign(new Error("401"), { httpStatus: 401, responseRpcError: { code: -32001, message: "sign in", data: { kind: "unauthenticated" } } });
    // No answer at all.
    const lost = Object.assign(new Error("timed out"), { transportFailure: "timeout" });
    for (const error of [refused, unauthenticated, lost, new Error("connection failed"), "text", null]) {
      const api = consoleWorkOrdersApi({ door: DOOR, run: async () => { throw error; } });
      expect(await api.send("accept", {}).then(() => "answered", (thrown) => thrown)).toBe(error);
      expect(await api.read({ list: "mine", side: "offerer" }).then(() => "answered", (thrown) => thrown)).toBe(error);
      expect(await api.read({ list: "all" }).then(() => "answered", (thrown) => thrown)).toBe(error);
      expect(workOrderCommandError(error)).toBe(error);
    }
    expect(workOrderRefusalOf(refused)).toEqual({ kind: "stale_order_version", data: { kind: "stale_order_version", order_id: "order-1", expected: 3, current: 4 }, detail: "stale work order version" });
    expect(workOrderRefusalOf(unauthenticated)?.origin).toBe("gateway");
    expect(workOrderRefusalOf(lost)).toBeNull();
  });

  it("marks an error that says the console sent nothing, by the error's typed members and never by its text", async () => {
    const notListed = new ConsoleCapabilityUnavailableError("meta/workgraph/orders/accept", { methods: [] });
    const callerUnknown = Object.assign(new Error("the console does not know its caller"), { transportFailure: "caller_unknown" });
    const signIn = Object.assign(new Error("sign in"), { transportFailure: "sign_in_redirect" });
    for (const error of [notListed, callerUnknown, signIn]) {
      const api = consoleWorkOrdersApi({ door: DOOR, run: async () => { throw error; } });
      const thrown = await api.send("accept", {}).then(() => null, (caught) => caught as { workOrderNotSent?: unknown; cause?: unknown; message?: string });
      expect(thrown?.workOrderNotSent).toBe(true);
      expect(thrown?.cause).toBe(error);
      expect(thrown?.message).toBe(error.message);
      // The panel says that nothing reached the door, not that an answer was lost.
      const refusal = workOrderRefusalOf(thrown);
      expect(refusal?.origin).toBe("console");
      expect(workOrderRefusalWords(refusal!, "accept")).toBe("The console sent nothing: it cannot reach the work order door. Nothing was changed.");
    }
    // A text that only says so marks nothing: the request may have been made.
    for (const error of [new Error("Meta capability missing for meta/workgraph/orders/accept"), Object.assign(new Error("x"), { kind: "console-member-door-unknown" }), Object.assign(new Error("x"), { transportFailure: "timeout" })]) {
      expect(workOrderCommandError(error)).toBe(error);
      expect(workOrderRefusalOf(workOrderCommandError(error))).toBeNull();
    }
    // An answered error is never marked, whatever else it carries.
    const answered = Object.assign(new Error("x"), { kind: "console-capability-unavailable", rpcError: { code: -32030, data: { kind: "access_denied" } } });
    expect(workOrderCommandError(answered)).toBe(answered);
  });
});

describe("the teams whose work orders can be asked for", () => {
  const NAMES: Record<string, string> = { ops: "Ops team", support: "Support desk" };
  const mobName = (mobId: string) => NAMES[mobId];
  const DOORS = new Map<string, string | null>([["ops", null], ["research", null], ["support", "support"], ["support-night", "support"], ["billing", "billing"]]);
  const notLoaded = new Set<string>();
  // The console's list says every mob runs, unless a row says otherwise.
  const listedMobs = [...DOORS.keys()].map((mob_id) => ({ mob_id, state: "running" }));

  it("lists the launch team alone on a gateway that judges no request's mob", () => {
    expect(workOrderTeams({ addressing: false, doors: DOORS, notLoaded, listedMobs, launchMobId: "ops", mobName })).toEqual([{ key: "", label: "Ops team", mobId: null, runtimeKey: null, standing: "loaded" }]);
    // Only `true` says that the gateway judges a request's mob.
    expect(workOrderTeams({ addressing: "yes" as unknown as boolean, doors: DOORS, notLoaded, listedMobs, launchMobId: "ops", mobName })).toHaveLength(1);
    // A launch team without a name is "This team", never its id.
    expect(workOrderTeams({ addressing: false, doors: new Map(), notLoaded, listedMobs, launchMobId: null, mobName })[0].label).toBe("This team");
    expect(workOrderTeams({ addressing: false, doors: new Map(), notLoaded, listedMobs, launchMobId: "nameless", mobName })[0].label).toBe("This team");
    expect(LAUNCH_TEAM_LABEL).toBe("This team");
  });

  it("lists every hosted team beside the launch team: a mob that is its own door, by its name for people", () => {
    expect(workOrderTeams({ addressing: true, doors: DOORS, notLoaded, listedMobs, launchMobId: "ops", mobName })).toEqual([
      { key: "", label: "Ops team", mobId: null, runtimeKey: null, standing: "loaded" },
      { key: "mob:support", label: "Support desk", mobId: "support", runtimeKey: null, standing: "loaded" },
      // A hosted team the console has no name for is "Another team", never its id.
      { key: "mob:billing", label: "Another team", mobId: "billing", runtimeKey: null, standing: "loaded" },
    ]);
    expect(UNNAMED_TEAM_LABEL).toBe("Another team");
    // A mob nested under another door (research under the launch door, support-night under support) is that door's, and no team here.
    // The launch mob is the launch team even where the table lists it as its own door.
    const odd = new Map<string, string | null>([["ops", "ops"], ["support", "support"], ["", ""]]);
    expect(workOrderTeams({ addressing: true, doors: odd, notLoaded, listedMobs, launchMobId: "ops", mobName }).map((team) => team.key)).toEqual(["", "mob:support"]);
  });

  /** The teams where the table says some mobs are not loaded and the list says each mob's state. */
  const standingTeams = (asleep: string[], states: Record<string, "running" | "stopped" | "dormant" | "unavailable" | "unknown"> = {}) =>
    workOrderTeams({
      addressing: true,
      doors: DOORS,
      notLoaded: new Set(asleep),
      listedMobs: [...DOORS.keys()].map((mob_id) => ({ mob_id, state: states[mob_id] ?? "running" })),
      launchMobId: "ops",
      mobName,
    });

  it("lists a hosted team that is not loaded too, with its standing: asleep where the list says so, unavailable otherwise", () => {
    const standings = (teams: ReturnType<typeof standingTeams>) => teams.map((team) => [team.key, team.standing]);
    expect(standings(standingTeams(["support", "billing"], { support: "dormant", billing: "unavailable" }))).toEqual([
      ["", "loaded"], ["mob:support", "asleep"], ["mob:billing", "unavailable"],
    ]);
    // A team is loaded only where the table and the list agree that it is: a state that is not a loaded one makes it unavailable
    // also where the table does not count it as not loaded, and a state alone makes no team asleep.
    expect(standings(standingTeams([], { support: "dormant", billing: "unavailable" }))).toEqual([["", "loaded"], ["mob:support", "unavailable"], ["mob:billing", "unavailable"]]);
    expect(standings(standingTeams([], { support: "stopped", billing: "unknown" }))).toEqual([["", "loaded"], ["mob:support", "loaded"], ["mob:billing", "unavailable"]]);
    // Of a team that is not loaded, only `dormant` says asleep: with any other state, or none, it is unavailable (nothing is asked of it).
    for (const state of ["running", "stopped", "unknown", "unavailable", undefined] as const) {
      expect(standings(standingTeams(["support"], state ? { support: state } : {}))[1], String(state)).toEqual(["mob:support", "unavailable"]);
    }
    // The launch team is loaded whatever the table says of the launch mob; a mob nested under a door changes nothing.
    expect(standings(standingTeams(["ops", "research", "support-night"], { ops: "dormant" }))).toEqual([["", "loaded"], ["mob:support", "loaded"], ["mob:billing", "loaded"]]);
  });

  it("counts a team loaded only on a state it knows as loaded: an unknown word, or no state, is unavailable and never asked, through the console's own table", () => {
    // The list as a gateway writes it; the table of doors is the console's own, built from it.
    const mobs = [
      { mob_id: "ops", default: true, state: "running", provenance: "host" },
      { mob_id: "support", state: "running", provenance: "host" },
      { mob_id: "night", state: "stopped", provenance: "host" },
      { mob_id: "paused", state: "paused", provenance: "host" },
      { mob_id: "blank", provenance: "host" },
      { mob_id: "archive", state: "dormant", provenance: "host" },
      { mob_id: "billing", state: "unavailable", provenance: "host" },
    ];
    const table = mobDoorTable(mobs, "ops", true);
    // The table counts only the two states it knows as not loaded: the unknown word and the missing state are not among them.
    expect([...table.notLoaded].sort()).toEqual(["archive", "billing"]);
    const teams = workOrderTeams({ addressing: true, doors: table.doors, notLoaded: table.notLoaded, listedMobs: mobs, launchMobId: table.launchMobId, mobName });
    expect(teams.map((team) => [team.key, team.standing])).toEqual([
      ["", "loaded"],
      ["mob:support", "loaded"],
      ["mob:night", "loaded"],
      ["mob:paused", "unavailable"],
      ["mob:blank", "unavailable"],
      ["mob:archive", "asleep"],
      ["mob:billing", "unavailable"],
    ]);
    // Such a team is listed, cannot be chosen, and a remembered choice of it is never the team that is asked.
    for (const key of ["mob:paused", "mob:blank"]) {
      const team = teams.find((listed) => listed.key === key)!;
      expect(workOrderTeamOption(team).disabled, key).toBe(true);
      expect(choosableWorkOrderTeam(teams, key), key).toBeNull();
      expect(chosenWorkOrderTeam(teams, key, key)?.key, key).toBe("");
    }
    // A list that names the mob by no state at all, or that is missing, is the same.
    for (const listed of [[{ mob_id: "support" }], [{ mob_id: "support", state: null }], [], null, undefined]) {
      const [, support] = workOrderTeams({ addressing: true, doors: table.doors, notLoaded: table.notLoaded, listedMobs: listed, launchMobId: table.launchMobId, mobName });
      expect(support.standing, JSON.stringify(listed)).toBe("unavailable");
    }
  });

  it("skips a list entry that is null or whose id is no text, and reads the entry of the mob by its id", () => {
    const listed = [null, undefined, { mob_id: 7 }, { mob_id: null }, {}, { mob_id: " support ", state: "dormant" }, { mob_id: "billing", state: "running" }] as unknown as Parameters<typeof workOrderTeams>[0]["listedMobs"];
    const teams = workOrderTeams({ addressing: true, doors: DOORS, notLoaded: new Set(["support"]), listedMobs: listed, launchMobId: "ops", mobName });
    expect(teams.map((team) => [team.key, team.standing])).toEqual([["", "loaded"], ["mob:support", "asleep"], ["mob:billing", "loaded"]]);
    // The first entry of a mob is the one read.
    const twice = [{ mob_id: "support", state: "running" }, { mob_id: "support", state: "dormant" }, { mob_id: "billing", state: "running" }];
    expect(workOrderTeams({ addressing: true, doors: DOORS, notLoaded, listedMobs: twice, launchMobId: "ops", mobName })[1].standing).toBe("loaded");
  });

  it("keys a hosted team by its id and the marker of identity its list entry carries: a mob created again under the id is another team", () => {
    const teamsOf = (incarnation: unknown) => workOrderTeams({
      addressing: true,
      doors: DOORS,
      notLoaded,
      listedMobs: [{ mob_id: "support", state: "running", incarnation: incarnation as string }, { mob_id: "billing", state: "running" }],
      launchMobId: "ops",
      mobName,
    });
    const first = teamsOf("one");
    const again = teamsOf(" two ");
    expect(first.map((team) => team.key)).toEqual(["", "mob:support@one", "mob:billing"]);
    expect(again.map((team) => team.key)).toEqual(["", "mob:support@two", "mob:billing"]);
    // Its request names the same mob; only what the console keeps for the team is another's.
    expect([first[1].mobId, again[1].mobId]).toEqual(["support", "support"]);
    // The choice of the former team, and the person's act for it, are not the new team's: the launch team is asked.
    expect(chosenWorkOrderTeam(first, "mob:support@one", "mob:support@one")?.key).toBe("mob:support@one");
    expect(chosenWorkOrderTeam(again, "mob:support@one", "mob:support@one")?.key).toBe("");
    // A list that carries no marker for a mob keys it by its id alone: a mob created again cannot be told apart there.
    for (const none of [undefined, null, "", "  ", 7]) expect(teamsOf(none)[1].key, String(none)).toBe("mob:support");
  });

  it("gives no two teams one key, whatever their ids and markers hold: the parts are escaped, and only the mark between them is plain", () => {
    // The mob "a" with the marker "b", the mob "a@b" with none, and the mob "a" with the marker "b@c": three teams, three keys.
    const doors = new Map<string, string | null>([["a", "a"], ["a@b", "a@b"], ["c", "c"], ["d%40e", "d%40e"], ["e@f@g", "e@f@g"], ["h", "h"]]);
    const keys = workOrderTeams({
      addressing: true,
      doors,
      notLoaded,
      listedMobs: [
        { mob_id: "a", state: "running", incarnation: "b" },
        { mob_id: "a@b", state: "running" },
        { mob_id: "c", state: "running", incarnation: "b@c" },
        { mob_id: "d%40e", state: "running" },
        // More than one mark in a part: each is escaped.
        { mob_id: "e@f@g", state: "running" },
        { mob_id: "h", state: "running", incarnation: "i%j%k" },
      ],
      launchMobId: "ops",
      mobName,
    }).map((team) => [team.key, team.mobId]);
    expect(keys).toEqual([
      ["", null], ["mob:a@b", "a"], ["mob:a%40b", "a@b"], ["mob:c@b%40c", "c"], ["mob:d%2540e", "d%40e"],
      ["mob:e%40f%40g", "e@f@g"], ["mob:h@i%25j%25k", "h"],
    ]);
    expect(new Set(keys.map(([key]) => key)).size).toBe(keys.length);
  });

  it("keys a team whose id or marker is not well-formed text without throwing, each by its own key", () => {
    // A lone surrogate in an id, in a marker, and two ids that differ only in which lone surrogate they hold.
    const high = "x\ud800";
    const other = "x\ud801";
    const doors = new Map<string, string | null>([[high, high], [other, other], ["plain", "plain"]]);
    const teamsOf = () => workOrderTeams({
      addressing: true,
      doors,
      notLoaded,
      listedMobs: [
        { mob_id: high, state: "running", incarnation: "one" },
        { mob_id: other, state: "running" },
        { mob_id: "plain", state: "running", incarnation: "m\udc00@" },
      ],
      launchMobId: "ops",
      mobName,
    });
    expect(teamsOf).not.toThrow();
    const teams = teamsOf();
    expect(teams.map((team) => team.key)).toEqual(["", `mob:${high}@one`, `mob:${other}`, "mob:plain@m\udc00%40"]);
    expect(new Set(teams.map((team) => team.key)).size).toBe(4);
    // Each is its own team to choose, and its option is drawn.
    for (const team of teams) {
      expect(chosenWorkOrderTeam(teams, team.key)?.key).toBe(team.key);
      expect(workOrderTeamOption(team).value).toBe(team.key);
    }
  });

  it("takes as a person's choice only a listed team that is not unavailable", () => {
    const teams = standingTeams(["support", "billing"], { support: "dormant", billing: "unavailable" });
    expect(choosableWorkOrderTeam(teams, "")?.key).toBe("");
    // A team that is asleep can be chosen: choosing it is what wakes it.
    expect(choosableWorkOrderTeam(teams, "mob:support")?.standing).toBe("asleep");
    // An unavailable team, and a key that names no listed team, are no choice.
    for (const key of ["mob:billing", "mob:ghost", "support", "runtime:repo-a"]) expect(choosableWorkOrderTeam(teams, key), key).toBeNull();
    expect(choosableWorkOrderTeam([], "")).toBeNull();
  });

  it("asks a team that is asleep only as the person's own choice, and a team that is unavailable never", () => {
    const teams = standingTeams(["support", "billing"], { support: "dormant", billing: "unavailable" });
    // A remembered choice of a team that is asleep is not asked: the launch team is.
    expect(chosenWorkOrderTeam(teams, "mob:support")?.key).toBe("");
    for (const act of [null, undefined, "", "mob:billing", "support"]) expect(chosenWorkOrderTeam(teams, "mob:support", act)?.key, String(act)).toBe("");
    // The person chose it in the picker: it is the team, and asking it is what wakes it.
    expect(chosenWorkOrderTeam(teams, "mob:support", "mob:support")).toEqual({ key: "mob:support", label: "Support desk", mobId: "support", runtimeKey: null, standing: "asleep" });
    // A team that is unavailable is never the team, whatever chose it.
    for (const act of [null, "mob:billing"]) expect(chosenWorkOrderTeam(teams, "mob:billing", act)?.key, String(act)).toBe("");
    // A loaded team needs no act, and an act for one team chooses no other.
    const loaded = standingTeams(["billing"], { billing: "dormant" });
    expect(chosenWorkOrderTeam(loaded, "mob:support")?.key).toBe("mob:support");
    expect(chosenWorkOrderTeam(loaded, "mob:support", "mob:billing")?.key).toBe("mob:support");
    expect(chosenWorkOrderTeam(loaded, "mob:billing", "mob:billing")?.key).toBe("mob:billing");
    // Where the first listed team is not loaded, the first loaded one is asked; where none is loaded, none.
    const [launch, support] = teams;
    expect(chosenWorkOrderTeam([support, launch], "mob:billing")?.key).toBe("");
    expect(chosenWorkOrderTeam([support], "", "")).toBeNull();
  });

  it("lists a team in the picker by its name, marks one that is asleep, and disables one that is unavailable", () => {
    const [launch, support, billing] = standingTeams(["support", "billing"], { support: "dormant", billing: "unavailable" });
    expect(workOrderTeamOption(launch)).toEqual({ value: "", label: "Ops team" });
    expect(workOrderTeamOption(support)).toEqual({ value: "mob:support", label: "Support desk (asleep)" });
    // The list gives no reason beyond the state: the option says only that the team is unavailable.
    expect(workOrderTeamOption(billing)).toEqual({ value: "mob:billing", label: "Another team (unavailable)", disabled: true });
  });

  it("says beside the picker which act of a person wakes a team that is asleep: choosing one that is listed, or acting on the one that is shown", () => {
    const teams = standingTeams(["support", "billing"], { support: "dormant", billing: "unavailable" });
    const [launch, support] = teams;
    // The launch team is shown and another team is asleep: orders may wait there, and choosing it wakes it.
    expect(workOrderTeamsNote(teams, launch)).toBe(TEAMS_ASLEEP_NOTE);
    expect(TEAMS_ASLEEP_NOTE).toBe("Work orders may wait in a team that is asleep. Choosing it wakes it.");
    // The team that is shown is the one asleep: the picker cannot choose it again, so the line names the acts that wake it instead.
    expect(workOrderTeamsNote(teams, support)).toBe(SHOWN_TEAM_ASLEEP_NOTE);
    expect(SHOWN_TEAM_ASLEEP_NOTE).toBe("This team is asleep. Reading its work orders again, or sending anything to it, wakes it.");
    // The shown team is asleep and so is another: both are said, the shown team's first.
    const two = standingTeams(["support", "billing"], { support: "dormant", billing: "dormant" });
    expect(workOrderTeamsNote(two, two[1])).toBe(`${SHOWN_TEAM_ASLEEP_NOTE} ${TEAMS_ASLEEP_NOTE}`);
    // No team shown (or none known): only the listed teams are spoken of.
    for (const none of [null, undefined]) expect(workOrderTeamsNote(teams, none)).toBe(TEAMS_ASLEEP_NOTE);
    // An unavailable team, or none that is not loaded, needs no such line.
    const none = standingTeams(["billing"], { billing: "unavailable" });
    expect(workOrderTeamsNote(none, none[0])).toBeNull();
    expect(workOrderTeamsNote(standingTeams([]), launch)).toBeNull();
    expect(workOrderTeamsNote([], null)).toBeNull();
  });

  it("says of each command of a waking team whether it was answered, and hands on its answer or its error unchanged", async () => {
    const told: boolean[] = [];
    const error = new Error("no answer");
    const answers: Record<string, unknown> = { [CONSOLE_COMMAND_NAMES.workOrderPending]: { orders: [] } };
    const run = async (command: string, params: Record<string, unknown>) => {
      if (!(command in answers)) throw error;
      return { ...(answers[command] as object), asked: params };
    };
    const telling = workOrderRunTelling(run as Parameters<typeof workOrderRunTelling>[0], (answered) => told.push(answered));
    expect(await telling(CONSOLE_COMMAND_NAMES.workOrderPending, { role: "acceptor" })).toEqual({ orders: [], asked: { role: "acceptor" } });
    expect(told).toEqual([true]);
    await expect(telling(CONSOLE_COMMAND_NAMES.workOrderList, { mine: "offerer" })).rejects.toBe(error);
    expect(told).toEqual([true, false]);
    // An answered refusal is an answer: the error carries a JSON-RPC error, as an answer or in the body of a response. Whose refusal it is, it does not say.
    for (const refusal of [
      Object.assign(new Error("refused"), { rpcError: { code: -32041, message: "workgraph is not configured", data: { kind: "workgraph_unavailable" } } }),
      Object.assign(new Error("refused"), { responseRpcError: { code: -32061, message: "no", data: { kind: "order_not_found" } } }),
      { rpcError: null },
    ]) {
      told.length = 0;
      const refusing = workOrderRunTelling((async () => { throw refusal; }) as Parameters<typeof workOrderRunTelling>[0], (answered) => told.push(answered));
      await expect(refusing(CONSOLE_COMMAND_NAMES.workOrderPending, {})).rejects.toBe(refusal);
      expect(told, JSON.stringify(refusal)).toEqual([true]);
    }
    // Anything else that is thrown is no answer.
    for (const nothing of [new Error("timed out"), Object.assign(new Error("gateway"), { httpStatus: 504 }), "lost", null, undefined, {}]) {
      told.length = 0;
      const silent = workOrderRunTelling((async () => { throw nothing; }) as Parameters<typeof workOrderRunTelling>[0], (answered) => told.push(answered));
      await expect(silent(CONSOLE_COMMAND_NAMES.workOrderPending, {})).rejects.toBe(nothing);
      expect(told, String(nothing)).toEqual([false]);
    }
  });

  it("lists the team runtimes of a shared console, and nothing else there", () => {
    const runtimes = [{ key: "repo-a", label: "Repo A" }, { key: " repo-b ", label: "  " }, { key: "", label: "No key" }, { key: "repo-a", label: "Again" }, { label: "Keyless" }];
    expect(workOrderTeams({ runtimes, addressing: true, doors: DOORS, notLoaded, listedMobs, launchMobId: "ops", mobName })).toEqual([
      { key: "runtime:repo-a", label: "Repo A", mobId: null, runtimeKey: "repo-a", standing: "loaded" },
      { key: "runtime:repo-b", label: "Another team", mobId: null, runtimeKey: "repo-b", standing: "loaded" },
    ]);
    // A registry that lists no runtime has no team to ask.
    expect(workOrderTeams({ runtimes: [], addressing: true, doors: DOORS, notLoaded, listedMobs, launchMobId: "ops", mobName })).toEqual([]);
    // No registry at all is a console of one launch.
    for (const none of [null, undefined]) expect(workOrderTeams({ runtimes: none, addressing: false, doors: DOORS, notLoaded, listedMobs, launchMobId: "ops", mobName })).toHaveLength(1);
  });

  it("chooses the team of a key, the first team for a key that names none, and none where there is no team", () => {
    const teams = workOrderTeams({ addressing: true, doors: DOORS, notLoaded, listedMobs, launchMobId: "ops", mobName });
    expect(chosenWorkOrderTeam(teams, "mob:support")?.mobId).toBe("support");
    expect(chosenWorkOrderTeam(teams, "")?.mobId).toBeNull();
    // A team that is no longer listed is not asked for: the launch team is.
    for (const gone of ["mob:archive", "support", "runtime:repo-a", null, undefined]) expect(chosenWorkOrderTeam(teams, gone)?.key, String(gone)).toBe("");
    expect(chosenWorkOrderTeam([], "")).toBeNull();
  });

  it("names a team in a request: the hosted team's mob, a shared console's runtime, and nothing for the launch team", () => {
    expect(workOrderTeamParams({ mobId: "support", runtimeKey: null })).toEqual({ mob_id: "support" });
    expect(workOrderTeamParams({ mobId: null, runtimeKey: "repo-a" })).toEqual({ runtime_key: "repo-a" });
    for (const launch of [{ mobId: null, runtimeKey: null }, { mobId: "", runtimeKey: "" }, null, undefined]) expect(workOrderTeamParams(launch), JSON.stringify(launch)).toEqual({});
  });

  it("names the team in every request of its api, last, and adds nothing for the launch team", async () => {
    const calls: Array<{ command: string; params: Record<string, unknown> }> = [];
    const run = async (command: string, params: Record<string, unknown>) => { calls.push({ command, params }); return {}; };
    const DOOR = { readOnly: false, writes: true, operator: true };
    const team = (mobId: string | null, runtimeKey: string | null) => ({ key: "k", label: "L", mobId, runtimeKey, standing: "loaded" as const });
    const hosted = consoleWorkOrdersApi({ door: DOOR, run, team: team("support", null) });
    await hosted.read({ list: "pending", side: "acceptor" });
    await hosted.read({ list: "mine", side: "offerer" }, "cursor-2");
    await hosted.send("decline", { order_id: "order-1", expected_version: 3, operation_key: "key-1", reason: { code: "unspecified" } });
    await hosted.read({ list: "all" }, "cursor-9");
    // Nothing a request carries can name another team.
    await hosted.send("accept", { order_id: "order-1", mob_id: "billing", runtime_key: "repo-z" });
    expect(calls.map((call) => call.params)).toEqual([
      { role: "acceptor", mob_id: "support" },
      { mine: "offerer", cursor: "cursor-2", mob_id: "support" },
      { order_id: "order-1", expected_version: 3, operation_key: "key-1", reason: { code: "unspecified" }, mob_id: "support" },
      { all: true, cursor: "cursor-9", mob_id: "support" },
      { order_id: "order-1", mob_id: "support", runtime_key: "repo-z" },
    ]);
    calls.length = 0;
    const shared = consoleWorkOrdersApi({ door: DOOR, run, team: team(null, "repo-a") });
    await shared.read({ list: "mine", side: "acceptor" });
    await shared.send("withdraw", { order_id: "order-1", runtime_key: "repo-z" });
    expect(calls.map((call) => call.params)).toEqual([{ mine: "acceptor", runtime_key: "repo-a" }, { order_id: "order-1", runtime_key: "repo-a" }]);
    // The launch team of a console of one launch: the params as given, the same object.
    calls.length = 0;
    const params = { order_id: "order-1", expected_version: 3, operation_key: "key-1" };
    for (const launch of [team(null, null), null, undefined]) await consoleWorkOrdersApi({ door: DOOR, run, team: launch }).send("accept", params);
    for (const call of calls) expect(call.params).toBe(params);
  });

  it("hands on the work items the app holds only where they are the team's", () => {
    const items = [{ id: "item-1" }];
    // The app reads the launch door's work graph: the launch team's items.
    expect(workOrderTeamItems({ mobId: null, runtimeKey: null }, { items, runtimeKey: "" })).toBe(items);
    // A hosted team's items are not read here: none is titled or offered as held.
    expect(workOrderTeamItems({ mobId: "support", runtimeKey: null }, { items, runtimeKey: "" })).toBeUndefined();
    // A shared console: only the items of the runtime that was read.
    expect(workOrderTeamItems({ mobId: null, runtimeKey: "repo-a" }, { items, runtimeKey: "repo-a" })).toBe(items);
    expect(workOrderTeamItems({ mobId: null, runtimeKey: "repo-b" }, { items, runtimeKey: "repo-a" })).toBeUndefined();
    for (const none of [null, undefined]) expect(workOrderTeamItems(none, { items, runtimeKey: "" })).toBeUndefined();
  });
});

describe("the values the panel is handed", () => {
  it("finds a title for an owner's id where the roster has one, and none otherwise", () => {
    const directory = createAgentDirectory([{ id: "scout", label: "Scout, the reviewer", aliases: ["member-1"] }, { id: "blank", label: "  " }]);
    expect(workOrderOwnerTitle("scout", directory)).toBe("Scout, the reviewer");
    expect(workOrderOwnerTitle("member-1", directory)).toBe("Scout, the reviewer");
    // A lowered owner key names its member by its last segment.
    expect(workOrderOwnerTitle("mob/team/agent/scout", directory)).toBe("Scout, the reviewer");
    // A person, an agent the roster does not know, an empty title, no directory: no title (the panel says a neutral word, never the id).
    for (const id of ["ana@example.com", "mob/team/agent/ghost", "blank"]) expect(workOrderOwnerTitle(id, directory), id).toBeUndefined();
    expect(workOrderOwnerTitle("scout", undefined)).toBeUndefined();
    // A directory that holds an entry with an empty title gives no title either.
    const blank = { lookup: (key: string) => (key === "blank" ? { id: "blank", label: "   " } : undefined) } as unknown as Parameters<typeof workOrderOwnerTitle>[1];
    expect(workOrderOwnerTitle("blank", blank)).toBeUndefined();
  });

  it("reads item titles from the work items the app holds", () => {
    const mine = { owner: { key: { kind: "principal", id: "ana@example.com" } } };
    const items = [
      { id: "item-1", title: "Ship the fix", revision: 4, claim: mine },
      { id: "item-2", title: "  ", revision: 2, claim: mine },
      { id: "item-3", title: "Someone else's", revision: 7, claim: { owner: { key: { kind: "principal", id: "bo@example.com" } } } },
      { id: "item-4", title: "No revision", claim: mine },
      { id: "item-5", title: "An agent's", revision: 1, claim: { owner: { key: { kind: "agent", id: "ana@example.com" } } } },
      { id: "item-6", title: "Unclaimed", revision: 1 },
      { title: "No id", revision: 1, claim: mine },
      { id: "item-7", title: "Odd revision", revision: 1.5, claim: mine },
    ];
    const titleOf = workOrderItemTitles(items);
    expect(titleOf("item-1")).toBe("Ship the fix");
    expect(titleOf("item-2")).toBeUndefined();
    expect(titleOf("item-0")).toBeUndefined();
    expect(workOrderItemTitles(undefined)("item-1")).toBeUndefined();
  });
});
