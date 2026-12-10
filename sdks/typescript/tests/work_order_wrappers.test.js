/**
 * Work order reads on the TypeScript SDK: `workgraph/orders/get` and
 * `workgraph/orders/list` send the exact RPC literals with snake_case params
 * and read the answer checked.
 *
 * Each read is made for the party the host bound on the server's WorkGraph
 * service; a server that binds none (a plain `rkat-rpc`) refuses
 * `actor_required`. The order's `state` and `kind`, a party's `kind` and a
 * refusal's `code` are closed: a value this SDK does not know fails the read
 * (`INVALID_RESPONSE`). The kind of an order ledger entry is tolerant: a kind
 * this SDK does not know is kept and passed over. The RPC serves no order
 * input: the client has no method that offers, accepts, declines, withdraws
 * or closes an order.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import * as sdk from "../dist/index.js";
import {
  MeerkatClient,
  MeerkatError,
  WORK_ORDER_CARRIED,
  WORK_ORDER_EVENT_KINDS,
  WORK_ORDER_KINDS,
  WORK_ORDER_REFUSAL_CODES,
  WORK_ORDER_STATES,
  parseWorkOrder,
  parseWorkOrderEventKind,
  parseWorkOrderParty,
  parseWorkOrderRefusal,
  workOrderRefusal,
} from "../dist/index.js";

const INCARNATION = "0190a7c8-1111-4222-8333-444455556666";
const ORDER_ID = "order_0001";

// The one refusal code of the order service that is the host's alone: it has
// no wire form, so no schema, no SDK vocabulary and no document names it.
const HOST_ONLY_CODE = "authority_not_installed";

const WIRE_TYPES_TEXT = readFileSync(
  fileURLToPath(new URL("../../../artifacts/schemas/wire-types.json", import.meta.url)),
  "utf8",
);
const WIRE_TYPES = JSON.parse(WIRE_TYPES_TEXT);

function member(name, generation) {
  return {
    kind: "local",
    key: { kind: "agent", id: `mob/alpha/agent/${name}` },
    seat: { mob_incarnation: INCARNATION, member_generation: generation },
  };
}

/**
 * An accepted transfer order as the reviewer (its acceptor) reads it: the
 * key and digest of its own acceptance, and not of the liaison's offer.
 */
function acceptedTransfer() {
  return {
    id: ORDER_ID,
    realm_id: "mob.alpha",
    namespace: "default",
    protocol: 1,
    version: 2,
    kind: "transfer",
    offerer: member("liaison", 3),
    acceptor: member("reviewer", 1),
    subject: { item: { item_id: "work_0001", item_revision: 8 } },
    terms: { holder_lease_seconds: 3600 },
    state: "accepted",
    decisions: [
      {
        step: "offer",
        input: "offer",
        actor: { party: member("liaison", 3), source: "mob_member" },
        authority: { kind: "namespace_grant", realm_id: "mob.alpha", namespace: "default" },
        order_version: 1,
        at: "2026-11-24T17:18:00Z",
      },
      {
        step: "decision",
        input: "accept",
        actor: { party: member("reviewer", 1), source: "mob_member" },
        authority: { kind: "host_fence", reference: "declaration/7" },
        identity: { key: "accept-key", request_digest: "v1:sha256:bb" },
        order_version: 2,
        item_revision_before: 7,
        item_revision_after: 8,
        at: "2026-11-24T17:18:30Z",
      },
    ],
    created_at: "2026-11-24T17:18:00Z",
    updated_at: "2026-11-24T17:18:30Z",
    standing: "current",
  };
}

function fakeClient(results) {
  const client = new MeerkatClient();
  const calls = [];
  client.request = async (method, params) => {
    calls.push([method, params]);
    const result = results[method];
    if (result instanceof Error) throw result;
    return structuredClone(result);
  };
  return { client, calls };
}

function invalidResponse(error) {
  assert.ok(error instanceof MeerkatError, String(error));
  assert.equal(error.code, "INVALID_RESPONSE");
  return true;
}

function enumValues(schema) {
  if (Array.isArray(schema.enum)) return schema.enum;
  return schema.oneOf.flatMap((variant) => (variant.const ? [variant.const] : variant.enum));
}

