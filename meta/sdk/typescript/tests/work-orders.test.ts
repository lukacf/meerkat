/**
 * Work orders from host code: the twelve doors under `meta/workgraph/`.
 *
 * `MobHandle` has one call per door: the six writes on an order
 * (`workgraphOrdersOffer`, `workgraphOrdersWithdraw`,
 * `workgraphOrdersAccept`, `workgraphOrdersDecline`, `workgraphOrdersClose`,
 * `workgraphOrdersSever`), the four reads (`workgraphOrdersGet`,
 * `workgraphOrdersList`, `workgraphOrdersPending`, `workgraphOrdersPairs`),
 * and `workgraphExchangesGet` and `workgraphExchangesApply`. These tests hold,
 * over a scripted transport and no gateway:
 *
 * - what each call sends, as JSON;
 * - how each answer is read;
 * - that an order refusal (`-32061`) and an exchange error (`-32060`) are
 *   typed by their code and `data.kind` alone, never by the message;
 * - that a value of a Core-owned vocabulary this SDK does not list (a
 *   refusal kind, a standing, a state, an outcome) is kept as it was sent:
 *   no throw and no known value in its place;
 * - that every write takes the caller's `operationKey` and the SDK makes
 *   none.
 *
 * The calls against a gateway's own doors are in
 * `work-orders-real-gateway.test.ts`.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";

import * as sdk from "../src/index.js";
import {
  ContractMismatchError,
  RpcError,
  WorkGraphConflictError,
  WorkOrderExchangeApplyRefusedError,
  WorkOrderExchangeError,
  WorkOrderExchangeOutcomeNotKnownError,
  WorkOrderRefusedError,
} from "../src/errors.js";
import { MetaRuntime, MobHandle } from "../src/runtime.js";
import {
  parseWorkOrderExchange,
  parseWorkOrderOutcome,
  parseWorkOrderPage,
  parseWorkOrderRead,
  workOrderAssign,
  workOrderMember,
  workOrderOfferToDict,
  workOrderReason,
  workOrderTransfer,
  type WorkOrderOffer,
} from "../src/work-orders.js";
import { parseCapabilitiesResult } from "../src/types.js";
import { runtimeConfig } from "./runtime-config.js";

const OFFER = "meta/workgraph/orders/offer";
const WITHDRAW = "meta/workgraph/orders/withdraw";
const ACCEPT = "meta/workgraph/orders/accept";
const DECLINE = "meta/workgraph/orders/decline";
const CLOSE = "meta/workgraph/orders/close";
const SEVER = "meta/workgraph/orders/sever";
const GET = "meta/workgraph/orders/get";
const LIST = "meta/workgraph/orders/list";
const PENDING = "meta/workgraph/orders/pending";
const PAIRS = "meta/workgraph/orders/pairs";
const EXCHANGES_GET = "meta/workgraph/exchanges/get";
const EXCHANGES_APPLY = "meta/workgraph/exchanges/apply";

// The twelve doors, as the gateway names them.
const DOORS = [
  OFFER,
  WITHDRAW,
  ACCEPT,
  DECLINE,
  CLOSE,
  SEVER,
  GET,
  LIST,
  PENDING,
  PAIRS,
  EXCHANGES_GET,
  EXCHANGES_APPLY,
];

const ORDER_ID = "order_0193a1b2-0000-7000-8000-000000000001";
const ITEM_ID = "wi_7a1c";
const HOST = { kind: "local", key: { kind: "principal", id: "host" } };
const INTAKE = {
  kind: "local",
  key: { kind: "mob_agent", id: "mob-a/intake" },
  seat: { mob_incarnation: "inc-1", member_generation: 2 },
};

type Wire = Record<string, unknown>;
type Sent = { method: string; params: Wire };
type Answer = { result: unknown } | { error: unknown };

/** An offered transfer as `orders/get` answers it (Core's read). */
function order(changes: Wire = {}): Wire {
  return {
    id: ORDER_ID,
    realm_id: "realm-1",
    namespace: "default",
    protocol: 1,
    version: 1,
    kind: "transfer",
    offerer: HOST,
    acceptor: INTAKE,
    subject: { item: { item_id: ITEM_ID, item_revision: 4 } },
    terms: { note: "yours if you take it" },
    state: "offered",
    decisions: [
      {
        step: "offer",
        input: "offer",
        actor: { party: HOST, source: "host_principal" },
        authority: { kind: "namespace_grant", realm_id: "realm-1", namespace: "default" },
        identity: { key: "offer-1", request_digest: "v1:sha256:00" },
        order_version: 1,
        at: "2026-11-29T10:00:00Z",
      },
    ],
    created_at: "2026-11-29T10:00:00Z",
    updated_at: "2026-11-29T10:00:00Z",
    standing: "current",
    ...changes,
  };
}

// The host's sever as Core writes it into a record: made by no party.
const SEVER_DECISION: Wire = {
  step: "decision",
  input: "sever",
  authority: { kind: "host_fence", reference: "desk-to-ghost/3" },
  order_version: 2,
  at: "2026-11-29T10:05:00Z",
};
// The other side of a declared pair, as the party of a decision it made.
const COUNTERPART: Wire = {
  party: { kind: "counterpart", exchange: "desk-to-ghost", generation: 3, party_ref: "ghost" },
  source: "counterpart",
};

/** An order that ended at its second version: its offer, then `last`. */
function ended(state: string, last: Wire): Wire {
  return order({
    state,
    version: 2,
    decisions: [(order().decisions as Wire[])[0], last],
    updated_at: "2026-11-29T10:05:00Z",
    terminal_at: "2026-11-29T10:05:00Z",
  });
}

function declined(reason: Wire): Wire {
  return ended("declined", {
    step: "decision",
    input: "decline",
    actor: COUNTERPART,
    authority: { kind: "host_fence", reference: "desk-to-ghost/3" },
    order_version: 2,
    reason,
    at: "2026-11-29T10:05:00Z",
  });
}

function receipt(changes: Wire = {}): Wire {
  return {
    order_id: ORDER_ID,
    step: "offer",
    input: "offer",
    identity: { key: "offer-1", request_digest: "v1:sha256:00" },
    order_version: 1,
    state: "offered",
    at: "2026-11-29T10:00:00Z",
    ...changes,
  };
}

const INTAKE_ROW = {
  mob: "mob-a",
  member: "intake",
  pairs: ["desk-to-intake"],
  standing: "pinned",
  seat: { mob_incarnation: "inc-1", member_generation: 2 },
  reason: null,
};
const RECORDS_ROW = {
  mob: "mob-a",
  member: "records",
  pairs: ["desk-to-records"],
  standing: "not_pinned",
  seat: null,
  reason: "no_live_seat",
};
const IN_FORCE_PAIR = {
  id: "desk-to-intake",
  generation: 1,
  state: { kind: "in_force" },
  pending: false,
  label: null,
  offerer_mob: "mob-a",
  offerers: { kind: "every_member" },
  acceptor_mob: "mob-a",
  acceptor_member: "intake",
  route: { kind: "same_host" },
  disclose: ["title"],
};
// A withdrawn row stays among the rows with its state and revision. The
// member only it names (`ghost`) is in no list: `members` lists a member
// only by a row in force.
const WITHDRAWN_PAIR = {
  id: "desk-to-ghost",
  generation: 1,
  state: { kind: "withdrawn", revision: 2 },
  pending: false,
  label: "retired",
  offerer_mob: "mob-a",
  offerers: { kind: "members", members: ["desk"] },
  acceptor_mob: "mob-a",
  acceptor_member: "ghost",
  route: { kind: "same_host" },
  disclose: [],
};
const NAMED_PAIR = {
  id: "desk-to-records",
  generation: 1,
  state: { kind: "in_force" },
  pending: false,
  label: null,
  offerer_mob: "mob-a",
  offerers: { kind: "members", members: ["desk"] },
  acceptor_mob: "mob-a",
  acceptor_member: "records",
  route: { kind: "same_host" },
  disclose: [],
};

// The members that may offer under a row in force, as the exchange doors
// answer them beside `members`: the same row shape. `desk` is named by the
// row `desk-to-records`, and an apply marked it, so the row that admits
// every member of its mob is among its rows too. `clerk` is named by no row:
// it is listed because an apply marked it under the row that admits every
// member, and it was seated again since. The withdrawn row `desk-to-ghost`
// names `desk` too and is in neither's `pairs`.
const OFFERERS = [
  {
    mob: "mob-a",
    member: "clerk",
    pairs: ["desk-to-intake"],
    standing: "not_pinned",
    seat: null,
    reason: "no_apply_in_this_load",
  },
  {
    mob: "mob-a",
    member: "desk",
    pairs: ["desk-to-records", "desk-to-intake"],
    standing: "pinned",
    seat: { mob_incarnation: "inc-1", member_generation: 4 },
    reason: null,
  },
];

/**
 * The applied declaration as the exchange doors answer it: three rows, two
 * in force and one withdrawn.
 */
function exchange(changes: Wire = {}): Wire {
  return {
    revision: 2,
    pairs: [IN_FORCE_PAIR, WITHDRAWN_PAIR, NAMED_PAIR],
    unreadable: null,
    kept: true,
    launch: "absent",
    members: [INTAKE_ROW, RECORDS_ROW],
    ...changes,
  };
}

/**
 * A handle over a transport that records every request into `sent` and
 * answers by method; a method without an answer of its own answers an empty
 * result.
 */
function handleOver(answers: Readonly<Record<string, Answer>> = {}): {
  handle: MobHandle;
  sent: Sent[];
} {
  const sent: Sent[] = [];
  const rt = new MetaRuntime(runtimeConfig());
  const internals = rt as unknown as Record<string, unknown>;
  internals._running = true;
  internals._transport = {
    sendAsync: async (request: Record<string, unknown>) => {
      await Promise.resolve();
      // As the wire carries it: a member that is undefined is not sent.
      const wire = JSON.parse(JSON.stringify(request)) as Record<string, unknown>;
      sent.push({ method: String(wire.method), params: (wire.params ?? {}) as Wire });
      const own = answers[String(request.method)] ?? { result: {} };
      return { jsonrpc: "2.0", id: request.id, ...own };
    },
  };
  return { handle: rt.mobHandle(), sent };
}

/** The error a call of `method` rejects with when the gateway answers `error`. */
async function errorOf(
  code: number,
  data: unknown,
  message = "refused",
  method: string = OFFER,
): Promise<unknown> {
  const error: Wire = { code, message };
  if (data !== undefined) error.data = data;
  const { handle } = handleOver({ [method]: { error } });
  const call: Record<string, () => Promise<unknown>> = {
    [OFFER]: () => handle.workgraphOrdersOffer("offer-1", workOrderTransfer("intake", ITEM_ID, 4)),
    [WITHDRAW]: () => handle.workgraphOrdersWithdraw("withdraw-1", ORDER_ID, 1),
    [GET]: () => handle.workgraphOrdersGet(ORDER_ID),
    [EXCHANGES_APPLY]: () => handle.workgraphExchangesApply("[work_order_exchange]\nrevision = 1\n"),
  };
  return call[method]().then(
    () => assert.fail("the call resolved"),
    (rejected: unknown) => rejected,
  );
}

type LooseCall = (...args: unknown[]) => Promise<sdk.WorkOrderOutcome>;

/** A call of the handle, taken without its parameter types. */
function loosely(handle: MobHandle, name: string): LooseCall {
  const call = (handle as unknown as Record<string, LooseCall>)[name];
  return (...args: unknown[]) => call.apply(handle, args);
}

function plain(error: unknown): boolean {
  return error instanceof RpcError && Object.getPrototypeOf(error) === RpcError.prototype;
}

// -- The inventory ------------------------------------------------------------