describe("work order reads", () => {
  it("get sends the order id and reads the order", async () => {
    const { client, calls } = fakeClient({ "workgraph/orders/get": acceptedTransfer() });

    const order = await client.getWorkGraphOrder(ORDER_ID);

    assert.deepEqual(calls, [["workgraph/orders/get", { order_id: ORDER_ID }]]);
    assert.deepEqual(order, acceptedTransfer());
    assert.equal(order.state, "accepted");
    assert.equal(order.kind, "transfer");
    assert.equal(order.standing, "current");
    assert.deepEqual(order.offerer, member("liaison", 3));
    // The reader made the acceptance and not the offer: it has the key and
    // digest of its own input only.
    assert.equal("identity" in order.decisions[0], false);
    assert.equal(order.decisions[1].identity.key, "accept-key");
  });

  it("list sends the filter and reads the page", async () => {
    const page = { orders: [acceptedTransfer()], next_cursor: "page-2" };
    const { client, calls } = fakeClient({ "workgraph/orders/list": page });
    const filter = {
      mine: "acceptor",
      item_id: "work_0001",
      states: ["offered", "accepted"],
      limit: 25,
      cursor: "page-1",
    };

    const everything = await client.listWorkGraphOrders();
    const selected = await client.listWorkGraphOrders(filter);

    assert.deepEqual(calls, [
      ["workgraph/orders/list", {}],
      ["workgraph/orders/list", filter],
    ]);
    for (const result of [everything, selected]) {
      assert.deepEqual(result, page);
    }

    const last = await fakeClient({
      "workgraph/orders/list": { orders: [] },
    }).client.listWorkGraphOrders();
    assert.deepEqual(last, { orders: [] });
    assert.equal(last.next_cursor, undefined);
  });

  it("a server that binds no party refuses actor_required", async () => {
    // A plain rkat-rpc binds no party on its WorkGraph service: both reads
    // are refused actor_required, typed, and nothing is read.
    const unbound = new MeerkatError("-32602", "this operation needs a host-bound actor", {
      work_order_refusal: { code: "actor_required" },
    });
    const { client, calls } = fakeClient({
      "workgraph/orders/get": unbound,
      "workgraph/orders/list": unbound,
    });

    for (const call of [() => client.getWorkGraphOrder(ORDER_ID), () => client.listWorkGraphOrders()]) {
      await assert.rejects(call(), (error) => {
        assert.deepEqual(workOrderRefusal(error), { code: "actor_required" });
        return true;
      });
    }
    assert.deepEqual(
      calls.map(([method]) => method),
      ["workgraph/orders/get", "workgraph/orders/list"],
    );
  });

  it("an order with an unknown closed value fails the read", async () => {
    const alterations = [
      (order) => (order.state = "levitating"),
      (order) => (order.kind = "loan"),
      (order) => (order.offerer.kind = "stranger"),
      (order) => (order.acceptor.kind = "stranger"),
      (order) => (order.decisions[0].actor.party.kind = "stranger"),
    ];
    for (const alter of alterations) {
      const order = acceptedTransfer();
      alter(order);
      const { client } = fakeClient({
        "workgraph/orders/get": order,
        "workgraph/orders/list": { orders: [acceptedTransfer(), order] },
      });
      await assert.rejects(client.getWorkGraphOrder(ORDER_ID), invalidResponse);
      await assert.rejects(client.listWorkGraphOrders(), invalidResponse);
    }
  });

  it("a malformed order fails the read", () => {
    const { id: _id, ...withoutId } = acceptedTransfer();
    const { standing: _standing, ...withoutStanding } = acceptedTransfer();
    for (const broken of [
      null,
      [],
      withoutId,
      withoutStanding,
      { ...acceptedTransfer(), version: "2" },
      { ...acceptedTransfer(), offerer: "liaison" },
      { ...acceptedTransfer(), decisions: {} },
    ]) {
      assert.throws(() => parseWorkOrder(broken), invalidResponse);
    }
  });

  it("a party is read whole and its kind is closed", () => {
    const counterpart = {
      kind: "counterpart",
      exchange: "release-exchange",
      generation: 4,
      party_ref: "other-mob/reviewer",
    };
    assert.deepEqual(parseWorkOrderParty(structuredClone(counterpart)), counterpart);
    const principal = { kind: "local", key: { kind: "principal", id: "ops" } };
    assert.deepEqual(parseWorkOrderParty(structuredClone(principal)), principal);

    for (const broken of [
      { kind: "stranger" },
      { kind: "local" },
      { kind: "local", key: { kind: "agent" } },
      { kind: "local", key: { kind: "agent", id: "x" }, seat: {} },
      { kind: "counterpart", exchange: "x", party_ref: "y" },
      "liaison",
    ]) {
      assert.throws(() => parseWorkOrderParty(broken), invalidResponse);
    }
  });

  it("a proposed subject is read with its title", () => {
    const order = acceptedTransfer();
    order.kind = "assign";
    order.state = "offered";
    order.subject = { proposed: { title: "Write the release notes" } };
    assert.deepEqual(parseWorkOrder(structuredClone(order)), order);

    order.subject = { proposed: {} };
    assert.throws(() => parseWorkOrder(order), invalidResponse);
  });

  it("an order keeps a nested value this SDK does not know", () => {
    // Only the order's state and kind and a party's kind are closed: a
    // nested vocabulary that grows does not fail the read, and how the order
    // stood is kept as the server sent it.
    const order = acceptedTransfer();
    order.state = "declined";
    order.standing = "a_standing_added_later";
    order.decisions[1].input = "decline";
    order.decisions[1].reason = { code: "a_reason_added_later" };
    order.decisions[1].authority = { kind: "an_authority_added_later" };

    const read = parseWorkOrder(structuredClone(order));

    assert.deepEqual(read, order);
  });
});

describe("work order ledger entry kinds", () => {
  it("a kind this SDK does not know is kept and passed over", () => {
    // The ledger's kind vocabulary may grow. A kind this SDK does not know
    // does not fail the reader: it is kept as it was sent, and a reader that
    // shows the kinds it knows passes over it.
    const ledger = ["offered", "renegotiated", "accepted", "a_kind_added_later"];

    const kinds = ledger.map((kind) => parseWorkOrderEventKind(kind));

    assert.deepEqual(kinds, [
      "offered",
      { unknown: "renegotiated" },
      "accepted",
      { unknown: "a_kind_added_later" },
    ]);
    assert.deepEqual(
      kinds.filter((kind) => typeof kind === "string"),
      ["offered", "accepted"],
    );
    for (const kind of WORK_ORDER_EVENT_KINDS) {
      assert.equal(parseWorkOrderEventKind(kind), kind);
    }

    // Tolerant is not shapeless: a kind that is not text is malformed.
    for (const broken of [7, null, undefined, { kind: "offered" }]) {
      assert.throws(() => parseWorkOrderEventKind(broken), invalidResponse);
    }
  });
});

describe("work order refusals", () => {
  it("a refusal reads typed from the error data", () => {
    const missing = new MeerkatError("-32602", `work order ${ORDER_ID} not found`, {
      work_order_refusal: { code: "order_not_found", order_id: ORDER_ID },
    });
    const held = new MeerkatError("-32602", "state", {
      work_order_refusal: {
        code: "order_state_mismatch",
        order_id: ORDER_ID,
        state: "accepted",
        version: 2,
        holder: member("reviewer", 1),
      },
    });

    assert.deepEqual(workOrderRefusal(missing), { code: "order_not_found", order_id: ORDER_ID });
    assert.equal(workOrderRefusal(held).code, "order_state_mismatch");
    assert.deepEqual(workOrderRefusal(held).holder, member("reviewer", 1));

    // An error that carries no order refusal is not one.
    assert.equal(workOrderRefusal(new MeerkatError("-32602", "plain")), undefined);
    assert.equal(workOrderRefusal(new MeerkatError("-32020", "x", { kind: "y" })), undefined);
    assert.equal(workOrderRefusal(new MeerkatError("-32603", "the server's fault")), undefined);
    assert.equal(workOrderRefusal(new Error("not an rpc error")), undefined);
    assert.equal(workOrderRefusal(undefined), undefined);
  });

  it("a refusal outside the closed vocabulary is an error, never another code", () => {
    // The refusal vocabulary is closed: a code this SDK does not know is
    // neither dropped (read as no refusal) nor read as another.
    for (const refusal of [
      { code: "invented_code" },
      { code: "order_not_found_v2", order_id: ORDER_ID },
      { code: HOST_ONLY_CODE },
      { code: 7 },
      {},
      "order_not_found",
      { code: "order_state_mismatch", order_id: ORDER_ID, state: "renegotiating", version: 2 },
      { code: "not_holder", order_id: ORDER_ID, holder: { kind: "stranger" } },
    ]) {
      assert.throws(() => parseWorkOrderRefusal(refusal), invalidResponse);
      const error = new MeerkatError("-32602", "refused", { work_order_refusal: refusal });
      assert.throws(() => workOrderRefusal(error), invalidResponse);
    }
  });

  it("the closed vocabularies are the schema's", () => {
    const tags = WIRE_TYPES.WireWorkOrderRefusal.oneOf.map(
      (variant) => variant.properties.code.const,
    );
    assert.deepEqual([...WORK_ORDER_REFUSAL_CODES], tags);
    assert.equal(tags.length, 27);
    assert.ok(WORK_ORDER_REFUSAL_CODES.includes("authority_not_live"));
    assert.equal(WORK_ORDER_REFUSAL_CODES.includes(HOST_ONLY_CODE), false);
    assert.equal(WIRE_TYPES_TEXT.includes(HOST_ONLY_CODE), false);
    const fields = {
      not_holder: { order_id: ORDER_ID, holder: member("reviewer", 1) },
      order_state_mismatch: { order_id: ORDER_ID, state: "offered", version: 1 },
    };
    for (const code of WORK_ORDER_REFUSAL_CODES) {
      assert.equal(parseWorkOrderRefusal({ code, ...(fields[code] ?? {}) }).code, code);
    }

    const defs = WIRE_TYPES.WorkOrderRead.$defs;
    assert.deepEqual([...WORK_ORDER_STATES], enumValues(defs.WorkOrderState));
    assert.deepEqual([...WORK_ORDER_KINDS], enumValues(defs.WorkOrderKind));
    assert.deepEqual([...WORK_ORDER_EVENT_KINDS], enumValues(WIRE_TYPES.WorkOrderEventKind));
  });
});