describe("the work order calls of a handle", () => {
  it("has one call per door and the package exports the surface", () => {
    const calls: Record<string, string> = {
      workgraphOrdersOffer: OFFER,
      workgraphOrdersWithdraw: WITHDRAW,
      workgraphOrdersAccept: ACCEPT,
      workgraphOrdersDecline: DECLINE,
      workgraphOrdersClose: CLOSE,
      workgraphOrdersSever: SEVER,
      workgraphOrdersGet: GET,
      workgraphOrdersList: LIST,
      workgraphOrdersPending: PENDING,
      workgraphOrdersPairs: PAIRS,
      workgraphExchangesGet: EXCHANGES_GET,
      workgraphExchangesApply: EXCHANGES_APPLY,
    };
    assert.deepEqual(Object.values(calls).sort(), [...DOORS].sort());
    const members = MobHandle.prototype as unknown as Record<string, unknown>;
    for (const [name, method] of Object.entries(calls)) {
      assert.equal(typeof members[name], "function", name);
      // Each call names its door once, in full.
      assert.equal(String(members[name]).split(`"${method}"`).length - 1, 1, name);
    }
    // The handle's order and exchange calls are these twelve, and no other.
    assert.deepEqual(
      Object.getOwnPropertyNames(MobHandle.prototype)
        .filter((name) => /^workgraph(Orders|Exchanges)/.test(name))
        .sort(),
      Object.keys(calls).sort(),
    );
    for (const name of [
      "WORK_ORDER_REFUSED_CODE",
      "WORK_ORDER_REFUSAL_KINDS",
      "WORK_ORDER_REFUSAL_KIND_TOKENS",
      "isWorkOrderRefusalKind",
      "parseWorkOrderRefusal",
      "WorkOrderRefusedError",
      "WORK_ORDER_EXCHANGE_REFUSED_CODE",
      "WORK_ORDER_EXCHANGE_ERROR_KINDS",
      "WORK_ORDER_EXCHANGE_APPLY_REFUSALS",
      "WorkOrderExchangeError",
      "WorkOrderExchangeApplyRefusedError",
      "WorkOrderExchangeOutcomeNotKnownError",
      "WorkOrderExchangeSeatsNotKnownError",
      "WORK_ORDER_CARRIED",
      "WORK_ORDER_NOT_CARRIED_DIRECTIONS",
      "WORK_ORDER_NOT_CARRIED_CAUSES",
      "WORK_ORDER_PAIR_SIDES",
      "parseWorkOrderFollowedPair",
      "parseWorkOrderFollowedPairs",
      "parseWorkOrderNotCarried",
      "WORK_ORDER_KINDS",
      "WORK_ORDER_STATES",
      "WORK_ORDER_STANDINGS",
      "WORK_ORDER_OUTCOMES",
      "WORK_ORDER_PENDING_ROLES",
      "WORK_ORDER_EXCHANGE_LAUNCHES",
      "WORK_ORDER_EXCHANGE_MEMBER_STANDINGS",
      "WORK_ORDER_EXCHANGE_MEMBER_REASONS",
      "WORK_ORDER_EXCHANGE_APPLY_OUTCOMES",
      "WORK_ORDER_EXCHANGE_PAIR_STATES",
      "workOrderMember",
      "workOrderTransfer",
      "workOrderAssign",
      "workOrderReason",
      "WORK_ORDER_CLOSE_OUTCOMES",
      "WORK_ORDER_REASON_CODES",
      "WORK_ORDER_SEVER_CAUSES",
      "parseWorkOrderRead",
      "parseWorkOrderPage",
      "parseWorkOrderOutcome",
      "parseWorkOrderExchange",
    ]) {
      assert.ok(name in sdk, name);
    }
  });
});

// -- The feature capabilities -------------------------------------------------

describe("the feature capabilities of work orders", () => {
  it("the two names are read from a result or a list", () => {
    assert.equal(sdk.WORK_ORDERS_V1, "work_orders.v1");
    assert.equal(sdk.WORK_ORDERS_LAUNCH_DECLARATION_V1, "work_orders.launch_declaration.v1");
    const serves = sdk.supportsWorkOrders;
    const launch = sdk.supportsWorkOrderLaunchDeclaration;

    const both = ["mob_addressing", "work_orders.v1", "work_orders.launch_declaration.v1"];
    assert.deepEqual([serves(both), launch(both)], [true, true]);
    // Each name says its own thing: neither stands for the other.
    assert.deepEqual(
      [serves(["work_orders.v1"]), launch(["work_orders.v1"])],
      [true, false],
    );
    assert.deepEqual(
      [
        serves(["work_orders.launch_declaration.v1"]),
        launch(["work_orders.launch_declaration.v1"]),
      ],
      [false, true],
    );
    // A name that only looks like one is not one.
    for (const near of [["work_orders"], ["work_orders.v2"], ["workgraph"], []]) {
      assert.deepEqual([serves(near), launch(near)], [false, false]);
    }

    // The version says nothing here: the listed names alone decide.
    const listed = parseCapabilitiesResult({
      contract_version: "0.9.19",
      methods: [],
      feature_capabilities: both,
    });
    assert.deepEqual([serves(listed), launch(listed)], [true, true]);
    const bare = parseCapabilitiesResult({ contract_version: "0.9.19", methods: [] });
    assert.deepEqual([serves(bare), launch(bare)], [false, false]);
  });

  it("the order calls send their request without reading the capability", async () => {
    const { handle, sent } = handleOver({
      [PENDING]: { result: { orders: [], next_cursor: null } },
    });

    await handle.workgraphOrdersPending();

    // The check is the caller's to make: the call itself asks nothing first.
    assert.deepEqual(
      sent.map((request) => request.method),
      [PENDING],
    );
  });
});

// -- orders/offer -------------------------------------------------------------

describe("an offer", () => {
  it("sends Core's request, the member by name and the caller's key", async () => {
    const { handle, sent } = handleOver({
      [OFFER]: { result: { outcome: "committed", receipt: receipt() } },
    });

    const outcome = await handle.workgraphOrdersOffer(
      "offer-1",
      workOrderTransfer("intake", ITEM_ID, 4, { terms: { note: "yours if you take it" } }),
    );

    assert.deepEqual(sent, [
      {
        method: OFFER,
        params: {
          operation_key: "offer-1",
          kind: "transfer",
          acceptor: { kind: "member", member: "intake" },
          subject: { item: { item_id: ITEM_ID, item_revision: 4 } },
          terms: { note: "yours if you take it" },
        },
      },
    ]);
    assert.deepEqual([outcome.outcome, outcome.knownOutcome], ["committed", true]);
    assert.ok(outcome.receipt !== null);
    assert.deepEqual(
      [outcome.receipt.orderId, outcome.receipt.orderVersion, outcome.receipt.state],
      [ORDER_ID, 1, "offered"],
    );
    assert.deepEqual(outcome.receipt.identity, { key: "offer-1", request_digest: "v1:sha256:00" });
    // The answer's order and step are the receipt's where it names none itself.
    assert.deepEqual([outcome.orderId, outcome.step, outcome.inputKey], [ORDER_ID, "offer", null]);
  });

  it("an assign offer and an offer with one of Core's designations are sent as they are", async () => {
    const { handle, sent } = handleOver({
      [OFFER]: { result: { outcome: "committed", receipt: receipt() } },
    });

    await handle.workgraphOrdersOffer(
      "offer-2",
      workOrderAssign(workOrderMember("intake"), "Triage the queue", {
        description: "Everything older than a day",
        parent: { item_id: "wi_parent" },
        supersedes: "order_older",
        namespace: "default",
      }),
    );
    // Core's designation of another owner, and a member this SDK names nowhere.
    await handle.workgraphOrdersOffer("offer-3", {
      kind: "transfer",
      acceptor: { kind: "local", key: { kind: "principal", id: "ops" } },
      subject: { item: { item_id: ITEM_ID, item_revision: 4 } },
      protocol: 1,
      extra: { a_later_member: { kept: true } },
    });

    assert.deepEqual(sent, [
      {
        method: OFFER,
        params: {
          operation_key: "offer-2",
          kind: "assign",
          acceptor: { kind: "member", member: "intake" },
          subject: {
            proposed: { title: "Triage the queue", description: "Everything older than a day" },
          },
          parent: { item_id: "wi_parent" },
          supersedes: "order_older",
          namespace: "default",
        },
      },
      {
        method: OFFER,
        params: {
          operation_key: "offer-3",
          kind: "transfer",
          acceptor: { kind: "local", key: { kind: "principal", id: "ops" } },
          subject: { item: { item_id: ITEM_ID, item_revision: 4 } },
          protocol: 1,
          a_later_member: { kept: true },
        },
      },
    ]);
  });

  for (const member of ["counterpart_order", "realm_id"]) {
    it(`never sends ${member}`, async () => {
      const { handle, sent } = handleOver();
      const transfer = workOrderTransfer("intake", ITEM_ID, 4);
      const camel = member.replace(/_(\w)/g, (_, letter: string) => letter.toUpperCase());
      const offers = [
        { ...transfer, [member]: "x" },
        { ...transfer, [camel]: "x" },
        { ...transfer, extra: { [member]: "x" } },
      ] as unknown as WorkOrderOffer[];

      for (const offer of offers) {
        await assert.rejects(handle.workgraphOrdersOffer("offer-1", offer), TypeError);
      }

      assert.deepEqual(sent, []);
      // No offer the SDK builds carries either member.
      for (const built of [transfer, workOrderAssign("intake", "A title")]) {
        const params = workOrderOfferToDict(built);
        assert.equal("counterpart_order" in params || "realm_id" in params, false);
      }
    });
  }

  it("an offer and a withdrawal take the caller's key and the SDK makes none", async () => {
    const { handle, sent } = handleOver({
      [OFFER]: { result: { outcome: "replayed", receipt: receipt() } },
      [WITHDRAW]: { result: { outcome: "replayed", receipt: receipt({ step: "decision" }) } },
    });
    const offer = workOrderTransfer("intake", ITEM_ID, 4);
    const loose = handle as unknown as Record<string, (...args: unknown[]) => Promise<unknown>>;

    // A key that is missing, no text, or blank is refused before anything is sent.
    for (const notAKey of [undefined, null, 7, { key: "offer-1" }, "", "   "]) {
      await assert.rejects(loose.workgraphOrdersOffer(notAKey, offer), TypeError);
      await assert.rejects(loose.workgraphOrdersWithdraw(notAKey, ORDER_ID, 1), TypeError);
    }
    // The key is the call's own argument, never a member of the offer.
    for (const name of ["operation_key", "operationKey"]) {
      await assert.rejects(
        loose.workgraphOrdersOffer("offer-1", { ...offer, [name]: "x" }),
        TypeError,
      );
      await assert.rejects(
        loose.workgraphOrdersOffer("offer-1", { ...offer, extra: { [name]: "x" } }),
        TypeError,
      );
    }
    assert.equal(sent.length, 0);

    // A retry is the same call again: the same key leaves, and the second
    // answer is the first receipt.
    const first = await handle.workgraphOrdersOffer("offer-1", offer);
    const second = await handle.workgraphOrdersOffer("offer-1", offer);
    await handle.workgraphOrdersWithdraw("withdraw-1", ORDER_ID, 1);
    await handle.workgraphOrdersWithdraw("withdraw-1", ORDER_ID, 1);

    assert.deepEqual(
      sent.map((request) => request.params.operation_key),
      ["offer-1", "offer-1", "withdraw-1", "withdraw-1"],
    );
    assert.deepEqual(sent[0], sent[1]);
    assert.deepEqual(sent[2], sent[3]);
    assert.deepEqual(first, second);
    assert.equal(second.outcome, "replayed");
  });
});

// -- orders/withdraw ----------------------------------------------------------

describe("a withdrawal", () => {
  it("sends the key, the order and the version it read", async () => {
    const { handle, sent } = handleOver({
      [WITHDRAW]: {
        result: {
          outcome: "committed",
          receipt: receipt({
            step: "decision",
            input: "withdraw",
            order_version: 2,
            state: "withdrawn",
          }),
        },
      },
    });

    const outcome = await handle.workgraphOrdersWithdraw("withdraw-1", ORDER_ID, 1);

    assert.deepEqual(sent, [
      {
        method: WITHDRAW,
        params: { operation_key: "withdraw-1", order_id: ORDER_ID, expected_version: 1 },
      },
    ]);
    assert.equal(outcome.outcome, "committed");
    assert.deepEqual(
      [outcome.receipt?.input, outcome.receipt?.orderVersion, outcome.receipt?.state],
      ["withdraw", 2, "withdrawn"],
    );

    const loose = handle as unknown as Record<string, (...args: unknown[]) => Promise<unknown>>;
    for (const notAVersion of [undefined, null, "1", 1.5, -1, true]) {
      await assert.rejects(
        loose.workgraphOrdersWithdraw("withdraw-2", ORDER_ID, notAVersion),
        TypeError,
      );
    }
    await assert.rejects(loose.workgraphOrdersWithdraw("withdraw-2", 7, 1), TypeError);
    assert.equal(sent.length, 1);
  });

  it("a conflict is an outcome with what owns the key and no receipt", () => {
    const outcome = parseWorkOrderOutcome({
      outcome: "conflict",
      input_key: "offer-1",
      order_id: ORDER_ID,
      step: "offer",
    });

    assert.deepEqual([outcome.outcome, outcome.knownOutcome], ["conflict", true]);
    assert.equal(outcome.receipt, null);
    assert.deepEqual([outcome.inputKey, outcome.orderId, outcome.step], ["offer-1", ORDER_ID, "offer"]);
  });

  it("an outcome this SDK does not list is kept as it was sent", () => {
    const outcome = parseWorkOrderOutcome({
      outcome: "held",
      receipt: receipt({ state: "parked" }),
      until: "a decision",
    });

    // Not a throw, and not one of the three this SDK knows.
    assert.deepEqual([outcome.outcome, outcome.knownOutcome], ["held", false]);
    assert.equal(outcome.receipt?.state, "parked");
    assert.deepEqual(outcome.extra, { until: "a decision" });
    assert.deepEqual([...sdk.WORK_ORDER_OUTCOMES], ["committed", "replayed", "conflict"]);
  });

  for (const answer of [null, undefined, [], "committed", {}, { outcome: 3 }]) {
    it(`an answer that names no outcome is not read as one: ${JSON.stringify(answer)}`, () => {
      assert.throws(() => parseWorkOrderOutcome(answer), ContractMismatchError);
    });
  }
});