describe("the public RPC serves reads made for their reader, and no order input", () => {
  it("no stored order record has a wire type", () => {
    for (const stored of ["WorkOrder", "WorkOrderEvent", "WorkOrderDecision"]) {
      assert.equal(stored in WIRE_TYPES, false, stored);
    }
    assert.equal("parseWorkOrderEvent" in sdk, false);
  });

  it("the client names the two reads and nothing else of orders", () => {
    const orderMethods = Object.getOwnPropertyNames(MeerkatClient.prototype)
      .filter((name) => name.includes("WorkGraphOrder"))
      .sort();
    assert.deepEqual(orderMethods, ["getWorkGraphOrder", "listWorkGraphOrders"]);
  });
});

describe("whether the other side of an exchange has an offer yet", () => {
  // An offer sent to the other side of an exchange, still offered, as its
  // offerer (the member `liaison`) reads it.
  function offeredToTheOtherSide(members = {}) {
    const order = acceptedTransfer();
    delete order.terms;
    return {
      ...order,
      kind: "assign",
      version: 1,
      acceptor: {
        kind: "counterpart",
        exchange: "release-exchange",
        generation: 4,
        party_ref: "other-mob/reviewer",
      },
      subject: { proposed: { title: "Look into the report" } },
      state: "offered",
      decisions: order.decisions.slice(0, 1),
      updated_at: order.created_at,
      ...members,
    };
  }

  it("the offerer reads the three values, and a value this SDK does not know as not_known", async () => {
    for (const [sent, read] of [
      ["carried", "carried"],
      ["not_yet", "not_yet"],
      ["not_known", "not_known"],
      // A value a later server may send: this SDK cannot tell what it says,
      // so it reads as "not known", never as a failure and never as
      // "carried".
      ["a_value_added_later", "not_known"],
    ]) {
      const order = offeredToTheOtherSide({ carried: sent });
      const { client } = fakeClient({
        "workgraph/orders/get": order,
        "workgraph/orders/list": { orders: [acceptedTransfer(), order] },
      });

      const byId = await client.getWorkGraphOrder(ORDER_ID);
      const listed = await client.listWorkGraphOrders();

      assert.equal(byId.state, "offered", sent);
      assert.equal(byId.carried, read, sent);
      assert.deepEqual(
        listed.orders.map((entry) => entry.carried),
        [undefined, read],
        sent,
      );
      assert.deepEqual(parseWorkOrder(structuredClone(order)), { ...order, carried: read }, sent);
      assert.ok(WORK_ORDER_CARRIED.includes(read), sent);
      assert.equal(WORK_ORDER_CARRIED.includes(sent), sent === read, sent);
    }
  });

  it("an order without the member reads none, and a mistyped one fails", async () => {
    // An absent member, or a null one, says that nothing was asked: it is
    // kept as it was sent and never read as "carried".
    for (const order of [
      offeredToTheOtherSide(),
      offeredToTheOtherSide({ carried: null }),
      acceptedTransfer(),
    ]) {
      const { client } = fakeClient({ "workgraph/orders/get": order });
      const read = await client.getWorkGraphOrder(ORDER_ID);
      assert.equal(read.carried ?? undefined, undefined);
      assert.deepEqual(read, order);
    }
    // Tolerant is not shapeless: a value that is not text is malformed.
    for (const mistyped of [true, 1, ["not_yet"], { value: "not_yet" }]) {
      assert.throws(
        () => parseWorkOrder(offeredToTheOtherSide({ carried: mistyped })),
        invalidResponse,
      );
    }
  });

  it("the values this SDK knows are the schema's", () => {
    const defs = WIRE_TYPES.WorkOrderRead.$defs;
    assert.deepEqual([...WORK_ORDER_CARRIED], enumValues(defs.WorkOrderCarried));
    assert.deepEqual([...WORK_ORDER_CARRIED], ["carried", "not_yet", "not_known"]);
  });
});