// -- orders/accept, decline, close and sever ----------------------------------

type InputCall = (
  handle: MobHandle,
  key: unknown,
  orderId: unknown,
  version: unknown,
  options?: Wire,
) => Promise<sdk.WorkOrderOutcome>;

// Each input on an existing order, with a call of it that states as little
// as it may, and what that call puts on the wire beside the key, the order
// and the version.
const INPUTS: Readonly<Record<string, { call: InputCall; members: Wire }>> = {
  [WITHDRAW]: {
    call: (handle, key, orderId, version, options) =>
      loosely(handle, "workgraphOrdersWithdraw")(key, orderId, version, options),
    members: {},
  },
  [ACCEPT]: {
    call: (handle, key, orderId, version, options) =>
      loosely(handle, "workgraphOrdersAccept")(key, orderId, version, options),
    members: {},
  },
  [DECLINE]: {
    call: (handle, key, orderId, version, options) =>
      loosely(handle, "workgraphOrdersDecline")(
        key,
        orderId,
        version,
        "not the host's to do",
        options,
      ),
    members: { reason: { note: "not the host's to do" } },
  },
  [CLOSE]: {
    call: (handle, key, orderId, version, options) =>
      loosely(handle, "workgraphOrdersClose")(key, orderId, version, "cancelled", options),
    members: { outcome: "cancelled" },
  },
  [SEVER]: {
    call: (handle, key, orderId, version, options) =>
      loosely(handle, "workgraphOrdersSever")(key, orderId, version, options),
    members: {},
  },
};

describe("an input on an order that exists", () => {
  for (const [method, input] of Object.entries(INPUTS)) {
    it(`${method} sends the key, the order, the version and its own members`, async () => {
      const { handle, sent } = handleOver({
        [method]: { result: { outcome: "committed", receipt: receipt({ step: "decision" }) } },
      });

      const outcome = await input.call(handle, "input-1", ORDER_ID, 3);

      assert.deepEqual(sent, [
        {
          method,
          params: {
            operation_key: "input-1",
            order_id: ORDER_ID,
            expected_version: 3,
            ...input.members,
          },
        },
      ]);
      // The method names the input: no request names a kind.
      assert.equal("kind" in sent[0].params, false);
      assert.equal(outcome.outcome, "committed");
    });

    for (const member of [
      "kind",
      "realm_id",
      "realmId",
      "operation_key",
      "order_id",
      "expected_version",
    ]) {
      it(`${method} never sends ${member} beside its arguments`, async () => {
        const { handle, sent } = handleOver();

        await assert.rejects(
          input.call(handle, "input-1", ORDER_ID, 1, { extra: { [member]: "accept" } }),
          TypeError,
        );
        await assert.rejects(
          input.call(handle, "input-1", ORDER_ID, 1, { [member]: "accept" }),
          TypeError,
        );

        assert.deepEqual(sent, []);
      });
    }

    it(`${method} takes the caller's key, a text order and a whole version`, async () => {
      const { handle, sent } = handleOver({
        [method]: { result: { outcome: "replayed", receipt: receipt({ step: "decision" }) } },
      });

      for (const notAKey of [undefined, null, 7, { key: "input-1" }, "", "   "]) {
        await assert.rejects(input.call(handle, notAKey, ORDER_ID, 1), TypeError);
      }
      await assert.rejects(input.call(handle, "input-1", 7, 1), TypeError);
      for (const notAVersion of [undefined, null, "1", 1.5, -1, true]) {
        await assert.rejects(input.call(handle, "input-1", ORDER_ID, notAVersion), TypeError);
      }
      assert.equal(sent.length, 0);

      // A retry is the same call again: the same key leaves, and the second
      // answer is the first receipt. A further member of Core's input is
      // sent under its own name.
      const first = await input.call(handle, "input-1", ORDER_ID, 1);
      const second = await input.call(handle, "input-1", ORDER_ID, 1);
      await input.call(handle, "input-2", ORDER_ID, 1, { extra: { a_later_member: true } });

      assert.deepEqual(sent[0], sent[1]);
      assert.equal(sent[0].params.operation_key, "input-1");
      assert.deepEqual(first, second);
      assert.equal(second.outcome, "replayed");
      assert.equal(sent[2].params.a_later_member, true);
    });
  }

  it("an accept has no members of its own and reads the receipt", async () => {
    const { handle, sent } = handleOver({
      [ACCEPT]: {
        result: {
          outcome: "committed",
          receipt: receipt({
            step: "decision",
            input: "accept",
            order_version: 2,
            state: "accepted",
            item: { item_id: ITEM_ID, revision_before: 4, revision_after: 5 },
          }),
        },
      },
    });

    const outcome = await handle.workgraphOrdersAccept("host-accepts", ORDER_ID, 1);

    assert.deepEqual(sent, [
      {
        method: ACCEPT,
        params: { operation_key: "host-accepts", order_id: ORDER_ID, expected_version: 1 },
      },
    ]);
    assert.deepEqual(
      [outcome.receipt?.input, outcome.receipt?.state, outcome.receipt?.orderVersion],
      ["accept", "accepted", 2],
    );
    assert.deepEqual(outcome.receipt?.item, {
      item_id: ITEM_ID,
      revision_before: 4,
      revision_after: 5,
    });
  });

  it("a decline needs a reason: a note, or Core's object", async () => {
    const { handle, sent } = handleOver({
      [DECLINE]: {
        result: { outcome: "committed", receipt: receipt({ state: "declined" }) },
      },
    });

    await handle.workgraphOrdersDecline("d-1", ORDER_ID, 1, "not the host's to do");
    await handle.workgraphOrdersDecline(
      "d-2",
      ORDER_ID,
      1,
      workOrderReason("another protocol", { code: "protocol_unsupported" }),
    );
    // A reason that states nothing is still the decline's reason.
    await handle.workgraphOrdersDecline("d-3", ORDER_ID, 1, {});
    // A code this SDK does not list is the gateway's to judge.
    await handle.workgraphOrdersDecline("d-4", ORDER_ID, 1, { code: "too_busy" });

    assert.deepEqual(
      sent.map((request) => request.params.reason),
      [
        { note: "not the host's to do" },
        { code: "protocol_unsupported", note: "another protocol" },
        {},
        { code: "too_busy" },
      ],
    );
    assert.deepEqual(
      [...sdk.WORK_ORDER_REASON_CODES],
      ["unspecified", "protocol_unsupported", "offer_expired"],
    );

    // A decline without its reason sends nothing.
    const decline = loosely(handle, "workgraphOrdersDecline");
    for (const notAReason of [undefined, null, 7, ["busy"], ""]) {
      await assert.rejects(decline("d-5", ORDER_ID, 1, notAReason), TypeError);
    }
    assert.equal(sent.length, 4);
  });

  it("a close sends its outcome, and evidence by id or as Core's object", async () => {
    const { handle, sent } = handleOver({
      [CLOSE]: { result: { outcome: "committed", receipt: receipt({ state: "closed" }) } },
    });
    const digest = { kind: "counterpart_digest", evidence_kind: "report", digest: "sha256:00" };

    await handle.workgraphOrdersClose("c-1", ORDER_ID, 2, "completed", {
      evidence: ["ev-1", digest],
    });
    await handle.workgraphOrdersClose("c-2", ORDER_ID, 2, "failed", {
      reason: "the upstream API is gone",
    });
    await handle.workgraphOrdersClose("c-3", ORDER_ID, 2, "cancelled");
    // An outcome this SDK does not list is the gateway's to judge.
    await handle.workgraphOrdersClose("c-4", ORDER_ID, 2, "postponed");

    assert.deepEqual(sent, [
      {
        method: CLOSE,
        params: {
          operation_key: "c-1",
          order_id: ORDER_ID,
          expected_version: 2,
          outcome: "completed",
          // An id names evidence on the subject item.
          evidence: [{ kind: "item", evidence_id: "ev-1" }, digest],
        },
      },
      {
        method: CLOSE,
        params: {
          operation_key: "c-2",
          order_id: ORDER_ID,
          expected_version: 2,
          outcome: "failed",
          reason: { note: "the upstream API is gone" },
        },
      },
      // No evidence and no reason: neither member is sent.
      {
        method: CLOSE,
        params: {
          operation_key: "c-3",
          order_id: ORDER_ID,
          expected_version: 2,
          outcome: "cancelled",
        },
      },
      {
        method: CLOSE,
        params: {
          operation_key: "c-4",
          order_id: ORDER_ID,
          expected_version: 2,
          outcome: "postponed",
        },
      },
    ]);
    assert.deepEqual(
      [...sdk.WORK_ORDER_CLOSE_OUTCOMES],
      ["completed", "failed", "cancelled", "handed_over"],
    );

    // A close without its outcome sends nothing; evidence is a list.
    const close = loosely(handle, "workgraphOrdersClose");
    for (const notAnOutcome of [undefined, null, 7]) {
      await assert.rejects(close("c-5", ORDER_ID, 2, notAnOutcome), TypeError);
    }
    for (const notAList of ["ev-1", { kind: "item", evidence_id: "ev-1" }, [7]]) {
      await assert.rejects(
        close("c-5", ORDER_ID, 2, "completed", { evidence: notAList }),
        TypeError,
      );
    }
    assert.equal(sent.length, 4);
  });

  it("a sever and a withdrawal send a reason only when it is given", async () => {
    const { handle, sent } = handleOver({
      // What the commit records follows from what it finds: a sever can end
      // the order as a lapse.
      [SEVER]: {
        result: {
          outcome: "committed",
          receipt: receipt({ step: "closure", input: "lapse", state: "lapsed" }),
        },
      },
      [WITHDRAW]: {
        result: { outcome: "committed", receipt: receipt({ state: "withdrawn" }) },
      },
    });

    const ended = await handle.workgraphOrdersSever("s-1", ORDER_ID, 2);
    await handle.workgraphOrdersSever("s-2", ORDER_ID, 2, { reason: "the clerk was retired" });
    await handle.workgraphOrdersWithdraw("w-1", ORDER_ID, 1, {
      reason: workOrderReason("no longer needed"),
    });

    assert.deepEqual(sent, [
      { method: SEVER, params: { operation_key: "s-1", order_id: ORDER_ID, expected_version: 2 } },
      {
        method: SEVER,
        params: {
          operation_key: "s-2",
          order_id: ORDER_ID,
          expected_version: 2,
          reason: { note: "the clerk was retired" },
        },
      },
      {
        method: WITHDRAW,
        params: {
          operation_key: "w-1",
          order_id: ORDER_ID,
          expected_version: 1,
          reason: { note: "no longer needed" },
        },
      },
    ]);
    // The receipt says what was recorded, whatever the call was named.
    assert.deepEqual([ended.receipt?.input, ended.receipt?.state], ["lapse", "lapsed"]);
  });

  for (const [method, kind, fields] of [
    [WITHDRAW, "not_offerer", {}],
    [ACCEPT, "not_intended_acceptor", {}],
    [ACCEPT, "offer_expired", { order_id: ORDER_ID, expired_at: "2026-11-29T10:00:00Z" }],
    [DECLINE, "stale_order_version", { order_id: ORDER_ID, expected: 1, current: 2 }],
    [CLOSE, "evidence_required", {}],
    [CLOSE, "evidence_unknown", { evidence_id: "ev-9" }],
    // A sever while the holder sits in the seat the order pinned.
    [
      SEVER,
      "order_state_mismatch",
      { order_id: ORDER_ID, state: "accepted", version: 2, holder: INTAKE },
    ],
    // A caller that is neither the offerer nor an operator of the host.
    [SEVER, "order_not_found", { order_id: ORDER_ID }],
    // A kind this SDK does not list, on a door this SDK knows.
    [SEVER, "holder_seat_not_known_ended", { order_id: ORDER_ID }],
  ] as const) {
    it(`a refused ${method} rejects with the refusal ${kind} and its fields`, async () => {
      const { handle, sent } = handleOver({
        [method]: {
          error: { code: -32061, message: "the door's sentence", data: { kind, ...fields } },
        },
      });

      const error = await INPUTS[method].call(handle, "input-1", ORDER_ID, 1).then(
        () => assert.fail("the call resolved"),
        (rejected: unknown) => rejected,
      );

      assert.ok(error instanceof WorkOrderRefusedError);
      assert.deepEqual([error.kind, error.details, error.method], [kind, fields, method]);
      assert.equal(error.knownKind, sdk.WORK_ORDER_REFUSAL_KINDS.has(kind));
      assert.deepEqual(
        sent.map((request) => request.method),
        [method],
      );
    });
  }

  it("a reason is a note, a code or both, and states only what it is given", () => {
    assert.deepEqual(workOrderReason(), {});
    assert.deepEqual(workOrderReason("why"), { note: "why" });
    assert.deepEqual(workOrderReason(undefined, { code: "protocol_unsupported" }), {
      code: "protocol_unsupported",
    });
    assert.deepEqual(workOrderReason("why", { code: "unspecified" }), {
      code: "unspecified",
      note: "why",
    });
    const loose = workOrderReason as unknown as (...args: unknown[]) => unknown;
    assert.throws(() => loose(""), TypeError);
    assert.throws(() => loose(7), TypeError);
    assert.throws(() => loose("why", { code: 7 }), TypeError);
  });
});

// -- orders/get ---------------------------------------------------------------

describe("a read of one order", () => {
  it("names the order and reads Core's read", async () => {
    const { handle, sent } = handleOver({ [GET]: { result: order() } });

    const read = await handle.workgraphOrdersGet(ORDER_ID);

    assert.deepEqual(sent, [{ method: GET, params: { order_id: ORDER_ID } }]);
    assert.deepEqual([read.id, read.version, read.protocol], [ORDER_ID, 1, 1]);
    assert.deepEqual([read.kind, read.state, read.standing], ["transfer", "offered", "current"]);
    assert.deepEqual([read.knownKind, read.knownState, read.knownStanding], [true, true, true]);
    assert.deepEqual([read.realmId, read.namespace], ["realm-1", "default"]);
    // The parties, the subject, the terms and the decisions are the gateway's.
    assert.deepEqual(read.offerer, HOST);
    assert.deepEqual(read.acceptor, INTAKE);
    assert.deepEqual(read.subject, { item: { item_id: ITEM_ID, item_revision: 4 } });
    assert.deepEqual(read.terms, { note: "yours if you take it" });
    assert.equal(read.decisions.length, 1);
    assert.deepEqual(read.decisions[0].identity, {
      key: "offer-1",
      request_digest: "v1:sha256:00",
    });
    assert.deepEqual(
      [read.parent, read.closure, read.counterpartOrder, read.terminalAt],
      [null, null, null, null],
    );
    assert.deepEqual(read.extra, {});

    const loose = handle as unknown as Record<string, (...args: unknown[]) => Promise<unknown>>;
    await assert.rejects(loose.workgraphOrdersGet(7), TypeError);
    assert.equal(sent.length, 1);
  });

  for (const standing of [
    "offer_expired_unobserved",
    "holder_lapsed_unobserved",
    "item_ended_unobserved",
    "not_classified",
  ]) {
    it(`the standing ${standing} is read as known`, () => {
      const read = parseWorkOrderRead(order({ standing }));

      assert.deepEqual([read.standing, read.knownStanding], [standing, true]);
    });
  }

  it("an order the lifecycle cannot classify reads its own standing", () => {
    // The stored record is no state of the lifecycle: the read says so in
    // `standing` and hands the state and the version on as stored.
    const read = parseWorkOrderRead(
      order({ standing: "not_classified", state: "accepted", version: 3 }),
    );

    assert.deepEqual([read.standing, read.knownStanding], ["not_classified", true]);
    assert.deepEqual([read.state, read.version], ["accepted", 3]);
    // The listed standings, whole: a value added or dropped changes this row.
    assert.deepEqual(
      [...sdk.WORK_ORDER_STANDINGS],
      [
        "current",
        "offer_expired_unobserved",
        "holder_lapsed_unobserved",
        "item_ended_unobserved",
        "not_classified",
      ],
    );
  });

  it("a standing, a state and a kind this SDK does not list are kept as sent", () => {
    const read = parseWorkOrderRead(
      order({
        standing: "seat_ended_unobserved",
        state: "suspended",
        kind: "lend",
        a_later_member: [1, 2],
      }),
    );

    // Each is the gateway's text: no throw, and none of the known values.
    assert.deepEqual([read.standing, read.knownStanding], ["seat_ended_unobserved", false]);
    assert.deepEqual([read.state, read.knownState], ["suspended", false]);
    assert.deepEqual([read.kind, read.knownKind], ["lend", false]);
    assert.equal((sdk.WORK_ORDER_STANDINGS as readonly string[]).includes(read.standing), false);
    // A member this SDK names nowhere is kept under the wire's name.
    assert.deepEqual(read.extra, { a_later_member: [1, 2] });
  });

  for (const answer of [null, undefined, [], "order_1", {}, { id: 7 }]) {
    it(`an order without its id is not read as an order: ${JSON.stringify(answer)}`, () => {
      assert.throws(() => parseWorkOrderRead(answer), ContractMismatchError);
    });
  }
});

// -- an order ended without a decision of either party --------------------------

describe("an order ended without a decision of either party", () => {
  for (const cause of ["exchange_withdrawn", "party_seat_ended", "exchange_protocol_closed"]) {
    it(`a severed order says the cause ${cause} on its last decision`, () => {
      const read = parseWorkOrderRead(ended("severed", { ...SEVER_DECISION, sever_cause: cause }));

      assert.deepEqual([read.state, read.knownState, read.version], ["severed", true, 2]);
      assert.equal(read.terminalAt, "2026-11-29T10:05:00Z");
      // The sever is the last decision, as the gateway sent it; no party made it.
      const last = read.decisions[read.decisions.length - 1];
      assert.deepEqual(last, { ...SEVER_DECISION, sever_cause: cause });
      assert.equal("actor" in last, false);
      assert.equal(
        (sdk.WORK_ORDER_SEVER_CAUSES as readonly string[]).includes(String(last.sever_cause)),
        true,
      );
      // The offer before it is kept too, in the order made.
      assert.deepEqual(
        read.decisions.map((decision) => decision.input),
        ["offer", "sever"],
      );
    });
  }

  it("the sever causes this SDK lists are Core's", () => {
    assert.deepEqual(
      [...sdk.WORK_ORDER_SEVER_CAUSES],
      ["exchange_withdrawn", "party_seat_ended", "exchange_protocol_closed"],
    );
  });

  it("a sever cause this SDK does not list is kept as sent", () => {
    const read = parseWorkOrderRead(
      ended("severed", { ...SEVER_DECISION, sever_cause: "host_retired", a_later_member: 1 }),
    );

    // The gateway's text: no throw, and none of the listed causes.
    const last = read.decisions[read.decisions.length - 1];
    assert.equal(last.sever_cause, "host_retired");
    assert.equal((sdk.WORK_ORDER_SEVER_CAUSES as readonly string[]).includes("host_retired"), false);
    assert.equal(last.a_later_member, 1);
  });

  it("an offer whose time ran out on the other side reads declined with its code", () => {
    const reason = {
      code: "offer_expired",
      note: "the offer's time ran out before the other side accepted",
    };

    const read = parseWorkOrderRead(declined(reason));

    assert.deepEqual([read.state, read.knownState], ["declined", true]);
    const last = read.decisions[read.decisions.length - 1];
    assert.deepEqual([last.input, last.actor], ["decline", COUNTERPART]);
    // The code says why; the note is text for a person.
    assert.deepEqual(last.reason, reason);
    assert.equal(
      (sdk.WORK_ORDER_REASON_CODES as readonly string[]).includes(reason.code),
      true,
    );
    assert.equal("sever_cause" in last, false);
    // The code is one a caller's own reason may state as well.
    assert.deepEqual(workOrderReason(undefined, { code: "offer_expired" }), {
      code: "offer_expired",
    });
  });

  it("an offer taken back for an ended seat reads declined with a note and no code of its own", () => {
    const reason = { code: "unspecified", note: "the seat this work was offered to has ended" };

    const read = parseWorkOrderRead(declined(reason));

    // No code states the ended seat: the reason is kept as sent, and nothing
    // here reads the note.
    assert.equal(read.state, "declined");
    assert.deepEqual(read.decisions[read.decisions.length - 1].reason, reason);
  });

  it("a reason code this SDK does not list is kept as sent", () => {
    const read = parseWorkOrderRead(declined({ code: "holder_busy" }));

    assert.deepEqual(read.decisions[read.decisions.length - 1].reason, { code: "holder_busy" });
    assert.equal((sdk.WORK_ORDER_REASON_CODES as readonly string[]).includes("holder_busy"), false);
  });
});

// -- orders/list and orders/pending -------------------------------------------

describe("a list of orders", () => {
  it("sends Core's filter and reads a page", async () => {
    const { handle, sent } = handleOver({
      [LIST]: {
        result: {
          orders: [order(), order({ id: "order_2", state: "accepted" })],
          next_cursor: "c-2",
        },
      },
    });

    const everything = await handle.workgraphOrdersList();
    const page = await handle.workgraphOrdersList({
      namespace: "default",
      mine: "offerer",
      acceptor: { kind: "local", key: { kind: "mob_agent", id: "mob-a/intake" } },
      offerer: { kind: "local", key: { kind: "principal", id: "host" } },
      itemId: ITEM_ID,
      parentItemId: "wi_parent",
      exchange: "desk-to-intake",
      counterpartOrder: "order_remote_9",
      states: ["offered", "accepted"],
      limit: 20,
      cursor: "c-1",
      extra: { a_later_member: true },
    });

    assert.deepEqual(sent, [
      // No filter: an empty object, and nothing the caller did not set.
      { method: LIST, params: {} },
      {
        method: LIST,
        params: {
          namespace: "default",
          mine: "offerer",
          acceptor: { kind: "local", key: { kind: "mob_agent", id: "mob-a/intake" } },
          offerer: { kind: "local", key: { kind: "principal", id: "host" } },
          item_id: ITEM_ID,
          parent_item_id: "wi_parent",
          exchange: "desk-to-intake",
          counterpart_order: "order_remote_9",
          states: ["offered", "accepted"],
          limit: 20,
          cursor: "c-1",
          a_later_member: true,
        },
      },
    ]);
    assert.deepEqual(page, everything);
    assert.deepEqual(
      page.orders.map((read) => [read.id, read.state]),
      [
        [ORDER_ID, "offered"],
        ["order_2", "accepted"],
      ],
    );
    assert.equal(page.nextCursor, "c-2");
  });

  it("a read never sends a realm", async () => {
    const { handle, sent } = handleOver();
    const loose = handle as unknown as Record<string, (...args: unknown[]) => Promise<unknown>>;

    for (const options of [
      { extra: { realm_id: "realm-2" } },
      { realm_id: "realm-2" },
      { realmId: "realm-2" },
    ]) {
      await assert.rejects(loose.workgraphOrdersList(options), TypeError);
      await assert.rejects(loose.workgraphOrdersPending(options), TypeError);
    }

    assert.deepEqual(sent, []);
  });

  it("pending sends the role only when it is given", async () => {
    const { handle, sent } = handleOver({
      [PENDING]: { result: { orders: [order()], next_cursor: null } },
    });

    const without = await handle.workgraphOrdersPending();
    await handle.workgraphOrdersPending({ role: "offerer" });
    await handle.workgraphOrdersPending({ role: "acceptor", limit: 5, cursor: "c-1" });
    // A role this SDK does not list is the gateway's to judge.
    await handle.workgraphOrdersPending({ role: "holder" });

    assert.deepEqual(sent, [
      // No role: the gateway reads the caller's offers.
      { method: PENDING, params: {} },
      { method: PENDING, params: { role: "offerer" } },
      { method: PENDING, params: { role: "acceptor", limit: 5, cursor: "c-1" } },
      { method: PENDING, params: { role: "holder" } },
    ]);
    assert.deepEqual(
      without.orders.map((read) => read.id),
      [ORDER_ID],
    );
    assert.equal(without.nextCursor, null);
    assert.deepEqual([...sdk.WORK_ORDER_PENDING_ROLES], ["offerer", "acceptor"]);

    const loose = handle as unknown as Record<string, (...args: unknown[]) => Promise<unknown>>;
    await assert.rejects(loose.workgraphOrdersPending({ role: 7 }), TypeError);
    // The role is an option, and options are an object: a bare text is refused.
    await assert.rejects(loose.workgraphOrdersPending("acceptor"), TypeError);
    await assert.rejects(loose.workgraphOrdersList("offered"), TypeError);
    assert.equal(sent.length, 4);
  });

  for (const answer of [null, undefined, [], {}, { orders: null }, { orders: {} }]) {
    it(`a page without its orders is not read as an empty page: ${JSON.stringify(answer)}`, () => {
      assert.throws(() => parseWorkOrderPage(answer), ContractMismatchError);
    });
  }
});

// -- exchanges/get and exchanges/apply ----------------------------------------

describe("the exchange declaration", () => {
  it("the read sends no params and shows how each member stands", async () => {
    const { handle, sent } = handleOver({ [EXCHANGES_GET]: { result: exchange() } });

    const read = await handle.workgraphExchangesGet();

    assert.deepEqual(sent, [{ method: EXCHANGES_GET, params: {} }]);
    assert.deepEqual([read.revision, read.kept, read.unreadable], [2, true, null]);
    assert.deepEqual([read.launch, read.knownLaunch], ["absent", true]);
    // A read has no outcome.
    assert.deepEqual([read.outcome, read.knownOutcome], [null, false]);

    const [inForce, withdrawn, named] = read.pairs;
    assert.deepEqual(
      [inForce.id, inForce.generation, inForce.stateKind, inForce.inForce, inForce.pending],
      ["desk-to-intake", 1, "in_force", true, false],
    );
    assert.deepEqual(
      [inForce.offererMob, inForce.acceptorMob, inForce.acceptorMember],
      ["mob-a", "mob-a", "intake"],
    );
    assert.deepEqual(inForce.offerers, { kind: "every_member" });
    assert.deepEqual(inForce.route, { kind: "same_host" });
    assert.deepEqual(inForce.disclose, ["title"]);
    assert.deepEqual(withdrawn.state, { kind: "withdrawn", revision: 2 });
    assert.deepEqual(
      [withdrawn.stateKind, withdrawn.inForce, withdrawn.label],
      ["withdrawn", false, "retired"],
    );
    // The withdrawn row is still a row of the read, with the member it named.
    assert.deepEqual([withdrawn.id, withdrawn.acceptorMember], ["desk-to-ghost", "ghost"]);
    assert.deepEqual(
      [named.id, named.inForce, named.acceptorMember],
      ["desk-to-records", true, "records"],
    );
    assert.deepEqual(named.offerers, { kind: "members", members: ["desk"] });

    const [intake, records] = read.members;
    assert.deepEqual(
      [intake.mob, intake.member, intake.pairs, intake.standing, intake.pinned, intake.reason],
      ["mob-a", "intake", ["desk-to-intake"], "pinned", true, null],
    );
    assert.deepEqual(intake.seat, { mobIncarnation: "inc-1", memberGeneration: 2 });
    assert.deepEqual(
      [records.member, records.pairs, records.standing, records.pinned, records.reason, records.seat],
      ["records", ["desk-to-records"], "not_pinned", false, "no_live_seat", null],
    );
    assert.deepEqual([records.knownStanding, records.knownReason], [true, true]);
    // Only a row in force lists a member: the withdrawn row's acceptor is
    // among the rows and not among the members.
    assert.deepEqual(
      read.members.map((row) => row.member),
      ["intake", "records"],
    );
  });

  it("the read and the apply answer the offerers beside the members", async () => {
    const { handle, sent } = handleOver({
      [EXCHANGES_GET]: { result: exchange({ offerers: OFFERERS }) },
      [EXCHANGES_APPLY]: { result: exchange({ offerers: OFFERERS, outcome: "applied" }) },
    });

    const read = await handle.workgraphExchangesGet();
    const applied = await handle.workgraphExchangesApply("[work_order_exchange]\nrevision = 2\n");

    assert.deepEqual(
      sent.map((request) => request.method),
      [EXCHANGES_GET, EXCHANGES_APPLY],
    );
    for (const answered of [read, applied]) {
      const [clerk, desk] = answered.offerers;
      // The same row shape as a member, with its own standing.
      assert.deepEqual(Object.keys(desk).sort(), Object.keys(answered.members[0]).sort());
      assert.deepEqual(
        [desk.mob, desk.member, desk.pairs, desk.standing, desk.pinned, desk.reason],
        // Rows in force only: the withdrawn row that names it is not here.
        ["mob-a", "desk", ["desk-to-records", "desk-to-intake"], "pinned", true, null],
      );
      assert.deepEqual(desk.seat, { mobIncarnation: "inc-1", memberGeneration: 4 });
      assert.deepEqual(
        [clerk.mob, clerk.pairs, clerk.standing, clerk.pinned, clerk.reason, clerk.seat],
        ["mob-a", ["desk-to-intake"], "not_pinned", false, "no_apply_in_this_load", null],
      );
      assert.deepEqual([clerk.knownStanding, clerk.knownReason], [true, true]);
      // The two lists are apart: an offerer is no row of the members.
      assert.deepEqual(
        answered.members.map((row) => row.member),
        ["intake", "records"],
      );
      assert.deepEqual(
        answered.offerers.map((row) => row.member),
        ["clerk", "desk"],
      );
      assert.equal("offerers" in answered.extra, false);
    }
  });

  it("an answer without offerers reads as none, and one that is no list is not read", () => {
    // A gateway from before the list: no member is marked to offer.
    assert.equal("offerers" in exchange(), false);
    assert.deepEqual(parseWorkOrderExchange(exchange()).offerers, []);
    assert.deepEqual(parseWorkOrderExchange(exchange({ offerers: null })).offerers, []);
    assert.deepEqual(parseWorkOrderExchange(exchange({ offerers: [] })).offerers, []);
    for (const notAList of [{}, "desk", 3, true]) {
      assert.throws(
        () => parseWorkOrderExchange(exchange({ offerers: notAList })),
        ContractMismatchError,
      );
    }
    for (const notARow of [["desk"], [null], [3]]) {
      assert.throws(
        () => parseWorkOrderExchange(exchange({ offerers: notARow })),
        ContractMismatchError,
      );
    }
  });

  it("an offerer's values this SDK does not list are kept as sent", () => {
    const row = { ...OFFERERS[0], standing: "suspended", reason: "pair_paused", since_ms: 5 };

    const offerer = parseWorkOrderExchange(exchange({ offerers: [row] })).offerers[0];

    assert.deepEqual(
      [offerer.standing, offerer.knownStanding, offerer.pinned],
      ["suspended", false, false],
    );
    assert.deepEqual([offerer.reason, offerer.knownReason], ["pair_paused", false]);
    assert.deepEqual(offerer.extra, { since_ms: 5 });
  });

  it("a table an earlier run applied reads listed, and its members unmarked", () => {
    // After a restart whose launch carried no declaration: the kept table is
    // read back, and nothing in the read admits a use of a row.
    const unmarked = {
      ...INTAKE_ROW,
      standing: "not_pinned",
      seat: null,
      reason: "no_apply_in_this_load",
    };

    const read = parseWorkOrderExchange(exchange({ members: [unmarked, RECORDS_ROW] }));

    assert.deepEqual(
      [read.revision, read.kept, read.launch, read.knownLaunch],
      [2, true, "absent", true],
    );
    // The rows are still listed as the earlier run applied them.
    assert.deepEqual(
      read.pairs.map((row) => row.id),
      ["desk-to-intake", "desk-to-ghost", "desk-to-records"],
    );
    assert.equal(read.pairs[0].inForce, true);
    // No member is marked: a use of a row is the gateway's to refuse.
    assert.deepEqual(
      read.members.map((row) => row.pinned),
      [false, false],
    );
    const [intake] = read.members;
    assert.deepEqual(
      [intake.pinned, intake.reason, intake.knownReason],
      [false, "no_apply_in_this_load", true],
    );
  });

  it("the read and the apply say whether this run declared the table", async () => {
    const { handle, sent } = handleOver({
      [EXCHANGES_GET]: { result: exchange({ declared_in_this_run: false }) },
      [EXCHANGES_APPLY]: {
        result: exchange({ declared_in_this_run: true, outcome: "applied" }),
      },
    });

    const read = await handle.workgraphExchangesGet();
    const applied = await handle.workgraphExchangesApply("[work_order_exchange]\nrevision = 2\n");

    assert.deepEqual(
      sent.map((request) => request.method),
      [EXCHANGES_GET, EXCHANGES_APPLY],
    );
    // A table an earlier run applied: its row still reads in force, and the
    // member says that this run did not declare it.
    assert.equal(read.declaredInThisRun, false);
    assert.equal(read.pairs[0].inForce, true);
    // An apply that answered in this run: declared.
    assert.equal(applied.declaredInThisRun, true);
    assert.equal("declared_in_this_run" in read.extra, false);
    assert.equal("declared_in_this_run" in applied.extra, false);
  });

  it("an answer that does not say whether this run declared the table is not read as no", () => {
    // A gateway from before the member: not said, which is not false.
    assert.equal("declared_in_this_run" in exchange(), false);
    assert.equal(parseWorkOrderExchange(exchange()).declaredInThisRun, null);
    assert.equal(
      parseWorkOrderExchange(exchange({ declared_in_this_run: null })).declaredInThisRun,
      null,
    );
    for (const notABoolean of ["true", 1, 0, [], {}]) {
      assert.throws(
        () => parseWorkOrderExchange(exchange({ declared_in_this_run: notABoolean })),
        ContractMismatchError,
      );
    }
  });

  it("a row of another gateway reads not_served and is not in force", () => {
    const read = parseWorkOrderExchange(
      exchange({
        pairs: [
          {
            ...IN_FORCE_PAIR,
            state: { kind: "not_served" },
            route: { kind: "to_gateway", contact: "finance-gateway" },
          },
          WITHDRAWN_PAIR,
        ],
      }),
    );

    const [notServed, withdrawn] = read.pairs;
    assert.deepEqual(notServed.state, { kind: "not_served" });
    assert.deepEqual(
      [notServed.stateKind, notServed.knownStateKind, notServed.inForce],
      ["not_served", true, false],
    );
    assert.deepEqual(notServed.route, { kind: "to_gateway", contact: "finance-gateway" });
    assert.deepEqual([withdrawn.stateKind, withdrawn.knownStateKind], ["withdrawn", true]);
    assert.deepEqual(
      [...sdk.WORK_ORDER_EXCHANGE_PAIR_STATES],
      ["in_force", "withdrawn", "not_served"],
    );
  });

  it("nothing applied reads as no revision and no rows", () => {
    const read = parseWorkOrderExchange({
      revision: null,
      pairs: [],
      unreadable: null,
      kept: false,
      launch: "absent",
      members: [],
    });

    assert.deepEqual([read.revision, read.pairs, read.members, read.kept], [null, [], [], false]);
  });

  for (const reason of ["mob_not_loaded", "no_live_seat", "no_apply_in_this_load", "private_member"]) {
    it(`the reason ${reason} a member is not pinned is read as known`, () => {
      const read = parseWorkOrderExchange(
        exchange({ members: [{ ...RECORDS_ROW, reason }] }),
      );

      const member = read.members[0];
      assert.deepEqual([member.standing, member.knownStanding], ["not_pinned", true]);
      assert.deepEqual([member.reason, member.knownReason, member.pinned], [reason, true, false]);
    });
  }

  for (const listedIn of ["members", "offerers"] as const) {
    it(`one of the ${listedIn} whose mob could not answer reads not_known, and not as not_pinned`, () => {
      // The third standing: the read says neither that the member is pinned
      // nor that it is not. The row keeps its six keys, with no seat. A
      // member an apply of this run still owes its pin reads the same bytes.
      const row = { ...INTAKE_ROW, standing: "not_known", seat: null, reason: "seat_not_known" };

      const read = parseWorkOrderExchange(exchange({ [listedIn]: [row] }));

      assert.equal(read[listedIn].length, 1);
      const member = read[listedIn][0];
      assert.deepEqual([member.standing, member.knownStanding], ["not_known", true]);
      assert.notEqual(member.standing, "not_pinned");
      assert.deepEqual([member.reason, member.knownReason], ["seat_not_known", true]);
      assert.deepEqual(
        [member.pinned, member.seat, member.pairs],
        [false, null, ["desk-to-intake"]],
      );
      assert.deepEqual(member.extra, {});
    });
  }

  it("the member standings are the door's three and the reasons its five", () => {
    assert.deepEqual(
      [...sdk.WORK_ORDER_EXCHANGE_MEMBER_STANDINGS],
      ["pinned", "not_pinned", "not_known"],
    );
    assert.deepEqual(
      [...sdk.WORK_ORDER_EXCHANGE_MEMBER_REASONS],
      [
        "mob_not_loaded",
        "no_live_seat",
        "no_apply_in_this_load",
        "private_member",
        "seat_not_known",
      ],
    );
    // A value an earlier build of the gateway sent is read as any value
    // this SDK does not list: kept as sent, and not known.
    for (const reason of ["apply_pending", "launch_applies_at_first_offer"]) {
      const earlier = parseWorkOrderExchange(
        exchange({ members: [{ ...RECORDS_ROW, reason }] }),
      ).members[0];
      assert.deepEqual(
        [earlier.reason, earlier.knownReason, earlier.pinned],
        [reason, false, false],
      );
    }
    // The SDK does not check that a reason belongs to its standing: an
    // earlier build sent `seat_not_known` beside `not_pinned`, and both read
    // as known, each as sent.
    const earlier = parseWorkOrderExchange(
      exchange({ members: [{ ...RECORDS_ROW, reason: "seat_not_known" }] }),
    ).members[0];
    assert.deepEqual([earlier.standing, earlier.knownStanding], ["not_pinned", true]);
    assert.deepEqual([earlier.reason, earlier.knownReason], ["seat_not_known", true]);
  });

  it("values this SDK does not list are kept as sent", () => {
    const read = parseWorkOrderExchange(
      exchange({
        launch: "applied_in_part",
        outcome: "applied_in_part",
        a_later_member: 1,
        members: [
          INTAKE_ROW,
          { ...RECORDS_ROW, standing: "suspended", reason: "a_later_reason", since_ms: 5 },
        ],
        pairs: [
          { ...IN_FORCE_PAIR, state: { kind: "paused", until: 3 }, a_later_member: "x" },
          WITHDRAWN_PAIR,
          NAMED_PAIR,
        ],
      }),
    );

    assert.deepEqual([read.launch, read.knownLaunch], ["applied_in_part", false]);
    assert.deepEqual([read.outcome, read.knownOutcome], ["applied_in_part", false]);
    assert.deepEqual(read.extra, { a_later_member: 1 });
    const records = read.members[1];
    // Neither pinned nor one of the three standings this SDK knows.
    assert.deepEqual(
      [records.standing, records.knownStanding, records.pinned],
      ["suspended", false, false],
    );
    assert.deepEqual([records.reason, records.knownReason], ["a_later_reason", false]);
    assert.deepEqual(records.extra, { since_ms: 5 });
    const pair = read.pairs[0];
    assert.deepEqual(pair.state, { kind: "paused", until: 3 });
    assert.deepEqual([pair.stateKind, pair.knownStateKind, pair.inForce], ["paused", false, false]);
    assert.deepEqual(pair.extra, { a_later_member: "x" });
  });

  it("an apply sends the text, and the revision only when given", async () => {
    const declaration = "[work_order_exchange]\nrevision = 2\n";
    const { handle, sent } = handleOver({
      [EXCHANGES_APPLY]: { result: exchange({ outcome: "applied" }) },
    });

    const applied = await handle.workgraphExchangesApply(declaration);
    await handle.workgraphExchangesApply(declaration, { revision: 2 });

    assert.deepEqual(sent, [
      { method: EXCHANGES_APPLY, params: { declaration } },
      { method: EXCHANGES_APPLY, params: { declaration, revision: 2 } },
    ]);
    assert.deepEqual(
      [applied.outcome, applied.knownOutcome, applied.revision],
      ["applied", true, 2],
    );
    assert.equal(applied.members[0].pinned, true);
    const unchanged = parseWorkOrderExchange(exchange({ outcome: "unchanged" }));
    assert.deepEqual([unchanged.outcome, unchanged.knownOutcome], ["unchanged", true]);

    // A declaration is text; a revision is a whole number.
    const loose = handle as unknown as Record<string, (...args: unknown[]) => Promise<unknown>>;
    for (const notText of [undefined, null, 7, { revision: 2 }]) {
      await assert.rejects(loose.workgraphExchangesApply(notText), TypeError);
    }
    for (const notARevision of ["2", 2.5, true, null]) {
      await assert.rejects(
        loose.workgraphExchangesApply(declaration, { revision: notARevision }),
        TypeError,
      );
    }
    assert.equal(sent.length, 2);
  });

  for (const answer of [
    null,
    undefined,
    [],
    {},
    { pairs: [] },
    { members: [] },
    { pairs: {}, members: [] },
  ]) {
    it(`an exchange without its rows is not read as an empty one: ${JSON.stringify(answer)}`, () => {
      assert.throws(() => parseWorkOrderExchange(answer), ContractMismatchError);
    });
  }
});

// -- The order refusal: -32061 ------------------------------------------------

// Core's refusal codes, with the fields a refusal of each carries beside its
// code (none for a code that carries none).
const REFUSALS: Readonly<Record<string, Wire>> = {
  actor_required: {},
  not_intended_acceptor: {},
  not_offerer: {},
  not_holder: { order_id: ORDER_ID, holder: INTAKE },
  stale_order_version: { order_id: ORDER_ID, expected: 1, current: 2 },
  order_state_mismatch: { order_id: ORDER_ID, state: "accepted", version: 2, holder: INTAKE },
  offer_expired: { order_id: ORDER_ID, expired_at: "2026-11-29T10:00:00Z" },
  item_revision_moved: { item_id: ITEM_ID, pinned: 4, current: 5 },
  old_owner_mismatch: { item_id: ITEM_ID },
  old_owner_lease_expired: { item_id: ITEM_ID },
  item_not_transferable: { item_id: ITEM_ID, status: "completed" },
  acceptor_not_seated: {},
  parent_not_held: { item_id: "wi_parent" },
  order_pending: { item_id: ITEM_ID, order_id: ORDER_ID },
  order_held: { item_id: ITEM_ID, order_id: ORDER_ID },
  order_close_required: { item_id: ITEM_ID, order_id: ORDER_ID },
  evidence_required: {},
  evidence_unknown: { evidence_id: "ev-1" },
  attention_target_occupied: {},
  authority_not_live: {},
  authority_fence_unsupported: {},
  protocol_unsupported: { offered: 9, supported: 1 },
  custody_stays_local: {},
  counterpart_decides: { order_id: ORDER_ID },
  order_not_found: { order_id: ORDER_ID },
  operation_not_served: { operation: "offer_assign" },
  authority_not_installed: {},
  authority_not_known: {},
};

describe("the refusal of the order calls", () => {
  it("the kinds this SDK knows are Core's codes", () => {
    assert.equal(sdk.WORK_ORDER_REFUSED_CODE, -32061);
    assert.deepEqual([...sdk.WORK_ORDER_REFUSAL_KINDS].sort(), Object.keys(REFUSALS).sort());
    assert.equal(sdk.WORK_ORDER_REFUSAL_KIND_TOKENS.length, 28);
  });

  for (const [kind, fields] of Object.entries(REFUSALS)) {
    it(`${kind} is the one error with its kind and its own fields`, async () => {
      const data = { kind, ...fields };

      const error = await errorOf(-32061, data, "the door's sentence", WITHDRAW);

      assert.ok(error instanceof WorkOrderRefusedError);
      assert.equal(Object.getPrototypeOf(error), WorkOrderRefusedError.prototype);
      assert.ok(error instanceof RpcError);
      assert.deepEqual([error.code, error.method], [-32061, WITHDRAW]);
      assert.deepEqual([error.kind, error.knownKind], [kind, true]);
      assert.equal(sdk.isWorkOrderRefusalKind(error.kind), true);
      // The refusal's own fields, beside its kind, under the wire's names.
      assert.deepEqual(error.details, fields);
      assert.deepEqual(error.refusal, { kind, knownKind: true, details: fields });
      assert.deepEqual(error.data, data);
      assert.equal(error.message, "the door's sentence");
    });
  }

  it("a kind this SDK does not list is still the refusal with its token", async () => {
    const error = await errorOf(-32061, {
      kind: "holder_seat_ended",
      order_id: ORDER_ID,
      since: 5,
    });

    // Never another error and never a kind this SDK knows: the refusal, as sent.
    assert.ok(error instanceof WorkOrderRefusedError);
    assert.deepEqual([error.kind, error.knownKind], ["holder_seat_ended", false]);
    assert.equal(sdk.isWorkOrderRefusalKind(error.kind), false);
    assert.deepEqual(error.details, { order_id: ORDER_ID, since: 5 });
  });

  it("is read from the code and the kind and never from the message", async () => {
    // One sentence, three kinds: the kind is the data's each time.
    const message = "work order wo_1 not found: order_state_mismatch (authority_not_live)";
    for (const kind of ["order_not_found", "stale_order_version", "a_kind_of_tomorrow"]) {
      const error = await errorOf(-32061, { kind }, message);
      assert.ok(error instanceof WorkOrderRefusedError);
      assert.equal(error.kind, kind);
      assert.equal(error.message, message);
    }
    // The same sentence under another code is no order refusal.
    for (const code of [-32602, -32000, -32059, -32047]) {
      const other = await errorOf(code, { kind: "order_not_found" }, message);
      assert.equal(other instanceof WorkOrderRefusedError, false, String(code));
    }
  });

  for (const [title, data] of [
    ["no data", undefined],
    ["text", "order_not_found"],
    ["a list", []],
    ["an empty object", {}],
    ["a kind that is not text", { kind: 3 }],
    ["no kind", { order_id: "x" }],
  ] as const) {
    it(`the code without a kind is a plain RpcError: ${title}`, async () => {
      const error = await errorOf(-32061, data, "order_not_found");

      assert.equal(plain(error), true);
      assert.equal((error as RpcError).code, -32061);
    });
  }

  it("other failures of the order doors keep the form they have elsewhere", async () => {
    // Params the door cannot read: JSON-RPC invalid params.
    const invalid = await errorOf(
      -32602,
      undefined,
      "Invalid params: counterpart_order is not accepted",
    );
    assert.equal(plain(invalid), true);
    assert.equal((invalid as RpcError).code, -32602);
    // A WorkGraph failure that is no refusal: its own code, kind workgraph_error.
    const failed = await errorOf(-32000, { kind: "workgraph_error", detail: "the store is closed" });
    assert.equal(plain(failed), true);
    assert.deepEqual((failed as RpcError).data, {
      kind: "workgraph_error",
      detail: "the store is closed",
    });
    // The WorkGraph family's own errors are untouched.
    const conflict = await errorOf(-32042, { detail: "stale revision" });
    assert.ok(conflict instanceof WorkGraphConflictError);
  });

  it("a refused get reads nothing", async () => {
    const error = await errorOf(
      -32061,
      { kind: "order_not_found", order_id: ORDER_ID },
      `work order ${ORDER_ID} not found`,
      GET,
    );

    assert.ok(error instanceof WorkOrderRefusedError);
    assert.deepEqual([error.kind, error.details, error.method], [
      "order_not_found",
      { order_id: ORDER_ID },
      GET,
    ]);
  });
});

// -- The exchange errors: -32060 ----------------------------------------------

const EXCHANGE_KINDS = [
  "exchange_apply_refused",
  "exchange_declaration_invalid",
  "exchange_declaration_unreadable",
  "exchange_candidate_launch",
  "exchange_records_keep_nothing",
  "exchange_not_recorded",
  "exchange_outcome_not_known",
  "exchange_seats_not_known",
] as const;

/** The class of an exchange error by its kind: three kinds have their own. */
function exchangeClass(kind: string): typeof WorkOrderExchangeError {
  const own: Readonly<Record<string, typeof WorkOrderExchangeError | undefined>> = {
    exchange_apply_refused: WorkOrderExchangeApplyRefusedError,
    exchange_outcome_not_known: WorkOrderExchangeOutcomeNotKnownError,
    exchange_seats_not_known: sdk.WorkOrderExchangeSeatsNotKnownError,
  };
  return kind in own ? (own[kind] as typeof WorkOrderExchangeError) : WorkOrderExchangeError;
}

describe("the errors of the exchange calls", () => {
  it("the kinds this SDK knows are the door's", () => {
    assert.equal(sdk.WORK_ORDER_EXCHANGE_REFUSED_CODE, -32060);
    assert.deepEqual([...sdk.WORK_ORDER_EXCHANGE_ERROR_KINDS].sort(), [...EXCHANGE_KINDS].sort());
    assert.deepEqual(
      [...sdk.WORK_ORDER_EXCHANGE_APPLY_REFUSALS].sort(),
      ["older_revision", "other_content", "route_not_served", "too_many_withdrawn"],
    );
  });

  for (const kind of EXCHANGE_KINDS) {
    it(`${kind} is its typed error`, async () => {
      const data = { kind, detail: "what the gateway says" };

      const error = await errorOf(-32060, data, "what the gateway says", EXCHANGES_APPLY);

      const expected = exchangeClass(kind);
      assert.equal(typeof expected, "function", kind);
      assert.ok(error instanceof WorkOrderExchangeError);
      assert.equal(Object.getPrototypeOf(error), expected.prototype);
      assert.equal(error.name, expected.name);
      assert.ok(error instanceof RpcError);
      assert.deepEqual([error.code, error.method], [-32060, EXCHANGES_APPLY]);
      assert.deepEqual([error.kind, error.knownKind], [kind, true]);
      assert.equal(error.detail, "what the gateway says");
      assert.deepEqual(error.details, {});
    });
  }

  for (const [refusal, member, property, value] of [
    ["older_revision", "applied_revision", "appliedRevision", 2],
    ["other_content", "applied_revision", "appliedRevision", 2],
    ["too_many_withdrawn", "withdrawn", "withdrawn", 65],
  ] as const) {
    it(`a refused apply says why with its own number: ${refusal}`, async () => {
      const error = await errorOf(
        -32060,
        { kind: "exchange_apply_refused", detail: "refused", refusal, [member]: value },
        "refused",
        EXCHANGES_APPLY,
      );

      assert.ok(error instanceof WorkOrderExchangeApplyRefusedError);
      assert.deepEqual([error.refusal, error.knownRefusal], [refusal, true]);
      assert.equal(error[property], value);
      const other = property === "appliedRevision" ? "withdrawn" : "appliedRevision";
      assert.equal(error[other], null);
      assert.deepEqual(error.details, { refusal, [member]: value });
    });
  }

  it("an apply refused for another gateway's row names the pair", async () => {
    // The sentences name another row than the member does, so a reader of
    // a sentence is told apart from a reader of the member.
    const sentence =
      "route_not_served: the work order exchange declaration holds the pair desk-to-archive";
    const error = await errorOf(
      -32060,
      {
        kind: "exchange_apply_refused",
        detail: sentence,
        refusal: "route_not_served",
        pair: "desk-to-finance",
      },
      sentence,
      EXCHANGES_APPLY,
    );

    assert.ok(error instanceof WorkOrderExchangeApplyRefusedError);
    assert.deepEqual([error.refusal, error.knownRefusal], ["route_not_served", true]);
    // The pair is the data's own member, not the row a sentence names.
    assert.equal(error.pair, "desk-to-finance");
    assert.ok(error.detail.includes("desk-to-archive"));
    assert.ok(error.message.includes("desk-to-archive"));
    assert.deepEqual([error.appliedRevision, error.withdrawn], [null, null]);
    assert.deepEqual(error.details, { refusal: "route_not_served", pair: "desk-to-finance" });
    // Another refusal names no pair, and a pair that is no text is not one.
    const other = await errorOf(
      -32060,
      { kind: "exchange_apply_refused", refusal: "older_revision", applied_revision: 2 },
      "refused",
      EXCHANGES_APPLY,
    );
    assert.ok(other instanceof WorkOrderExchangeApplyRefusedError);
    assert.equal(other.pair, null);
    const notText = await errorOf(
      -32060,
      { kind: "exchange_apply_refused", refusal: "route_not_served", pair: 7 },
      "refused",
      EXCHANGES_APPLY,
    );
    assert.ok(notText instanceof WorkOrderExchangeApplyRefusedError);
    assert.equal(notText.pair, null);
    // No member, and sentences that name a row: the pair is not said.
    const sentencesOnly = await errorOf(
      -32060,
      { kind: "exchange_apply_refused", detail: sentence, refusal: "route_not_served" },
      sentence,
      EXCHANGES_APPLY,
    );
    assert.ok(sentencesOnly instanceof WorkOrderExchangeApplyRefusedError);
    assert.deepEqual([sentencesOnly.refusal, sentencesOnly.pair], ["route_not_served", null]);
  });

  it("a refusal of an apply this SDK does not list is kept as sent", async () => {
    const unknown = await errorOf(
      -32060,
      { kind: "exchange_apply_refused", refusal: "signed_by_another_host" },
      "refused",
      EXCHANGES_APPLY,
    );
    const silent = await errorOf(
      -32060,
      { kind: "exchange_apply_refused" },
      "refused",
      EXCHANGES_APPLY,
    );

    assert.ok(unknown instanceof WorkOrderExchangeApplyRefusedError);
    assert.deepEqual([unknown.refusal, unknown.knownRefusal], ["signed_by_another_host", false]);
    // The gateway sent no sentence: the error's message stands in.
    assert.equal(unknown.detail, "refused");
    assert.ok(silent instanceof WorkOrderExchangeApplyRefusedError);
    assert.deepEqual([silent.refusal, silent.knownRefusal], [null, false]);
    assert.deepEqual([silent.appliedRevision, silent.withdrawn, silent.pair], [null, null, null]);
  });

  it("an outcome that is not known lists the rows that answer unknown", async () => {
    const pending = [
      { pair: "desk-to-intake", generation: 2 },
      { pair: "desk-to-ghost", generation: 1 },
    ];
    const error = await errorOf(
      -32060,
      { kind: "exchange_outcome_not_known", detail: "written, outcome not known", pending },
      "written, outcome not known",
      EXCHANGES_APPLY,
    );

    assert.ok(error instanceof WorkOrderExchangeOutcomeNotKnownError);
    assert.deepEqual(error.pending, pending);
    // Not the refusal of an apply: nothing here says that nothing changed.
    assert.equal(error instanceof WorkOrderExchangeApplyRefusedError, false);
    const bare = await errorOf(
      -32060,
      { kind: "exchange_outcome_not_known" },
      "refused",
      EXCHANGES_APPLY,
    );
    assert.ok(bare instanceof WorkOrderExchangeOutcomeNotKnownError);
    assert.deepEqual(bare.pending, []);
  });

  it("a malformed declaration is the invalid kind with the door's members", async () => {
    const error = await errorOf(
      -32060,
      {
        kind: "exchange_declaration_invalid",
        detail: "unknown field `surprise`",
        refusal: "malformed",
      },
      "unknown field `surprise`",
      EXCHANGES_APPLY,
    );

    assert.ok(error instanceof WorkOrderExchangeError);
    assert.equal(Object.getPrototypeOf(error), WorkOrderExchangeError.prototype);
    assert.deepEqual(
      [error.kind, error.detail],
      ["exchange_declaration_invalid", "unknown field `surprise`"],
    );
    assert.deepEqual(error.details, { refusal: "malformed" });
  });

  it("a kind this SDK does not list is still the exchange error", async () => {
    const error = await errorOf(
      -32060,
      { kind: "exchange_held_for_review", detail: "held", by: "ops" },
      "held",
      EXCHANGES_APPLY,
    );

    assert.ok(error instanceof WorkOrderExchangeError);
    assert.equal(Object.getPrototypeOf(error), WorkOrderExchangeError.prototype);
    assert.deepEqual([error.kind, error.knownKind], ["exchange_held_for_review", false]);
    assert.deepEqual(error.details, { by: "ops" });
  });

  it("is read from the code and the kind and never from the message", async () => {
    const message = "exchange_apply_refused: older_revision";
    const notRecorded = await errorOf(
      -32060,
      { kind: "exchange_not_recorded" },
      message,
      EXCHANGES_APPLY,
    );
    assert.ok(notRecorded instanceof WorkOrderExchangeError);
    assert.equal(Object.getPrototypeOf(notRecorded), WorkOrderExchangeError.prototype);
    assert.equal(notRecorded.kind, "exchange_not_recorded");
    for (const code of [-32602, -32061, -32000]) {
      const other = await errorOf(code, { kind: "exchange_apply_refused" }, message, EXCHANGES_APPLY);
      assert.equal(other instanceof WorkOrderExchangeError, false, String(code));
    }
  });

  for (const [title, data] of [
    ["no data", undefined],
    ["text", "exchange_apply_refused"],
    ["a list", []],
    ["an empty object", {}],
    ["a kind that is not text", { kind: 3 }],
    ["no kind", { detail: "x" }],
  ] as const) {
    it(`the code without a kind is a plain RpcError: ${title}`, async () => {
      const error = await errorOf(-32060, data, "exchange_apply_refused", EXCHANGES_APPLY);

      assert.equal(plain(error), true);
      assert.equal((error as RpcError).code, -32060);
    });
  }

  it("an apply on another surface is no method", async () => {
    // The apply is the host's door alone: elsewhere it is no method at all.
    const missing = await errorOf(-32601, undefined, "Method not found", EXCHANGES_APPLY);

    assert.equal(plain(missing), true);
    assert.equal((missing as RpcError).code, -32601);
  });

  it("an apply that could not read a seat names the mob and the member", async () => {
    const error = await errorOf(
      -32060,
      {
        kind: "exchange_seats_not_known",
        detail: "the seat of intake in mob-a could not be read",
        mob: "mob-a",
        member: "intake",
      },
      "refused",
      EXCHANGES_APPLY,
    );

    assert.ok(error instanceof sdk.WorkOrderExchangeSeatsNotKnownError);
    assert.ok(error instanceof WorkOrderExchangeError);
    assert.equal(error.name, "WorkOrderExchangeSeatsNotKnownError");
    assert.deepEqual([error.kind, error.knownKind], ["exchange_seats_not_known", true]);
    assert.deepEqual([error.mob, error.member], ["mob-a", "intake"]);
    assert.equal(error.detail, "the seat of intake in mob-a could not be read");
    assert.deepEqual(error.details, { mob: "mob-a", member: "intake" });

    // A gateway that names neither is still this error; nothing is made up.
    const bare = await errorOf(
      -32060,
      { kind: "exchange_seats_not_known", mob: 3 },
      "refused",
      EXCHANGES_APPLY,
    );
    assert.ok(bare instanceof sdk.WorkOrderExchangeSeatsNotKnownError);
    assert.deepEqual([bare.mob, bare.member], [null, null]);

    // A mob whose set could not be read at that moment: the mob and no
    // member, and the SDK names none in its place.
    const busy = await errorOf(
      -32060,
      { kind: "exchange_seats_not_known", detail: "mob-a is busy", mob: "mob-a" },
      "refused",
      EXCHANGES_APPLY,
    );
    assert.ok(busy instanceof sdk.WorkOrderExchangeSeatsNotKnownError);
    assert.deepEqual([busy.mob, busy.member], ["mob-a", null]);
    assert.deepEqual(busy.details, { mob: "mob-a" });
  });
});

// -- Orders between two mobs: what is not carried, and the pairs a caller follows

const NOT_CARRIED = [
  { order_id: "order_sent_1", direction: "offer", cause: "accepting_mob_not_loaded" },
  {
    order_id: "order_sent_2",
    direction: "decision",
    cause: "refused",
    order_refusal: "authority_not_known",
  },
];

describe("orders between two mobs", () => {
  it("the values of what is not carried are the door's", () => {
    assert.deepEqual([...sdk.WORK_ORDER_NOT_CARRIED_DIRECTIONS], ["offer", "decision"]);
    assert.deepEqual(
      [...sdk.WORK_ORDER_NOT_CARRIED_CAUSES],
      [
        "offering_mob_not_loaded",
        "accepting_mob_not_loaded",
        "accepting_mob_has_no_workgraph",
        "refused",
        "failed",
      ],
    );
    assert.deepEqual([...sdk.WORK_ORDER_CARRIED], ["carried", "not_yet", "not_known"]);
    assert.deepEqual([...sdk.WORK_ORDER_PAIR_SIDES], ["offerer", "acceptor"]);
  });

  it("a pair says what the host has not carried under it, and why", () => {
    const read = parseWorkOrderExchange(
      exchange({ pairs: [{ ...IN_FORCE_PAIR, not_carried: NOT_CARRIED }, WITHDRAWN_PAIR] }),
    );

    const [first, second] = read.pairs[0].notCarried;
    assert.equal(read.pairs[0].notCarried.length, 2);
    assert.deepEqual(
      [first.orderId, first.direction, first.cause],
      ["order_sent_1", "offer", "accepting_mob_not_loaded"],
    );
    assert.deepEqual([first.knownDirection, first.knownCause], [true, true]);
    // Core's code is said only where Core refused: none here, and none made up.
    assert.deepEqual([first.orderRefusal, first.knownOrderRefusal], [null, false]);
    assert.deepEqual([second.direction, second.cause], ["decision", "refused"]);
    assert.deepEqual(
      [second.orderRefusal, second.knownOrderRefusal],
      ["authority_not_known", true],
    );
    assert.deepEqual([first.extra, second.extra], [{}, {}]);
    assert.equal("not_carried" in read.pairs[0].extra, false);
    // A pair under which nothing waits says nothing: no member, an empty read.
    assert.deepEqual(read.pairs[1].notCarried, []);
  });

  it("values of what is not carried this SDK does not list are kept as sent", () => {
    const read = parseWorkOrderExchange(
      exchange({
        pairs: [
          {
            ...IN_FORCE_PAIR,
            not_carried: [
              {
                order_id: "order_sent_3",
                direction: "notice",
                cause: "other_host_unreachable",
                order_refusal: "a_later_code",
                since_ms: 5,
              },
              "not an entry",
            ],
          },
          { ...WITHDRAWN_PAIR, not_carried: "nothing" },
        ],
      }),
    );

    assert.equal(read.pairs[0].notCarried.length, 1);
    const entry = read.pairs[0].notCarried[0];
    assert.deepEqual([entry.direction, entry.knownDirection], ["notice", false]);
    assert.deepEqual([entry.cause, entry.knownCause], ["other_host_unreachable", false]);
    assert.deepEqual([entry.orderRefusal, entry.knownOrderRefusal], ["a_later_code", false]);
    assert.deepEqual(entry.extra, { since_ms: 5 });
    // A value that is no list is read as nothing waiting, never as an entry.
    assert.deepEqual(read.pairs[1].notCarried, []);
  });

  it("a get names the pair it follows only when one is given", async () => {
    const { handle, sent } = handleOver({ [GET]: { result: order({ not_yet_carried: true }) } });

    const plainRead = await handle.workgraphOrdersGet(ORDER_ID);
    const followed = await handle.workgraphOrdersGet(ORDER_ID, { exchange: "desk-to-intake" });

    assert.deepEqual(sent, [
      { method: GET, params: { order_id: ORDER_ID } },
      { method: GET, params: { order_id: ORDER_ID, exchange: "desk-to-intake" } },
    ]);
    assert.deepEqual([plainRead.notYetCarried, followed.notYetCarried], [true, true]);
    assert.equal("not_yet_carried" in followed.extra, false);

    const get = loosely(handle, "workgraphOrdersGet");
    await assert.rejects(get(ORDER_ID, { exchange: 7 }), TypeError);
    await assert.rejects(get(ORDER_ID, "desk-to-intake"), TypeError);
    assert.equal(sent.length, 2);
  });

  for (const [title, value] of [
    ["absent", undefined],
    ["false", false],
    ["text", "yes"],
    ["a number", 1],
  ] as const) {
    it(`an order is not yet carried only where the gateway says true: ${title}`, () => {
      const changes = value === undefined ? {} : { not_yet_carried: value };

      assert.equal(parseWorkOrderRead(order(changes)).notYetCarried, false);
    });
  }

  it("the offerer reads whether the other side has its offer", () => {
    for (const value of ["carried", "not_yet", "not_known"]) {
      const read = parseWorkOrderRead(order({ carried: value }));
      assert.deepEqual([read.carried, read.knownCarried], [value, true]);
      assert.equal("carried" in read.extra, false);
    }
    // Absent means nothing was asked: no value, and none made up.
    const absent = parseWorkOrderRead(order());
    assert.deepEqual([absent.carried, absent.knownCarried], [null, false]);
    const later = parseWorkOrderRead(order({ carried: "carried_in_part" }));
    assert.deepEqual([later.carried, later.knownCarried], ["carried_in_part", false]);
    assert.equal(parseWorkOrderRead(order({ carried: 1 })).carried, null);
  });

  it("a closure keeps the result the holder stated", () => {
    const closed = parseWorkOrderRead(
      order({ state: "closed", closure: { outcome: "completed", result: "the report is filed" } }),
    );

    assert.deepEqual(closed.closure, { outcome: "completed", result: "the report is filed" });
  });

  it("a list that names a pair says which of its orders are not yet carried", async () => {
    const { handle, sent } = handleOver({
      [LIST]: {
        result: {
          orders: [order(), order({ id: "wo_2" })],
          next_cursor: null,
          not_yet_carried: ["wo_2", 7],
          a_later_member: { n: 1 },
        },
      },
    });

    const page = await handle.workgraphOrdersList({ exchange: "desk-to-intake" });

    assert.deepEqual(sent, [{ method: LIST, params: { exchange: "desk-to-intake" } }]);
    assert.deepEqual(
      page.orders.map((read) => read.id),
      [ORDER_ID, "wo_2"],
    );
    // The ids are the gateway's; what is no id is not read as one.
    assert.deepEqual(page.notYetCarried, ["wo_2"]);
    // A member of the page this SDK does not name is kept.
    assert.deepEqual(page.extra, { a_later_member: { n: 1 } });
  });

  for (const [title, value] of [
    ["absent", undefined],
    ["an object", {}],
    ["text", "wo_2"],
  ] as const) {
    it(`a page that names no list of ids reads none not yet carried: ${title}`, () => {
      const answer: Wire = { orders: [order()], next_cursor: null };
      if (value !== undefined) answer.not_yet_carried = value;

      const page = parseWorkOrderPage(answer);

      assert.deepEqual(page.notYetCarried, []);
      assert.deepEqual(page.extra, {});
    });
  }

  it("the pairs a caller follows are read with no params", async () => {
    const { handle, sent } = handleOver({
      [PAIRS]: {
        result: {
          pairs: [
            {
              pair: "desk-to-intake",
              label: "the desk hands work to intake",
              offerer_mob: "mob-a",
              acceptor_mob: "mob-b",
              side: "offerer",
            },
            {
              pair: "intake-to-desk",
              label: null,
              offerer_mob: "mob-b",
              acceptor_mob: "mob-a",
              side: "watcher",
              a_later_member: 2,
            },
          ],
        },
      },
    });

    const pairs = await handle.workgraphOrdersPairs();

    assert.deepEqual(sent, [{ method: PAIRS, params: {} }]);
    assert.equal(pairs.length, 2);
    const [first, second] = pairs;
    assert.deepEqual(
      [first.pair, first.label, first.offererMob, first.acceptorMob],
      ["desk-to-intake", "the desk hands work to intake", "mob-a", "mob-b"],
    );
    assert.deepEqual([first.side, first.knownSide], ["offerer", true]);
    // A side this SDK does not list is kept as sent, and is neither side it knows.
    assert.deepEqual([second.side, second.knownSide, second.label], ["watcher", false, null]);
    assert.deepEqual(second.extra, { a_later_member: 2 });

    // A caller that follows no pair reads an empty list.
    const none = handleOver({ [PAIRS]: { result: { pairs: [] } } });
    assert.deepEqual(await none.handle.workgraphOrdersPairs(), []);
  });

  for (const [title, answer] of [
    ["nothing", null],
    ["a list", []],
    ["an empty object", {}],
    ["no list", { pairs: null }],
    ["an object in the list's place", { pairs: {} }],
    ["a pair without its id", { pairs: [{ side: "offerer" }] }],
    ["a pair that is no object", { pairs: ["x"] }],
  ] as const) {
    it(`an answer without its pairs is not read as no pair: ${title}`, () => {
      assert.throws(() => sdk.parseWorkOrderFollowedPairs(answer), ContractMismatchError);
    });
  }

  it("a close states a result only when one is given", async () => {
    const { handle, sent } = handleOver({
      [CLOSE]: { result: { outcome: "committed", receipt: receipt({ state: "closed" }) } },
    });

    await handle.workgraphOrdersClose("close-1", ORDER_ID, 2, "completed", { evidence: ["ev-1"] });
    await handle.workgraphOrdersClose("close-2", ORDER_ID, 2, "completed", {
      evidence: ["ev-1"],
      result: "the report is filed",
    });

    assert.equal("result" in sent[0].params, false);
    assert.equal(sent[1].params.result, "the report is filed");
    assert.equal(sent[1].params.operation_key, "close-2");

    const close = loosely(handle, "workgraphOrdersClose");
    for (const notAResult of [7, ""]) {
      await assert.rejects(
        close("close-3", ORDER_ID, 2, "completed", { evidence: ["ev-1"], result: notAResult }),
        TypeError,
      );
    }
    // The result is the call's own option: no second copy through extra.
    await assert.rejects(
      close("close-4", ORDER_ID, 2, "completed", {
        evidence: ["ev-1"],
        result: "a",
        extra: { result: "b" },
      }),
      TypeError,
    );
    assert.equal(sent.length, 2);
  });
});

describe("revision-pinned work orders", () => {
  const file = { realm: "r", artifactId: "statement", revision: 2 };
  const input = { realm: file.realm, artifact_id: file.artifactId, revision: file.revision };
  const operationId = "37f64d6e-9252-4635-a574-dd4641ddb3e3";
  const files: sdk.WorkOrderFiles = {
    inputs: [file], rights: ["read", "derive"], expiresAtMs: 123456789,
    returnTo: { kind: "shared_agent", id: "personal", qualification: { kind: "qualified", trustDomainId: "t" } },
    purpose: "Total the statement", resultRequired: true,
  };
  const wireFiles = {
    inputs: [input], rights: ["read", "derive"], expires_at_ms: 123456789,
    return_to: { kind: "shared_agent", id: "personal", qualification: { kind: "qualified", trust_domain_id: "t" } },
    purpose: files.purpose, result_required: true,
  };
  const fileResult: sdk.WorkOrderFileResult = {
    file: { ...file, artifactId: "report" }, evidenceId: "ev-1", operationId,
  };
  const wireResult = {
    file: { ...input, artifact_id: "report" }, evidence_id: "ev-1", operation_id: operationId,
  };

  it("sends explicit file terms in the keyed assignment and the pinned result alongside evidence", async () => {
    const committed = { result: { outcome: "committed", receipt: receipt() } };
    const { handle, sent } = handleOver({ [OFFER]: committed, [CLOSE]: committed });
    const offer = workOrderAssign("finance", "Summarize", { terms: { note: "Q1" }, files });
    await handle.workgraphOrdersOffer("k", offer);
    await handle.workgraphOrdersClose("done", ORDER_ID, 2, "completed", { evidence: ["ev-1"], fileResult });
    assert.deepEqual(sent[0].params.terms, { note: "Q1", files: wireFiles });
    assert.equal(sent[0].params.operation_key, "k");
    assert.deepEqual(sent[1].params.file_result, wireResult);
    assert.deepEqual(sent[1].params.evidence, [{ kind: "item", evidence_id: "ev-1" }]);
    await assert.rejects(handle.workgraphOrdersOffer("k", { ...offer, terms: { files: wireFiles } }), TypeError);
    assert.equal(sent.length, 2);
  });

  it("reads only disclosed file references and preserves a withheld marker without reconstruction", () => {
    const requested = workOrderAssign("finance", "Summarize", { files: { ...files, grantTemporary: true } });
    assert.deepEqual(workOrderOfferToDict(requested).terms, { files: { ...wireFiles, grant_temporary: true } });
    const read = parseWorkOrderRead(order({ terms: { files: wireFiles }, closure: { file_result: wireResult } }));
    assert.deepEqual(read.files, files);
    assert.deepEqual(read.fileResult, fileResult);
    const denied = parseWorkOrderPage({ orders: [order({ files_unavailable: true })] }).orders[0];
    assert.equal(denied.filesUnavailable, true);
    assert.equal(denied.files, undefined);
    assert.equal(denied.fileResult, undefined);
    assert.equal("filesUnavailable" in parseWorkOrderRead(order()), false);
    assert.throws(() => parseWorkOrderRead(order({ terms: { files: { ...wireFiles,
      inputs: [{ ...input, revision: Number.MAX_SAFE_INTEGER + 1 }],
    } } })), ContractMismatchError);
  });
});
